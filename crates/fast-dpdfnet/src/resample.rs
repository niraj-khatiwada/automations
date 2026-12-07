//! High-quality streaming FIR resampler for arbitrary sample rates <-> 16 kHz.
//!
//! Includes a dedicated zero-interpolation 3:1 polyphase fast path for exact
//! `48 kHz -> 16 kHz` decimation (47-tap Kaiser FIR) and `16 kHz -> 48 kHz`
//! interpolation (3x16-tap polyphase FIR), plus a general 512-phase windowed-sinc
//! resampler for arbitrary rates (44.1 kHz, 96 kHz, 24 kHz, 8 kHz, etc.).

use std::f64::consts::PI;

const SINC_HALF_LOBES: usize = 16;
const SINC_PHASES: usize = 512;
const DECIM3_RADIUS: usize = 23;
const DECIM3_TAPS: usize = 2 * DECIM3_RADIUS + 1; // 47 taps
const INTERP3_TAPS: usize = 16;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x = 0.5 * x;
    for k in 1..25 {
        term *= (half_x / k as f64).powi(2);
        sum += term;
        if term < 1e-15 * sum {
            break;
        }
    }
    sum
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

#[inline(always)]
fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    #[cfg(target_arch = "aarch64")]
    {
        if a.len() == b.len() && a.len() >= 16 {
            // SAFETY: lengths checked equal; pure NEON vector loads within bounds.
            unsafe {
                use std::arch::aarch64::*;
                let mut acc0 = vdupq_n_f32(0.0);
                let mut acc1 = vdupq_n_f32(0.0);
                let mut i = 0usize;
                let n = a.len();
                while i + 8 <= n {
                    let va0 = vld1q_f32(a.as_ptr().add(i));
                    let vb0 = vld1q_f32(b.as_ptr().add(i));
                    let va1 = vld1q_f32(a.as_ptr().add(i + 4));
                    let vb1 = vld1q_f32(b.as_ptr().add(i + 4));
                    acc0 = vfmaq_f32(acc0, va0, vb0);
                    acc1 = vfmaq_f32(acc1, va1, vb1);
                    i += 8;
                }
                while i + 4 <= n {
                    let va = vld1q_f32(a.as_ptr().add(i));
                    let vb = vld1q_f32(b.as_ptr().add(i));
                    acc0 = vfmaq_f32(acc0, va, vb);
                    i += 4;
                }
                let mut sum = vaddvq_f32(vaddq_f32(acc0, acc1));
                while i < n {
                    sum += *a.get_unchecked(i) * *b.get_unchecked(i);
                    i += 1;
                }
                return sum;
            }
        }
    }
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

enum ResamplerMode {
    Passthrough,
    Decimate3 {
        coeffs: [f32; DECIM3_TAPS],
        history: Vec<f32>,
        cursor: usize,
    },
    Interpolate3 {
        phases: [[f32; INTERP3_TAPS]; 3],
        history: Vec<f32>,
    },
    General {
        history: Vec<f32>,
        phase: f64,
        step: f64,
        taps_per_phase: usize,
        table: Vec<f32>,
    },
}

pub struct StreamingResampler {
    in_rate: u32,
    out_rate: u32,
    mode: ResamplerMode,
}

