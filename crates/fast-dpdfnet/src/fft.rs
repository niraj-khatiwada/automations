//! Exact 320-point real FFT (`rfft_320`) and inverse (`irfft_320`).
//!
//! Uses a 160-point complex mixed-radix FFT (`5 x 32`) plus real/complex
//! pack/unpack butterflies so `rfft_320` and `irfft_320` match `numpy.fft`
//! without external dependencies.

use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, Default)]
pub struct Cpx {
    pub re: f32,
    pub im: f32,
}

impl Cpx {
    #[inline]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
}

pub struct Fft320 {
    // Twiddles for 32-point radix-2 FFT stages (16 twiddles for each of fwd/inv, plus bitrev)
    tw32_fwd: [Cpx; 16],
    tw32_inv: [Cpx; 16],
    bitrev32: [usize; 32],
    // 5-point DFT twiddles
    w5_1: Cpx,
    w5_2: Cpx,
    // Mixed-radix 5 x 32 twiddles: W_160^(r * c)
    tw160_fwd: [[Cpx; 32]; 5],
    tw160_inv: [[Cpx; 32]; 5],
    // Real-to-complex unpack twiddles W_320^k for k = 0..160
    tw320_fwd: [Cpx; 160],
    tw320_inv: [Cpx; 160],
}

impl Fft320 {
    pub fn new() -> Self {
        let mut bitrev32 = [0usize; 32];
        for (i, slot) in bitrev32.iter_mut().enumerate() {
            let mut x = i;
            let mut r = 0usize;
            for _ in 0..5 {
                r = (r << 1) | (x & 1);
                x >>= 1;
            }
            *slot = r;
        }

        let mut tw32_fwd = [Cpx::default(); 16];
        let mut tw32_inv = [Cpx::default(); 16];
        for k in 0..16 {
            let angle = TAU * (k as f64) / 32.0;
            tw32_fwd[k] = Cpx::new(angle.cos() as f32, -angle.sin() as f32);
            tw32_inv[k] = Cpx::new(angle.cos() as f32, angle.sin() as f32);
        }

        let a1 = TAU / 5.0;
        let a2 = 2.0 * TAU / 5.0;
        let w5_1 = Cpx::new(a1.cos() as f32, -a1.sin() as f32);
        let w5_2 = Cpx::new(a2.cos() as f32, -a2.sin() as f32);

        let mut tw160_fwd = [[Cpx::default(); 32]; 5];
        let mut tw160_inv = [[Cpx::default(); 32]; 5];
        for r in 0..5 {
            for c in 0..32 {
                let angle = TAU * ((r * c) as f64) / 160.0;
                tw160_fwd[r][c] = Cpx::new(angle.cos() as f32, -angle.sin() as f32);
                tw160_inv[r][c] = Cpx::new(angle.cos() as f32, angle.sin() as f32);
            }
        }

        let mut tw320_fwd = [Cpx::default(); 160];
        let mut tw320_inv = [Cpx::default(); 160];
        for k in 0..160 {
            let angle = TAU * (k as f64) / 320.0;
            tw320_fwd[k] = Cpx::new(angle.cos() as f32, -angle.sin() as f32);
            tw320_inv[k] = Cpx::new(angle.cos() as f32, angle.sin() as f32);
        }

        Self {
            tw32_fwd,
            tw32_inv,
            bitrev32,
            w5_1,
            w5_2,
            tw160_fwd,
            tw160_inv,
            tw320_fwd,
            tw320_inv,
        }
    }

    #[inline]
    fn fft32(&self, buf: &mut [Cpx; 32], inverse: bool) {
        let mut tmp = [Cpx::default(); 32];
        for (i, &rev) in self.bitrev32.iter().enumerate() {
            tmp[i] = buf[rev];
        }
        *buf = tmp;

        let tw = if inverse { &self.tw32_inv } else { &self.tw32_fwd };
        let mut half = 1usize;
        let mut step = 16usize;
        while half < 32 {
            let size = half * 2;
            for base in (0..32).step_by(size) {
                for j in 0..half {
                    let w = tw[j * step];
                    let u = buf[base + j];
                    let v = buf[base + j + half];
                    let vr = v.re * w.re - v.im * w.im;
                    let vi = v.re * w.im + v.im * w.re;
                    buf[base + j] = Cpx::new(u.re + vr, u.im + vi);
                    buf[base + j + half] = Cpx::new(u.re - vr, u.im - vi);
                }
            }
            half = size;
            step >>= 1;
        }
    }

    #[inline]
    fn dft5(&self, x: [Cpx; 5], inverse: bool) -> [Cpx; 5] {
        // Exact 5-point DFT using symmetry of W_5^k.
        let s1 = if inverse { -1.0f32 } else { 1.0f32 };
        let c1 = self.w5_1.re;
        let s_1 = self.w5_1.im * s1;
        let c2 = self.w5_2.re;
        let s_2 = self.w5_2.im * s1;

        let t1_re = x[1].re + x[4].re;
        let t1_im = x[1].im + x[4].im;
        let d1_re = x[1].re - x[4].re;
        let d1_im = x[1].im - x[4].im;

        let t2_re = x[2].re + x[3].re;
        let t2_im = x[2].im + x[3].im;
        let d2_re = x[2].re - x[3].re;
        let d2_im = x[2].im - x[3].im;

        let y0 = Cpx::new(x[0].re + t1_re + t2_re, x[0].im + t1_im + t2_im);

        let a1_re = x[0].re + c1 * t1_re + c2 * t2_re;
        let a1_im = x[0].im + c1 * t1_im + c2 * t2_im;
        let b1_re = -(s_1 * d1_im + s_2 * d2_im);
        let b1_im = s_1 * d1_re + s_2 * d2_re;

        let y1 = Cpx::new(a1_re + b1_re, a1_im + b1_im);
        let y4 = Cpx::new(a1_re - b1_re, a1_im - b1_im);

        let a2_re = x[0].re + c2 * t1_re + c1 * t2_re;
        let a2_im = x[0].im + c2 * t1_im + c1 * t2_im;
        let b2_re = -(s_2 * d1_im - s_1 * d2_im);
        let b2_im = s_2 * d1_re - s_1 * d2_re;

        let y2 = Cpx::new(a2_re + b2_re, a2_im + b2_im);
        let y3 = Cpx::new(a2_re - b2_re, a2_im - b2_im);

        [y0, y1, y2, y3, y4]
    }

    fn fft160(&self, input: &[Cpx; 160], output: &mut [Cpx; 160], inverse: bool) {
        // Reshape input as [5 rows x 32 cols] -> n = c * 5 + r? No, Cooley-Tukey decimation:
        // n = 32 * r + c (r in 0..5, c in 0..32)
        // k = 5 * c_k + r_k (r_k in 0..5, c_k in 0..32)
        let tw160 = if inverse {
            &self.tw160_inv
        } else {
            &self.tw160_fwd
        };

        let mut rows = [[Cpx::default(); 32]; 5];
        for c in 0..32 {
            let col = [
                input[c],
                input[32 + c],
                input[64 + c],
                input[96 + c],
                input[128 + c],
            ];
            let d5 = self.dft5(col, inverse);
            for r in 0..5 {
                let w = tw160[r][c];
                let v = d5[r];
                rows[r][c] = Cpx::new(v.re * w.re - v.im * w.im, v.re * w.im + v.im * w.re);
            }
        }

        for (r, row) in rows.iter_mut().enumerate() {
            self.fft32(row, inverse);
            for (c, &val) in row.iter().enumerate() {
                output[5 * c + r] = val;
            }
        }
    }