impl StreamingResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        if in_rate == out_rate {
            return Self {
                in_rate,
                out_rate,
                mode: ResamplerMode::Passthrough,
            };
        }

        if in_rate == 3 * out_rate {
            let coeffs = build_kaiser_row(DECIM3_RADIUS, 0.92 / 3.0, 0.0, 7.5);
            let mut arr = [0.0f32; DECIM3_TAPS];
            arr.copy_from_slice(&coeffs);
            return Self {
                in_rate,
                out_rate,
                mode: ResamplerMode::Decimate3 {
                    coeffs: arr,
                    history: vec![0.0f32; DECIM3_TAPS],
                    cursor: DECIM3_RADIUS,
                },
            };
        }

        if out_rate == 3 * in_rate {
            let radius = INTERP3_TAPS / 2 - 1; // 7 -> 2*7+2 handles 16 symmetric-ish taps cleanly
            let mut phases = [[0.0f32; INTERP3_TAPS]; 3];
            let beta = 7.5;
            let i0_beta = bessel_i0(beta);
            for (p_idx, phase_arr) in phases.iter_mut().enumerate() {
                let frac = p_idx as f64 / 3.0;
                let mut sum = 0.0f64;
                for (k, slot) in phase_arr.iter_mut().enumerate() {
                    let offset = k as f64 - (radius as f64 + 0.5) - frac + 0.5;
                    let u = offset / (radius as f64 + 1.0);
                    let win = if u.abs() < 1.0 {
                        bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / i0_beta
                    } else {
                        0.0
                    };
                    let w = 0.92 * sinc(0.92 * offset) * win;
                    *slot = w as f32;
                    sum += w;
                }
                if sum.abs() > 1e-9 {
                    let inv = (1.0 / sum) as f32;
                    for slot in phase_arr.iter_mut() {
                        *slot *= inv;
                    }
                }
            }
            return Self {
                in_rate,
                out_rate,
                mode: ResamplerMode::Interpolate3 {
                    phases,
                    history: vec![0.0f32; INTERP3_TAPS],
                },
            };
        }

        let in_r = in_rate.max(1) as f64;
        let out_r = out_rate.max(1) as f64;
        let step = in_r / out_r;
        let cutoff = (out_r / in_r).min(1.0) * 0.92;
        let radius = if in_rate > out_rate {
            ((SINC_HALF_LOBES as f64) / cutoff).ceil() as usize
        } else {
            SINC_HALF_LOBES
        }
        .min(64);
        let taps_per_phase = 2 * radius + 1;

        let mut table = vec![0.0f32; (SINC_PHASES + 1) * taps_per_phase];
        for p in 0..=SINC_PHASES {
            let frac = p as f64 / SINC_PHASES as f64;
            let row = build_kaiser_row(radius, cutoff, frac, 7.5);
            table[p * taps_per_phase..(p + 1) * taps_per_phase].copy_from_slice(&row);
        }

        Self {
            in_rate,
            out_rate,
            mode: ResamplerMode::General {
                history: vec![0.0f32; taps_per_phase],
                phase: radius as f64,
                step,
                taps_per_phase,
                table,
            },
        }
    }

    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }

    pub fn reset(&mut self) {
        match &mut self.mode {
            ResamplerMode::Passthrough => {}
            ResamplerMode::Decimate3 { history, cursor, .. } => {
                history.fill(0.0);
                *cursor = DECIM3_RADIUS;
            }
            ResamplerMode::Interpolate3 { history, .. } => {
                history.fill(0.0);
            }
            ResamplerMode::General {
                history,
                phase,
                taps_per_phase,
                ..
            } => {
                history.fill(0.0);
                *phase = ((*taps_per_phase - 1) / 2) as f64;
            }
        }
    }

    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        if input.is_empty() {
            return;
        }

        match &mut self.mode {
            ResamplerMode::Passthrough => {
                output.extend_from_slice(input);
            }
            ResamplerMode::Decimate3 {
                coeffs,
                history,
                cursor,
            } => {
                history.extend_from_slice(input);
                output.reserve(input.len() / 3 + 2);
                while *cursor + DECIM3_RADIUS < history.len() {
                    let start = *cursor - DECIM3_RADIUS;
                    let win = &history[start..start + DECIM3_TAPS];
                    output.push(dot_f32(win, coeffs));
                    *cursor += 3;
                }
                let consumed = cursor.saturating_sub(DECIM3_RADIUS);
                let keep_from = consumed.min(history.len().saturating_sub(DECIM3_TAPS));
                history.drain(..keep_from);
                *cursor -= keep_from;
            }
            ResamplerMode::Interpolate3 { phases, history } => {
                let base = history.len();
                history.extend_from_slice(input);
                output.reserve(input.len() * 3);
                for idx in base..history.len() {
                    let win = &history[idx + 1 - INTERP3_TAPS..idx + 1];
                    output.push(dot_f32(win, &phases[0]));
                    output.push(dot_f32(win, &phases[1]));
                    output.push(dot_f32(win, &phases[2]));
                }
                let drain_n = history.len().saturating_sub(INTERP3_TAPS);
                if drain_n > 0 {
                    history.drain(..drain_n);
                }
            }
            ResamplerMode::General {
                history,
                phase,
                step,
                taps_per_phase,
                table,
            } => {
                let taps = *taps_per_phase;
                let radius = (taps - 1) / 2;
                history.extend_from_slice(input);
                let limit = (history.len() - radius - 1) as f64;

                let expected = ((input.len() as f64) / *step).ceil() as usize + 4;
                output.reserve(expected);

                while *phase < limit {
                    let idx = phase.floor() as usize;
                    let frac = *phase - idx as f64;
                    let phase_pos = frac * SINC_PHASES as f64;
                    let p0 = (phase_pos.floor() as usize).min(SINC_PHASES - 1);
                    let alpha = (phase_pos - p0 as f64) as f32;

                    let start = idx - radius;
                    let row0 = &table[p0 * taps..(p0 + 1) * taps];
                    let row1 = &table[(p0 + 1) * taps..(p0 + 2) * taps];
                    let slice = &history[start..start + taps];

                    let acc0 = dot_f32(slice, row0);
                    let acc1 = dot_f32(slice, row1);
                    output.push(acc0 + alpha * (acc1 - acc0));
                    *phase += *step;
                }

                let consumed = (phase.floor() as usize).saturating_sub(radius);
                let keep_from = consumed.min(history.len().saturating_sub(taps));
                history.drain(..keep_from);
                *phase -= keep_from as f64;
            }
        }
    }
}