    pub fn rfft(&self, input: &[f32; 320], out: &mut [Cpx; 161]) {
        let mut packed = [Cpx::default(); 160];
        for m in 0..160 {
            packed[m] = Cpx::new(input[2 * m], input[2 * m + 1]);
        }
        let mut z = [Cpx::default(); 160];
        self.fft160(&packed, &mut z, false);

        out[0] = Cpx::new(z[0].re + z[0].im, 0.0);
        out[160] = Cpx::new(z[0].re - z[0].im, 0.0);
        out[80] = Cpx::new(z[80].re, -z[80].im);

        for k in 1..80 {
            let za = z[k];
            let zb = Cpx::new(z[160 - k].re, -z[160 - k].im);
            let e_re = 0.5 * (za.re + zb.re);
            let e_im = 0.5 * (za.im + zb.im);
            // -i/2 * (za - zb) = 0.5 * ((za.im - zb.im) - i*(za.re - zb.re))
            let o_re = 0.5 * (za.im - zb.im);
            let o_im = -0.5 * (za.re - zb.re);

            let w = self.tw320_fwd[k];
            let wo_re = o_re * w.re - o_im * w.im;
            let wo_im = o_re * w.im + o_im * w.re;

            out[k] = Cpx::new(e_re + wo_re, e_im + wo_im);
            out[160 - k] = Cpx::new(e_re - wo_re, -(e_im - wo_im));
        }
    }

    pub fn irfft(&self, spec: &[Cpx; 161], out: &mut [f32; 320]) {
        let mut z = [Cpx::default(); 160];
        let e0 = 0.5 * (spec[0].re + spec[160].re);
        let o0 = 0.5 * (spec[0].re - spec[160].re);
        z[0] = Cpx::new(e0, o0);
        z[80] = Cpx::new(spec[80].re, -spec[80].im);

        for k in 1..80 {
            let xk = spec[k];
            let xm = Cpx::new(spec[160 - k].re, -spec[160 - k].im);
            let e_re = 0.5 * (xk.re + xm.re);
            let e_im = 0.5 * (xk.im + xm.im);

            let d_re = 0.5 * (xk.re - xm.re);
            let d_im = 0.5 * (xk.im - xm.im);
            let w = self.tw320_inv[k];
            let o_re = d_re * w.re - d_im * w.im;
            let o_im = d_re * w.im + d_im * w.re;

            // Z[k] = E[k] + i * O[k]
            z[k] = Cpx::new(e_re - o_im, e_im + o_re);
            // Z[160-k] = E[k]* + i * O[k]* = (E.re + O.im) + i * (-E.im + O.re)
            z[160 - k] = Cpx::new(e_re + o_im, -e_im + o_re);
        }

        let mut time = [Cpx::default(); 160];
        self.fft160(&z, &mut time, true);
        let scale = 1.0f32 / 160.0f32;
        for m in 0..160 {
            out[2 * m] = time[m].re * scale;
            out[2 * m + 1] = time[m].im * scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfft_irfft_round_trip_matches_dft() {
        let fft = Fft320::new();
        let mut x = [0.0f32; 320];
        for (i, sample) in x.iter_mut().enumerate() {
            let t = i as f32 / 320.0;
            *sample = (2.0 * std::f32::consts::PI * 3.0 * t).sin()
                + 0.4 * (2.0 * std::f32::consts::PI * 17.0 * t).cos()
                + 0.1 * ((i % 7) as f32 - 3.0);
        }

        let mut spec = [Cpx::default(); 161];
        fft.rfft(&x, &mut spec);

        // Compare several bins against direct O(N^2) DFT
        for k in [0usize, 1, 3, 17, 79, 80, 123, 160] {
            let mut re = 0.0f64;
            let mut im = 0.0f64;
            for (n, &val) in x.iter().enumerate() {
                let angle = TAU * (k as f64) * (n as f64) / 320.0;
                re += (val as f64) * angle.cos();
                im -= (val as f64) * angle.sin();
            }
            assert!(
                (spec[k].re as f64 - re).abs() < 1e-3,
                "bin {k} re mismatch: got {} expected {re}",
                spec[k].re
            );
            assert!(
                (spec[k].im as f64 - im).abs() < 1e-3,
                "bin {k} im mismatch: got {} expected {im}",
                spec[k].im
            );
        }

        let mut recovered = [0.0f32; 320];
        fft.irfft(&spec, &mut recovered);
        let max_err = x
            .iter()
            .zip(recovered.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 1e-4, "max round-trip error {max_err}");
    }
}