fn build_kaiser_row(radius: usize, cutoff: f64, frac: f64, beta: f64) -> Vec<f32> {
    let taps = 2 * radius + 1;
    let i0_beta = bessel_i0(beta);
    let mut row = vec![0.0f32; taps];
    let mut sum = 0.0f64;
    for (k, slot) in row.iter_mut().enumerate() {
        let offset = k as f64 - radius as f64 - frac;
        let u = offset / (radius as f64 + 1.0);
        let win = if u.abs() < 1.0 {
            bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / i0_beta
        } else {
            0.0
        };
        let w = cutoff * sinc(cutoff * offset) * win;
        *slot = w as f32;
        sum += w;
    }
    if sum.abs() > 1e-9 {
        let inv = (1.0 / sum) as f32;
        for slot in row.iter_mut() {
            *slot *= inv;
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_to_16k_and_back_with_exact_count_and_sine_fidelity() {
        let mut down = StreamingResampler::new(48_000, 16_000);
        let mut up = StreamingResampler::new(16_000, 48_000);

        let mut in48 = Vec::with_capacity(48_000);
        for i in 0..48_000 {
            let t = i as f32 / 48_000.0;
            in48.push((2.0 * std::f32::consts::PI * 1000.0 * t).sin() * 0.5);
        }

        let mut mid16 = Vec::new();
        let mut out16 = Vec::new();
        for chunk in in48.chunks(480) {
            down.process(chunk, &mut out16);
            mid16.extend_from_slice(&out16);
        }
        assert!((mid16.len() as i32 - 16_000).abs() <= 32, "len={}", mid16.len());

        let mut out48_all = Vec::new();
        let mut out48 = Vec::new();
        for chunk in mid16.chunks(160) {
            up.process(chunk, &mut out48);
            out48_all.extend_from_slice(&out48);
        }

        let steady = &out48_all[2400..out48_all.len() - 2400];
        let rms = (steady.iter().map(|s| s * s).sum::<f32>() / steady.len() as f32).sqrt();
        let expected_rms = 0.5 / std::f32::consts::SQRT_2;
        assert!(
            (rms - expected_rms).abs() < 0.01,
            "rms={rms} expected={expected_rms}"
        );
    }

    #[test]
    fn resamples_44100_to_16000() {
        let mut down = StreamingResampler::new(44_100, 16_000);
        let in44 = vec![0.25f32; 44_100];
        let mut out = Vec::new();
        let mut total = 0usize;
        for chunk in in44.chunks(512) {
            down.process(chunk, &mut out);
            total += out.len();
        }
        assert!((total as i32 - 16_000).abs() <= 64, "total={total}");
    }
}
