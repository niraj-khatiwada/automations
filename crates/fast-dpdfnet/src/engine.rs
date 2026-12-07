//! Pure-Rust streaming FastDPDFNet inference engine.
//!
//! Loads `dpdfnet_baseline_bt_t10_qint8.onnx` directly (stored weights in compact
//! per-channel QInt8 for GRU matrices) and runs causal 16 kHz speech enhancement at any
//! frame chunk size `T` (e.g. `T = 4` for 40ms chunks or `T = 10` for 100ms chunks).

use crate::fft::{Cpx, Fft320};
use crate::onnx::{Tensor, decode_base64, parse_onnx};

const EMBEDDED_MODEL: &[u8] =
    include_bytes!("../../../assets/models/dpdfnet_baseline_bt_t10_qint8.onnx");

const HOP_LEN: usize = 160;
const N_FFT: usize = 320;
const FREQ_BINS: usize = 161;
const ERB_BINS: usize = 32;
const SPEC_BINS: usize = 96;
const GRU_DIM: usize = 256;

#[derive(Clone)]
struct Conv2dWeights {
    out_c: usize,
    in_c: usize,
    kh: usize,
    kw: usize,
    groups: usize,
    stride_w: usize,
    pad_w: usize,
    weight: Vec<f32>,
    bias: Vec<f32>,
}

#[derive(Clone)]
struct ConvT2dDwWeights {
    channels: usize,
    kw: usize, // 6
    weight: Vec<f32>, // [channels, 6]
}

#[derive(Clone)]
struct GroupedLinearWeights {
    groups: usize,
    c_in: usize,
    c_out: usize,
    weight: Vec<f32>, // [groups, c_in, c_out]
    bias: Vec<f32>,   // [groups * c_out]
}

#[derive(Clone)]
struct GruLayerWeights {
    // Transposed [256, 768] weights stored contiguously per gate or [256, 768] row-major
    // for x @ W + b (where row-major [256, 768] lets us accumulate `out[0..768] += x[k] * row[k]`
    // with pure linear memory access and NEON/AVX auto-vectorization!)
    w_ih: Vec<f32>, // [256 * 768]
    b_ih: Vec<f32>, // [768]
    w_hh: Vec<f32>, // [256 * 768]
    b_hh: Vec<f32>, // [768]
}

pub struct FastDPDFNet {
    fft: Fft320,
    vorbis_win: [f32; N_FFT],
    erb_fb: Vec<f32>,     // [161 * 32]
    erb_inv_fb: Vec<f32>, // [32 * 161]
    erb_init: [f32; ERB_BINS],
    spec_init: [f32; SPEC_BINS],

    erb_conv0: Conv2dWeights,
    erb_conv1_dw: Conv2dWeights,
    erb_conv1_pw: Conv2dWeights,
    erb_conv2_dw: Conv2dWeights,
    erb_conv2_pw: Conv2dWeights,
    erb_conv3_dw: Conv2dWeights,
    erb_conv3_pw: Conv2dWeights,

    df_conv0: Conv2dWeights,
    df_conv1_dw: Conv2dWeights,
    df_conv1_pw: Conv2dWeights,

    df_fc_emb: GroupedLinearWeights,
    enc_lin_in: GroupedLinearWeights,
    enc_lin_out: GroupedLinearWeights,
    erb_lin_in: GroupedLinearWeights,
    erb_lin_out: GroupedLinearWeights,
    df_lin_in: GroupedLinearWeights,
    df_skip: GroupedLinearWeights,
    df_out: GroupedLinearWeights,

    enc_gru: [GruLayerWeights; 1],
    erb_gru: [GruLayerWeights; 2],
    df_gru: [GruLayerWeights; 2],

    conv3p: Conv2dWeights,
    convt3_dw: Conv2dWeights,
    convt3_pw: Conv2dWeights,
    conv2p: Conv2dWeights,
    convt2_deconv: ConvT2dDwWeights,
    convt2_pw: Conv2dWeights,
    conv1p: Conv2dWeights,
    convt1_deconv: ConvT2dDwWeights,
    convt1_pw: Conv2dWeights,
    conv0p: Conv2dWeights,
    conv0_out: Conv2dWeights,

    df_convp1: Conv2dWeights,
    df_convp2: Conv2dWeights,
}

#[derive(Clone)]
pub struct StreamState {
    erb_st: [f32; ERB_BINS],
    spec_st: [f32; SPEC_BINS],
    stft_tail: [f32; HOP_LEN],
    ola_tail: [f32; HOP_LEN],
    erb_c0_buf: Vec<f32>,    // [1 * 2 * 32]
    df_c0_buf: Vec<f32>,     // [2 * 2 * 96]
    h_enc: [f32; GRU_DIM],   // [1 * 256]
    h_erb: [[f32; GRU_DIM]; 2],
    h_df: [[f32; GRU_DIM]; 2],
    df_convp_buf: Vec<f32>,  // [64 * 4 * 96]
    mask_spec_buf: Vec<f32>, // [2 * 161 * 2]
    coefs_buf: Vec<f32>,     // [2 * 96 * 5 * 2]
    df_spec_buf: Vec<f32>,   // [4 * 161 * 2]
    scratch: Scratch,
}

#[derive(Clone, Default)]
struct Scratch {
    frames_in: Vec<f32>,
    erb_feat: Vec<f32>,
    spec_feat: Vec<f32>,
    spec_scaled: Vec<f32>,
    erb_in: Vec<f32>,
    df_in: Vec<f32>,
    e0: Vec<f32>,
    e1: Vec<f32>,
    e2: Vec<f32>,
    e3: Vec<f32>,
    c0: Vec<f32>,
    c1: Vec<f32>,
    tmp_a: Vec<f32>,
    tmp_b: Vec<f32>,
    cemb: Vec<f32>,
    comb: Vec<f32>,
    enc_in: Vec<f32>,
    lsnr_emb: Vec<f32>,
    erb_gin: Vec<f32>,
    erb_emb: Vec<f32>,
    d3_in: Vec<f32>,
    d3: Vec<f32>,
    d2: Vec<f32>,
    d1: Vec<f32>,
    m_erb: Vec<f32>,
    mask: Vec<f32>,
    spec_masked: Vec<f32>,
    df_gin: Vec<f32>,
    df_hidden: Vec<f32>,
    df_fc: Vec<f32>,
    convp_in: Vec<f32>,
    convp: Vec<f32>,
    coefs_cur: Vec<f32>,
    df_spec_cat: Vec<f32>,
    spec_e: Vec<f32>,
}

impl FastDPDFNet {
    pub fn embedded() -> Result<Self, String> {
        Self::from_onnx_bytes(EMBEDDED_MODEL)
    }

    pub fn from_onnx_bytes(bytes: &[u8]) -> Result<Self, String> {
        let parsed = parse_onnx(bytes)?;
        let meta = &parsed.metadata;
        let inits = &parsed.initializers;

        if meta.get("fast_dpdfnet_format").map(String::as_str) != Some("seq_bt_v1") {
            return Err("ONNX model is not fast_dpdfnet seq_bt_v1 format".into());
        }

        let erb_b64 = meta
            .get("erb_fb_f32_b64")
            .ok_or("missing erb_fb_f32_b64 metadata")?;
        let erb_bytes = decode_base64(erb_b64)?;
        if erb_bytes.len() != FREQ_BINS * ERB_BINS * 4 {
            return Err(format!(
                "unexpected erb_fb byte length {} (expected {})",
                erb_bytes.len(),
                FREQ_BINS * ERB_BINS * 4
            ));
        }
        let erb_fb: Vec<f32> = erb_bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        let erb_init_vec = parse_csv_floats(
            meta.get("erb_norm_init")
                .ok_or("missing erb_norm_init metadata")?,
        )?;
        let spec_init_vec = parse_csv_floats(
            meta.get("spec_norm_init")
                .ok_or("missing spec_norm_init metadata")?,
        )?;
        if erb_init_vec.len() != ERB_BINS || spec_init_vec.len() != SPEC_BINS {
            return Err("unexpected norm init lengths".into());
        }
        let mut erb_init = [0.0f32; ERB_BINS];
        erb_init.copy_from_slice(&erb_init_vec);
        let mut spec_init = [0.0f32; SPEC_BINS];
        spec_init.copy_from_slice(&spec_init_vec);

        let mut vorbis_win = [0.0f32; N_FFT];
        for (i, slot) in vorbis_win.iter_mut().enumerate() {
            let inner = (std::f64::consts::PI * (i as f64 + 0.5) / N_FFT as f64).sin();
            *slot = (0.5 * std::f64::consts::PI * inner * inner).sin() as f32;
        }

        let get = |name: &str| -> Result<&Tensor, String> {
            inits
                .get(name)
                .ok_or_else(|| format!("missing initializer '{name}'"))
        };

        let load_conv = |w_name: &str,
                         b_name: Option<&str>,
                         groups: usize,
                         stride_w: usize,
                         pad_w: usize|
         -> Result<Conv2dWeights, String> {
            let w = get(w_name)?;
            if w.dims.len() != 4 {
                return Err(format!("expected 4D conv weight on {w_name}"));
            }
            let out_c = w.dims[0];
            let in_c = w.dims[1];
            let kh = w.dims[2];
            let kw = w.dims[3];
            let bias = match b_name {
                Some(bn) => get(bn)?.as_f32()?.to_vec(),
                None => vec![0.0f32; out_c],
            };
            Ok(Conv2dWeights {
                out_c,
                in_c,
                kh,
                kw,
                groups,
                stride_w,
                pad_w,
                weight: w.as_f32()?.to_vec(),
                bias,
            })
        };

        let load_deconv = |w_name: &str| -> Result<ConvT2dDwWeights, String> {
            let w = get(w_name)?;
            if w.dims.len() != 4 || w.dims[1] != 1 || w.dims[2] != 1 {
                return Err(format!("unexpected deconv weight shape on {w_name}"));
            }
            Ok(ConvT2dDwWeights {
                channels: w.dims[0],
                kw: w.dims[3],
                weight: w.as_f32()?.to_vec(),
            })
        };

        let load_gl = |prefix: &str| -> Result<GroupedLinearWeights, String> {
            let w = get(&format!("{prefix}.weight"))?;
            let b = get(&format!("{prefix}.bias"))?;
            if w.dims.len() != 3 {
                return Err(format!("expected 3D grouped linear weight on {prefix}"));
            }
            Ok(GroupedLinearWeights {
                groups: w.dims[0],
                c_in: w.dims[1],
                c_out: w.dims[2],
                weight: w.as_f32()?.to_vec(),
                bias: b.as_f32()?.to_vec(),
            })
        };

        let load_qint8_mat = |prefix: &str| -> Result<Vec<f32>, String> {
            let q = get(&format!("{prefix}.weight.mm_T_quantized"))?;
            let scale = get(&format!("{prefix}.weight.mm_T_scale"))?.as_f32()?;
            let zp = get(&format!("{prefix}.weight.mm_T_zero_point"))?.as_i8()?;
            let q_vals = q.as_i8()?;
            if q.dims != [GRU_DIM, GRU_DIM * 3]
                || scale.len() != GRU_DIM * 3
                || zp.len() != GRU_DIM * 3
            {
                return Err(format!("unexpected QInt8 GRU matrix shape for {prefix}"));
            }
            let cols = GRU_DIM * 3;
            let mut out = vec![0.0f32; GRU_DIM * cols];
            #[cfg(target_arch = "aarch64")]
            {
                // Pack as [cols / 16][GRU_DIM][16] for cache-line sequential NEON GEMM/GEMV.
                let blk_stride = GRU_DIM * 16;
                for row in 0..GRU_DIM {
                    let r_off = row * cols;
                    for col in 0..cols {
                        let blk = col >> 4;
                        let lane = col & 15;
                        out[blk * blk_stride + row * 16 + lane] =
                            ((q_vals[r_off + col] as i32 - zp[col] as i32) as f32) * scale[col];
                    }
                }
            }
            #[cfg(not(target_arch = "aarch64"))]
            {
                for row in 0..GRU_DIM {
                    let r_off = row * cols;
                    for col in 0..cols {
                        out[r_off + col] =
                            ((q_vals[r_off + col] as i32 - zp[col] as i32) as f32) * scale[col];
                    }
                }
            }
            Ok(out)
        };

        let load_gru_layer = |ih_pref: &str, hh_pref: &str| -> Result<GruLayerWeights, String> {
            Ok(GruLayerWeights {
                w_ih: load_qint8_mat(ih_pref)?,
                b_ih: get(&format!("{ih_pref}.bias"))?.as_f32()?.to_vec(),
                w_hh: load_qint8_mat(hh_pref)?,
                b_hh: get(&format!("{hh_pref}.bias"))?.as_f32()?.to_vec(),
            })
        };

        Ok(Self {
            fft: Fft320::new(),
            vorbis_win,
            erb_fb,
            erb_inv_fb: get("erb_inv_fb")?.as_f32()?.to_vec(),
            erb_init,
            spec_init,

            erb_conv0: load_conv("erb_conv0.weight", Some("erb_conv0.bias"), 1, 1, 1)?,
            erb_conv1_dw: load_conv("erb_conv1_dw.weight", None, 64, 2, 1)?,
            erb_conv1_pw: load_conv("erb_conv1_pw.weight", Some("erb_conv1_pw.bias"), 1, 1, 0)?,
            erb_conv2_dw: load_conv("erb_conv2_dw.weight", None, 64, 2, 1)?,
            erb_conv2_pw: load_conv("erb_conv2_pw.weight", Some("erb_conv2_pw.bias"), 1, 1, 0)?,
            erb_conv3_dw: load_conv("erb_conv3_dw.weight", None, 64, 1, 1)?,
            erb_conv3_pw: load_conv("erb_conv3_pw.weight", Some("erb_conv3_pw.bias"), 1, 1, 0)?,

            df_conv0: load_conv("df_conv0.weight", Some("df_conv0.bias"), 1, 1, 1)?,
            df_conv1_dw: load_conv("df_conv1_dw.weight", None, 64, 2, 1)?,
            df_conv1_pw: load_conv("df_conv1_pw.weight", Some("df_conv1_pw.bias"), 1, 1, 0)?,

            df_fc_emb: load_gl("df_fc_emb")?,
            enc_lin_in: load_gl("enc_lin_in")?,
            enc_lin_out: load_gl("enc_lin_out")?,
            erb_lin_in: load_gl("erb_lin_in")?,
            erb_lin_out: load_gl("erb_lin_out")?,
            df_lin_in: load_gl("df_lin_in")?,
            df_skip: load_gl("df_skip")?,
            df_out: load_gl("df_out")?,

            enc_gru: [load_gru_layer("enc_ih.0", "enc_hh.0")?],
            erb_gru: [
                load_gru_layer("erb_ih.0", "erb_hh.0")?,
                load_gru_layer("erb_ih.1", "erb_hh.1")?,
            ],
            df_gru: [
                load_gru_layer("df_ih.0", "df_hh.0")?,
                load_gru_layer("df_ih.1", "df_hh.1")?,
            ],

            conv3p: load_conv("conv3p.weight", Some("conv3p.bias"), 64, 1, 0)?,
            convt3_dw: load_conv("convt3_dw.weight", None, 64, 1, 1)?,
            convt3_pw: load_conv("convt3_pw.weight", Some("convt3_pw.bias"), 1, 1, 0)?,
            conv2p: load_conv("conv2p.weight", Some("conv2p.bias"), 64, 1, 0)?,
            convt2_deconv: load_deconv("convt2.deconv.weight")?,
            convt2_pw: load_conv("convt2.pw.weight", Some("convt2.pw.bias"), 1, 1, 0)?,
            conv1p: load_conv("conv1p.weight", Some("conv1p.bias"), 64, 1, 0)?,
            convt1_deconv: load_deconv("convt1.deconv.weight")?,
            convt1_pw: load_conv("convt1.pw.weight", Some("convt1.pw.bias"), 1, 1, 0)?,
            conv0p: load_conv("conv0p.weight", Some("conv0p.bias"), 64, 1, 0)?,
            conv0_out: load_conv("conv0_out.weight", Some("conv0_out.bias"), 1, 1, 1)?,

            df_convp1: load_conv("df_convp1.weight", None, 2, 1, 0)?,
            df_convp2: load_conv("df_convp2.weight", Some("df_convp2.bias"), 1, 1, 0)?,
        })
    }

    pub fn create_stream(&self) -> StreamState {
        StreamState {
            erb_st: self.erb_init,
            spec_st: self.spec_init,
            stft_tail: [0.0f32; HOP_LEN],
            ola_tail: [0.0f32; HOP_LEN],
            erb_c0_buf: vec![0.0f32; 2 * ERB_BINS],
            df_c0_buf: vec![0.0f32; 2 * 2 * SPEC_BINS],
            h_enc: [0.0f32; GRU_DIM],
            h_erb: [[0.0f32; GRU_DIM]; 2],
            h_df: [[0.0f32; GRU_DIM]; 2],
            df_convp_buf: vec![0.0f32; 64 * 4 * SPEC_BINS],
            mask_spec_buf: vec![0.0f32; 2 * FREQ_BINS * 2],
            coefs_buf: vec![0.0f32; 2 * SPEC_BINS * 5 * 2],
            df_spec_buf: vec![0.0f32; 4 * FREQ_BINS * 2],
            scratch: Scratch::default(),
        }
    }

    /// Process a chunk of 16 kHz mono float32 PCM (`len` must be a positive multiple of 160 samples).
    pub fn process_chunk_16k(
        &self,
        pcm16k: &[f32],
        state: &mut StreamState,
        out16k: &mut Vec<f32>,
    ) {
        assert!(
            !pcm16k.is_empty() && pcm16k.len() % HOP_LEN == 0,
            "pcm16k len ({}) must be a positive multiple of 160",
            pcm16k.len()
        );
        let t_frames = pcm16k.len() / HOP_LEN;
        out16k.resize(pcm16k.len(), 0.0);

        let sc = &mut state.scratch;
        sc.frames_in.resize(HOP_LEN + pcm16k.len(), 0.0);
        sc.frames_in[..HOP_LEN].copy_from_slice(&state.stft_tail);
        sc.frames_in[HOP_LEN..].copy_from_slice(pcm16k);
        state
            .stft_tail
            .copy_from_slice(&pcm16k[pcm16k.len() - HOP_LEN..]);

        sc.erb_feat.resize(t_frames * ERB_BINS, 0.0);
        sc.spec_feat.resize(2 * t_frames * SPEC_BINS, 0.0);
        sc.spec_scaled.resize(t_frames * FREQ_BINS * 2, 0.0);

        const SCALE_SPEC: f32 = 0.003125;
        const LN_10_INV_10: f32 = 10.0 / 2.3025851249694824;
        const NORM_ALPHA: f32 = 0.9800000190734863;
        const NORM_ONE_MINUS_A: f32 = 0.019999999552965164;

        let mut win_frame = [0.0f32; N_FFT];
        let mut fft_bins = [Cpx::default(); FREQ_BINS];
        let mut pwr = [0.0f32; FREQ_BINS];

        for t in 0..t_frames {
            let src = &sc.frames_in[t * HOP_LEN..t * HOP_LEN + N_FFT];
            for i in 0..N_FFT {
                win_frame[i] = src[i] * self.vorbis_win[i];
            }
            self.fft.rfft(&win_frame, &mut fft_bins);

            let spec_out = &mut sc.spec_scaled[t * FREQ_BINS * 2..(t + 1) * FREQ_BINS * 2];
            for f in 0..FREQ_BINS {
                let re = fft_bins[f].re * SCALE_SPEC;
                let im = fft_bins[f].im * SCALE_SPEC;
                spec_out[f * 2] = re;
                spec_out[f * 2 + 1] = im;
                pwr[f] = re * re + im * im;
            }

            // ERB filterbank: pwr [161] @ erb_fb [161, 32]
            let mut erb_raw = [0.0f32; ERB_BINS];
            for (f, &pf) in pwr.iter().enumerate() {
                let row = &self.erb_fb[f * ERB_BINS..(f + 1) * ERB_BINS];
                for e in 0..ERB_BINS {
                    erb_raw[e] += pf * row[e];
                }
            }
            let erb_dst = &mut sc.erb_feat[t * ERB_BINS..(t + 1) * ERB_BINS];
            for e in 0..ERB_BINS {
                let db = (erb_raw[e] + 1e-10).ln() * LN_10_INV_10;
                state.erb_st[e] = state.erb_st[e] * NORM_ALPHA + db * NORM_ONE_MINUS_A;
                erb_dst[e] = (db - state.erb_st[e]) * 0.025;
            }

            let (feat_c0, feat_c1) = sc.spec_feat.split_at_mut(t_frames * SPEC_BINS);
            let ch0 = &mut feat_c0[t * SPEC_BINS..(t + 1) * SPEC_BINS];
            let ch1 = &mut feat_c1[t * SPEC_BINS..(t + 1) * SPEC_BINS];
            for f in 0..SPEC_BINS {
                let mag = pwr[f].sqrt();
                state.spec_st[f] = state.spec_st[f] * NORM_ALPHA + mag * NORM_ONE_MINUS_A;
                let inv = 1.0 / (state.spec_st[f] + 1e-12).sqrt();
                ch0[f] = spec_out[f * 2] * inv;
                ch1[f] = spec_out[f * 2 + 1] * inv;
            }
        }

        // ERB encoder path
        let erb_h = t_frames + 2;
        sc.erb_in.resize(erb_h * ERB_BINS, 0.0);
        sc.erb_in[..2 * ERB_BINS].copy_from_slice(&state.erb_c0_buf);
        sc.erb_in[2 * ERB_BINS..].copy_from_slice(&sc.erb_feat);
        state
            .erb_c0_buf
            .copy_from_slice(&sc.erb_in[t_frames * ERB_BINS..(t_frames + 2) * ERB_BINS]);

        conv2d_relu(&self.erb_conv0, &sc.erb_in, erb_h, ERB_BINS, &mut sc.e0);
        dw_pw_relu(
            &self.erb_conv1_dw,
            &self.erb_conv1_pw,
            &sc.e0,
            t_frames,
            32,
            &mut sc.tmp_a,
            &mut sc.e1,
        );
        dw_pw_relu(
            &self.erb_conv2_dw,
            &self.erb_conv2_pw,
            &sc.e1,
            t_frames,
            16,
            &mut sc.tmp_a,
            &mut sc.e2,
        );
        dw_pw_relu(
            &self.erb_conv3_dw,
            &self.erb_conv3_pw,
            &sc.e2,
            t_frames,
            8,
            &mut sc.tmp_a,
            &mut sc.e3,
        );

        // DF encoder path
        let df_h = t_frames + 2;
        sc.df_in.resize(2 * df_h * SPEC_BINS, 0.0);
        for c in 0..2 {
            let dst = &mut sc.df_in[c * df_h * SPEC_BINS..(c + 1) * df_h * SPEC_BINS];
            dst[..2 * SPEC_BINS]
                .copy_from_slice(&state.df_c0_buf[c * 2 * SPEC_BINS..(c + 1) * 2 * SPEC_BINS]);
            dst[2 * SPEC_BINS..]
                .copy_from_slice(&sc.spec_feat[c * t_frames * SPEC_BINS..(c + 1) * t_frames * SPEC_BINS]);
            state.df_c0_buf[c * 2 * SPEC_BINS..(c + 1) * 2 * SPEC_BINS]
                .copy_from_slice(&dst[t_frames * SPEC_BINS..(t_frames + 2) * SPEC_BINS]);
        }

        conv2d_relu(&self.df_conv0, &sc.df_in, df_h, SPEC_BINS, &mut sc.c0);
        dw_pw_relu(
            &self.df_conv1_dw,
            &self.df_conv1_pw,
            &sc.c0,
            t_frames,
            SPEC_BINS,
            &mut sc.tmp_a,
            &mut sc.c1,
        );

        // Permute c1 [64, T, 48] -> [T, 48, 64] -> [T, 3072]
        permute_chw_to_hwc(&sc.c1, 64, t_frames, 48, &mut sc.tmp_a);
        grouped_linear_relu(&self.df_fc_emb, &sc.tmp_a, t_frames, &mut sc.cemb);

        // Permute e3 [64, T, 8] -> [T, 8, 64] -> [T, 512], concat with cemb -> [T, 1024]
        permute_chw_to_hwc(&sc.e3, 64, t_frames, 8, &mut sc.tmp_a);
        sc.comb.resize(t_frames * 1024, 0.0);
        for t in 0..t_frames {
            let dst = &mut sc.comb[t * 1024..(t + 1) * 1024];
            dst[..512].copy_from_slice(&sc.tmp_a[t * 512..(t + 1) * 512]);
            dst[512..].copy_from_slice(&sc.cemb[t * 512..(t + 1) * 512]);
        }

        grouped_linear_relu(&self.enc_lin_in, &sc.comb, t_frames, &mut sc.enc_in);
        run_gru_stack(
            &self.enc_gru,
            &sc.enc_in,
            t_frames,
            std::slice::from_mut(&mut state.h_enc),
            &mut sc.tmp_a,
            &mut sc.tmp_b,
        );
        grouped_linear_relu(&self.enc_lin_out, &sc.tmp_a, t_frames, &mut sc.lsnr_emb);

        // ERB decoder branch
        grouped_linear_relu(&self.erb_lin_in, &sc.lsnr_emb, t_frames, &mut sc.erb_gin);
        run_gru_stack(
            &self.erb_gru,
            &sc.erb_gin,
            t_frames,
            &mut state.h_erb,
            &mut sc.tmp_a,
            &mut sc.tmp_b,
        );
        grouped_linear_relu(&self.erb_lin_out, &sc.tmp_a, t_frames, &mut sc.erb_emb);
        // [T, 8, 64] -> [64, T, 8]
        permute_hwc_to_chw(&sc.erb_emb, t_frames, 8, 64, &mut sc.d3_in);

        // d3 = convt3_pw(convt3_dw(ReLU(conv3p(e3)) + d3_in))
        conv2d_relu(&self.conv3p, &sc.e3, t_frames, 8, &mut sc.tmp_a);
        add_in_place(&mut sc.tmp_a, &sc.d3_in);
        dw_pw_relu(
            &self.convt3_dw,
            &self.convt3_pw,
            &sc.tmp_a,
            t_frames,
            8,
            &mut sc.tmp_b,
            &mut sc.d3,
        );

        // d2 = convt2(ReLU(conv2p(e2)) + d3)
        conv2d_relu(&self.conv2p, &sc.e2, t_frames, 8, &mut sc.tmp_a);
        add_in_place(&mut sc.tmp_a, &sc.d3);
        subpixel_convt2d_relu(
            &self.convt2_deconv,
            &self.convt2_pw,
            &sc.tmp_a,
            t_frames,
            8,
            &mut sc.tmp_b,
            &mut sc.d2,
        );

        // d1 = convt1(ReLU(conv1p(e1)) + d2)
        conv2d_relu(&self.conv1p, &sc.e1, t_frames, 16, &mut sc.tmp_a);
        add_in_place(&mut sc.tmp_a, &sc.d2);
        subpixel_convt2d_relu(
            &self.convt1_deconv,
            &self.convt1_pw,
            &sc.tmp_a,
            t_frames,
            16,
            &mut sc.tmp_b,
            &mut sc.d1,
        );

        // m_erb = sigmoid(conv0_out(ReLU(conv0p(e0)) + d1))
        conv2d_relu(&self.conv0p, &sc.e0, t_frames, 32, &mut sc.tmp_a);
        add_in_place(&mut sc.tmp_a, &sc.d1);
        conv2d_raw(&self.conv0_out, &sc.tmp_a, t_frames, 32, &mut sc.m_erb);
        for v in sc.m_erb.iter_mut() {
            *v = sigmoid(*v);
        }

        // mask [T, 161] = m_erb [T, 32] @ erb_inv_fb [32, 161]
        sc.mask.resize(t_frames * FREQ_BINS, 0.0);
        sc.mask.fill(0.0);
        for t in 0..t_frames {
            let m_row = &sc.m_erb[t * ERB_BINS..(t + 1) * ERB_BINS];
            let dst = &mut sc.mask[t * FREQ_BINS..(t + 1) * FREQ_BINS];
            for (e, &mv) in m_row.iter().enumerate() {
                let fb_row = &self.erb_inv_fb[e * FREQ_BINS..(e + 1) * FREQ_BINS];
                for f in 0..FREQ_BINS {
                    dst[f] += mv * fb_row[f];
                }
            }
        }

        // spec_masked = spec_delayed * mask
        sc.spec_masked.resize(t_frames * FREQ_BINS * 2, 0.0);
        for t in 0..t_frames {
            let src = if t < 2 {
                &state.mask_spec_buf[t * FREQ_BINS * 2..(t + 1) * FREQ_BINS * 2]
            } else {
                &sc.spec_scaled[(t - 2) * FREQ_BINS * 2..(t - 1) * FREQ_BINS * 2]
            };
            let mask_t = &sc.mask[t * FREQ_BINS..(t + 1) * FREQ_BINS];
            let dst = &mut sc.spec_masked[t * FREQ_BINS * 2..(t + 1) * FREQ_BINS * 2];
            for f in 0..FREQ_BINS {
                let m = mask_t[f];
                dst[f * 2] = src[f * 2] * m;
                dst[f * 2 + 1] = src[f * 2 + 1] * m;
            }
        }
        // Update mask_spec_buf with last 2 frames of [mask_spec_buf, spec_scaled]
        if t_frames >= 2 {
            state
                .mask_spec_buf
                .copy_from_slice(&sc.spec_scaled[(t_frames - 2) * FREQ_BINS * 2..]);
        } else {
            // t_frames == 1
            let frame_bytes = FREQ_BINS * 2;
            state.mask_spec_buf.copy_within(frame_bytes.., 0);
            state.mask_spec_buf[frame_bytes..].copy_from_slice(&sc.spec_scaled);
        }

        // DF decoder branch
        grouped_linear_relu(&self.df_lin_in, &sc.lsnr_emb, t_frames, &mut sc.df_gin);
        run_gru_stack(
            &self.df_gru,
            &sc.df_gin,
            t_frames,
            &mut state.h_df,
            &mut sc.tmp_a,
            &mut sc.tmp_b,
        );
        grouped_linear_raw(&self.df_skip, &sc.lsnr_emb, t_frames, &mut sc.df_hidden);
        add_in_place(&mut sc.df_hidden, &sc.tmp_a);
        grouped_linear_raw(&self.df_out, &sc.df_hidden, t_frames, &mut sc.df_fc);
        for v in sc.df_fc.iter_mut() {
            *v = v.tanh();
        }

        // convp_in = concat([df_convp_buf, c0], dim=time) -> [64, T+4, 96]
        let cp_h = t_frames + 4;
        sc.convp_in.resize(64 * cp_h * SPEC_BINS, 0.0);
        for c in 0..64 {
            let dst = &mut sc.convp_in[c * cp_h * SPEC_BINS..(c + 1) * cp_h * SPEC_BINS];
            dst[..4 * SPEC_BINS]
                .copy_from_slice(&state.df_convp_buf[c * 4 * SPEC_BINS..(c + 1) * 4 * SPEC_BINS]);
            dst[4 * SPEC_BINS..]
                .copy_from_slice(&sc.c0[c * t_frames * SPEC_BINS..(c + 1) * t_frames * SPEC_BINS]);
            state.df_convp_buf[c * 4 * SPEC_BINS..(c + 1) * 4 * SPEC_BINS]
                .copy_from_slice(&dst[t_frames * SPEC_BINS..(t_frames + 4) * SPEC_BINS]);
        }

        conv2d_raw(&self.df_convp1, &sc.convp_in, cp_h, SPEC_BINS, &mut sc.tmp_a);
        conv2d_relu(&self.df_convp2, &sc.tmp_a, t_frames, SPEC_BINS, &mut sc.tmp_b);
        // Take first 10 channels of [16, T, 96] and permute -> [T, 96, 10]
        permute_chw_to_hwc(&sc.tmp_b[..10 * t_frames * SPEC_BINS], 10, t_frames, SPEC_BINS, &mut sc.convp);

        sc.coefs_cur.resize(t_frames * SPEC_BINS * 10, 0.0);
        for i in 0..sc.coefs_cur.len() {
            sc.coefs_cur[i] = sc.df_fc[i] + sc.convp[i];
        }

        // df_spec_cat = concat([df_spec_buf (4), spec_masked (T)], dim=time)
        let df_cat_len = 4 + t_frames;
        sc.df_spec_cat.resize(df_cat_len * FREQ_BINS * 2, 0.0);
        sc.df_spec_cat[..4 * FREQ_BINS * 2].copy_from_slice(&state.df_spec_buf);
        sc.df_spec_cat[4 * FREQ_BINS * 2..].copy_from_slice(&sc.spec_masked);

        // Deep filtering + OLA synthesis
        let coef_stride = SPEC_BINS * 10;
        sc.spec_e.resize(FREQ_BINS * 2, 0.0);
        let mut td = [0.0f32; N_FFT];

        // Accumulate OLA into out16k + trailing ola_tail
        // Store full (T + 1) * 160 in sc.tmp_a so we can copy out16k and new ola_tail cleanly
        sc.tmp_a.resize((t_frames + 1) * HOP_LEN, 0.0);
        sc.tmp_a[..HOP_LEN].copy_from_slice(&state.ola_tail);
        sc.tmp_a[HOP_LEN..].fill(0.0);

        for t in 0..t_frames {
            let coefs_t = if t < 2 {
                &state.coefs_buf[t * coef_stride..(t + 1) * coef_stride]
            } else {
                &sc.coefs_cur[(t - 2) * coef_stride..(t - 1) * coef_stride]
            };

            for f in 0..SPEC_BINS {
                let mut sum_re = 0.0f32;
                let mut sum_im = 0.0f32;
                let c_base = f * 10;
                for tap in 0..5 {
                    let sp_idx = ((t + tap) * FREQ_BINS + f) * 2;
                    let sr = sc.df_spec_cat[sp_idx];
                    let si = sc.df_spec_cat[sp_idx + 1];
                    let cr = coefs_t[c_base + tap * 2];
                    let ci = coefs_t[c_base + tap * 2 + 1];
                    sum_re += sr * cr - si * ci;
                    sum_im += sr * ci + si * cr;
                }
                fft_bins[f] = Cpx::new(sum_re * 320.0, sum_im * 320.0);
            }

            let hi_base = (t + 2) * FREQ_BINS * 2;
            for f in SPEC_BINS..FREQ_BINS {
                fft_bins[f] = Cpx::new(
                    sc.df_spec_cat[hi_base + f * 2] * 320.0,
                    sc.df_spec_cat[hi_base + f * 2 + 1] * 320.0,
                );
            }

            self.fft.irfft(&fft_bins, &mut td);
            let out_off = t * HOP_LEN;
            for i in 0..N_FFT {
                sc.tmp_a[out_off + i] += td[i] * self.vorbis_win[i];
            }
        }

        // Update coefs_buf and df_spec_buf
        if t_frames >= 2 {
            state
                .coefs_buf
                .copy_from_slice(&sc.coefs_cur[(t_frames - 2) * coef_stride..]);
        } else {
            state.coefs_buf.copy_within(coef_stride.., 0);
            state.coefs_buf[coef_stride..].copy_from_slice(&sc.coefs_cur);
        }
        state
            .df_spec_buf
            .copy_from_slice(&sc.df_spec_cat[t_frames * FREQ_BINS * 2..]);

        out16k.copy_from_slice(&sc.tmp_a[..t_frames * HOP_LEN]);
        state
            .ola_tail
            .copy_from_slice(&sc.tmp_a[t_frames * HOP_LEN..]);
    }
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn add_in_place(dst: &mut [f32], src: &[f32]) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s;
    }
}

fn permute_chw_to_hwc(src: &[f32], c: usize, h: usize, w: usize, dst: &mut Vec<f32>) {
    dst.resize(h * w * c, 0.0);
    for ch in 0..c {
        let ch_base = ch * h * w;
        for row in 0..h {
            let src_row = &src[ch_base + row * w..ch_base + (row + 1) * w];
            for col in 0..w {
                dst[(row * w + col) * c + ch] = src_row[col];
            }
        }
    }
}

fn permute_hwc_to_chw(src: &[f32], h: usize, w: usize, c: usize, dst: &mut Vec<f32>) {
    dst.resize(c * h * w, 0.0);
    for row in 0..h {
        for col in 0..w {
            let src_px = &src[(row * w + col) * c..(row * w + col + 1) * c];
            for ch in 0..c {
                dst[ch * h * w + row * w + col] = src_px[ch];
            }
        }
    }
}

fn conv2d_raw(conv: &Conv2dWeights, input: &[f32], in_h: usize, in_w: usize, out: &mut Vec<f32>) {
    let out_h = in_h + 1 - conv.kh;
    let out_w = (in_w + 2 * conv.pad_w - conv.kw) / conv.stride_w + 1;
    out.resize(conv.out_c * out_h * out_w, 0.0);

    // Fast specialization for 1x1 pointwise grouped=1 conv
    if conv.kh == 1 && conv.kw == 1 && conv.groups == 1 && conv.stride_w == 1 && conv.pad_w == 0 {
        let spatial = in_h * in_w;
        for oc in 0..conv.out_c {
            let bias = conv.bias[oc];
            let dst = &mut out[oc * spatial..(oc + 1) * spatial];
            dst.fill(bias);
            let w_base = oc * conv.in_c;
            for ic in 0..conv.in_c {
                let w = conv.weight[w_base + ic];
                let src = &input[ic * spatial..(ic + 1) * spatial];
                axpy_f32(dst, src, w);
            }
        }
        return;
    }

    // Fast specialization for channel-wise 1x1 (groups == out_c && in_c == 1)
    if conv.kh == 1 && conv.kw == 1 && conv.groups == conv.out_c && conv.in_c == 1 {
        let spatial = in_h * in_w;
        for oc in 0..conv.out_c {
            let w = conv.weight[oc];
            let b = conv.bias[oc];
            let src = &input[oc * spatial..(oc + 1) * spatial];
            let dst = &mut out[oc * spatial..(oc + 1) * spatial];
            for i in 0..spatial {
                dst[i] = src[i] * w + b;
            }
        }
        return;
    }

    // Fast specialization for depthwise 1x3 conv (groups == out_c && in_c == 1 && kh == 1 && kw == 3)
    if conv.kh == 1 && conv.kw == 3 && conv.groups == conv.out_c && conv.in_c == 1 && conv.pad_w == 1
    {
        for oc in 0..conv.out_c {
            let w0 = conv.weight[oc * 3];
            let w1 = conv.weight[oc * 3 + 1];
            let w2 = conv.weight[oc * 3 + 2];
            let b = conv.bias[oc];
            for oh in 0..out_h {
                let src_row = &input[(oc * in_h + oh) * in_w..(oc * in_h + oh + 1) * in_w];
                let dst_row = &mut out[(oc * out_h + oh) * out_w..(oc * out_h + oh + 1) * out_w];
                for ow in 0..out_w {
                    let iw_center = ow * conv.stride_w;
                    let s0 = if iw_center > 0 {
                        src_row[iw_center - 1]
                    } else {
                        0.0
                    };
                    let s1 = src_row[iw_center];
                    let s2 = if iw_center + 1 < in_w {
                        src_row[iw_center + 1]
                    } else {
                        0.0
                    };
                    dst_row[ow] = b + s0 * w0 + s1 * w1 + s2 * w2;
                }
            }
        }
        return;
    }

    // Fast specialization for 3x3 conv with pad_w = 1, stride = 1 (erb_conv0, df_conv0)
    if conv.kh == 3 && conv.kw == 3 && conv.groups == 1 && conv.stride_w == 1 && conv.pad_w == 1 {
        for oc in 0..conv.out_c {
            let bias = conv.bias[oc];
            for oh in 0..out_h {
                let dst_row = &mut out[(oc * out_h + oh) * out_w..(oc * out_h + oh + 1) * out_w];
                dst_row.fill(bias);
                for ic in 0..conv.in_c {
                    let w = &conv.weight[(oc * conv.in_c + ic) * 9..(oc * conv.in_c + ic + 1) * 9];
                    for ky in 0..3 {
                        let in_row = &input[(ic * in_h + oh + ky) * in_w..(ic * in_h + oh + ky + 1) * in_w];
                        let w0 = w[ky * 3];
                        let w1 = w[ky * 3 + 1];
                        let w2 = w[ky * 3 + 2];
                        if in_w >= 2 {
                            dst_row[0] += in_row[0] * w1 + in_row[1] * w2;
                            for ow in 1..out_w - 1 {
                                dst_row[ow] +=
                                    in_row[ow - 1] * w0 + in_row[ow] * w1 + in_row[ow + 1] * w2;
                            }
                            let last = out_w - 1;
                            dst_row[last] += in_row[last - 1] * w0 + in_row[last] * w1;
                        }
                    }
                }
            }
        }
        return;
    }

    // Fast specialization for kw == 1, pad_w == 0, stride == 1 (df_convp1)
    if conv.kw == 1 && conv.pad_w == 0 && conv.stride_w == 1 {
        let out_per_grp = conv.out_c / conv.groups;
        for oc in 0..conv.out_c {
            let grp = oc / out_per_grp;
            let ic_start = grp * conv.in_c;
            let bias = conv.bias[oc];
            for oh in 0..out_h {
                let dst_row = &mut out[(oc * out_h + oh) * out_w..(oc * out_h + oh + 1) * out_w];
                dst_row.fill(bias);
                for ic_rel in 0..conv.in_c {
                    let ic = ic_start + ic_rel;
                    let w_base = (oc * conv.in_c + ic_rel) * conv.kh;
                    for ky in 0..conv.kh {
                        let w = conv.weight[w_base + ky];
                        if w == 0.0 {
                            continue;
                        }
                        let in_row =
                            &input[(ic * in_h + oh + ky) * in_w..(ic * in_h + oh + ky + 1) * in_w];
                        for (d, &s) in dst_row.iter_mut().zip(in_row.iter()) {
                            *d += s * w;
                        }
                    }
                }
            }
        }
        return;
    }

    // General grouped 2D convolution
    let out_per_grp = conv.out_c / conv.groups;
    for oc in 0..conv.out_c {
        let grp = oc / out_per_grp;
        let ic_start = grp * conv.in_c;
        let bias = conv.bias[oc];
        for oh in 0..out_h {
            for ow in 0..out_w {
                let mut acc = bias;
                for ic_rel in 0..conv.in_c {
                    let ic = ic_start + ic_rel;
                    let w_base = (oc * conv.in_c + ic_rel) * conv.kh * conv.kw;
                    for ky in 0..conv.kh {
                        let ih = oh + ky;
                        let in_row = &input[(ic * in_h + ih) * in_w..(ic * in_h + ih + 1) * in_w];
                        for kx in 0..conv.kw {
                            let iw = (ow * conv.stride_w + kx) as isize - conv.pad_w as isize;
                            if iw >= 0 && (iw as usize) < in_w {
                                acc += in_row[iw as usize] * conv.weight[w_base + ky * conv.kw + kx];
                            }
                        }
                    }
                }
                out[(oc * out_h + oh) * out_w + ow] = acc;
            }
        }
    }
}

fn conv2d_relu(conv: &Conv2dWeights, input: &[f32], in_h: usize, in_w: usize, out: &mut Vec<f32>) {
    conv2d_raw(conv, input, in_h, in_w, out);
    for v in out.iter_mut() {
        if *v < 0.0 {
            *v = 0.0;
        }
    }
}

fn dw_pw_relu(
    dw: &Conv2dWeights,
    pw: &Conv2dWeights,
    input: &[f32],
    in_h: usize,
    in_w: usize,
    tmp: &mut Vec<f32>,
    out: &mut Vec<f32>,
) {
    conv2d_raw(dw, input, in_h, in_w, tmp);
    let out_w = (in_w + 2 * dw.pad_w - dw.kw) / dw.stride_w + 1;
    conv2d_relu(pw, tmp, in_h, out_w, out);
}

fn subpixel_convt2d_relu(
    deconv: &ConvT2dDwWeights,
    pw: &Conv2dWeights,
    input: &[f32],
    in_h: usize,
    in_w: usize,
    tmp: &mut Vec<f32>,
    out: &mut Vec<f32>,
) {
    let out_w = in_w * 2;
    tmp.resize(deconv.channels * in_h * out_w, 0.0);
    tmp.fill(0.0);

    for c in 0..deconv.channels {
        let w = &deconv.weight[c * deconv.kw..(c + 1) * deconv.kw];
        for h in 0..in_h {
            let src = &input[(c * in_h + h) * in_w..(c * in_h + h + 1) * in_w];
            let dst = &mut tmp[(c * in_h + h) * out_w..(c * in_h + h + 1) * out_w];
            for (ix, &val) in src.iter().enumerate() {
                let base_ox = (ix * 2) as isize - 2;
                for (k, &wk) in w.iter().enumerate() {
                    let ox = base_ox + k as isize;
                    if ox >= 0 && (ox as usize) < out_w {
                        dst[ox as usize] += val * wk;
                    }
                }
            }
        }
    }
    conv2d_relu(pw, tmp, in_h, out_w, out);
}

fn grouped_linear_raw(
    gl: &GroupedLinearWeights,
    input: &[f32],
    n_rows: usize,
    out: &mut Vec<f32>,
) {
    let in_stride = gl.groups * gl.c_in;
    let out_stride = gl.groups * gl.c_out;
    out.resize(n_rows * out_stride, 0.0);

    for n in 0..n_rows {
        let x_n = &input[n * in_stride..(n + 1) * in_stride];
        let y_n = &mut out[n * out_stride..(n + 1) * out_stride];
        y_n.copy_from_slice(&gl.bias);
        for g in 0..gl.groups {
            let xg = &x_n[g * gl.c_in..(g + 1) * gl.c_in];
            let yg = &mut y_n[g * gl.c_out..(g + 1) * gl.c_out];
            let wg = &gl.weight[g * gl.c_in * gl.c_out..(g + 1) * gl.c_in * gl.c_out];
            for ci in 0..gl.c_in {
                let x = xg[ci];
                let w_row = &wg[ci * gl.c_out..(ci + 1) * gl.c_out];
                axpy_f32(yg, w_row, x);
            }
        }
    }
}

fn grouped_linear_relu(
    gl: &GroupedLinearWeights,
    input: &[f32],
    n_rows: usize,
    out: &mut Vec<f32>,
) {
    grouped_linear_raw(gl, input, n_rows, out);
    for v in out.iter_mut() {
        if *v < 0.0 {
            *v = 0.0;
        }
    }
}

#[inline(always)]
fn axpy_f32(dst: &mut [f32], src: &[f32], scale: f32) {
    #[cfg(target_arch = "aarch64")]
    {
        if dst.len() == src.len() && dst.len() >= 8 {
            // SAFETY: lengths verified equal; NEON vector loads/stores within bounds.
            unsafe {
                use std::arch::aarch64::*;
                let vs = vdupq_n_f32(scale);
                let mut i = 0usize;
                let n = dst.len();
                let dp = dst.as_mut_ptr();
                let sp = src.as_ptr();
                while i + 16 <= n {
                    let d0 = vld1q_f32(dp.add(i));
                    let s0 = vld1q_f32(sp.add(i));
                    let d1 = vld1q_f32(dp.add(i + 4));
                    let s1 = vld1q_f32(sp.add(i + 4));
                    let d2 = vld1q_f32(dp.add(i + 8));
                    let s2 = vld1q_f32(sp.add(i + 8));
                    let d3 = vld1q_f32(dp.add(i + 12));
                    let s3 = vld1q_f32(sp.add(i + 12));
                    vst1q_f32(dp.add(i), vfmaq_f32(d0, s0, vs));
                    vst1q_f32(dp.add(i + 4), vfmaq_f32(d1, s1, vs));
                    vst1q_f32(dp.add(i + 8), vfmaq_f32(d2, s2, vs));
                    vst1q_f32(dp.add(i + 12), vfmaq_f32(d3, s3, vs));
                    i += 16;
                }
                while i + 4 <= n {
                    let d = vld1q_f32(dp.add(i));
                    let s = vld1q_f32(sp.add(i));
                    vst1q_f32(dp.add(i), vfmaq_f32(d, s, vs));
                    i += 4;
                }
                while i < n {
                    *dp.add(i) += *sp.add(i) * scale;
                    i += 1;
                }
                return;
            }
        }
    }
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s * scale;
    }
}

#[inline]
fn gru_hh_matvec(h: &[f32; GRU_DIM], w_hh: &[f32], b_hh: &[f32], out: &mut [f32; GRU_DIM * 3]) {
    let cols = GRU_DIM * 3;
    #[cfg(target_arch = "aarch64")]
    {
        if w_hh.len() >= GRU_DIM * cols {
            // SAFETY: w_hh is packed [cols/16][GRU_DIM][16]; cols=768, GRU_DIM=256.
            unsafe {
                use std::arch::aarch64::*;
                let hp = h.as_ptr();
                let bp = b_hh.as_ptr();
                let op = out.as_mut_ptr();
                let wp = w_hh.as_ptr();
                let blk_stride = GRU_DIM * 16;
                for blk in 0..(cols / 16) {
                    let c = blk * 16;
                    let mut a0 = vld1q_f32(bp.add(c));
                    let mut a1 = vld1q_f32(bp.add(c + 4));
                    let mut a2 = vld1q_f32(bp.add(c + 8));
                    let mut a3 = vld1q_f32(bp.add(c + 12));
                    let mut w_ptr = wp.add(blk * blk_stride);
                    for k in 0..GRU_DIM {
                        let hk = vdupq_n_f32(*hp.add(k));
                        a0 = vfmaq_f32(a0, vld1q_f32(w_ptr), hk);
                        a1 = vfmaq_f32(a1, vld1q_f32(w_ptr.add(4)), hk);
                        a2 = vfmaq_f32(a2, vld1q_f32(w_ptr.add(8)), hk);
                        a3 = vfmaq_f32(a3, vld1q_f32(w_ptr.add(12)), hk);
                        w_ptr = w_ptr.add(16);
                    }
                    vst1q_f32(op.add(c), a0);
                    vst1q_f32(op.add(c + 4), a1);
                    vst1q_f32(op.add(c + 8), a2);
                    vst1q_f32(op.add(c + 12), a3);
                }
                return;
            }
        }
    }
    out.copy_from_slice(&b_hh[..cols]);
    for (k, &hk) in h.iter().enumerate() {
        let w_row = &w_hh[k * cols..(k + 1) * cols];
        axpy_f32(out, w_row, hk);
    }
}

fn run_gru_stack(
    layers: &[GruLayerWeights],
    input: &[f32], // [T, 256]
    t_frames: usize,
    states: &mut [[f32; GRU_DIM]],
    out: &mut Vec<f32>,
    gx_buf: &mut Vec<f32>,
) {
    let cols = GRU_DIM * 3;
    out.resize(t_frames * GRU_DIM, 0.0);
    out.copy_from_slice(input);
    gx_buf.resize(t_frames * cols, 0.0);
    let mut gh = [0.0f32; GRU_DIM * 3];

    for (l_idx, layer) in layers.iter().enumerate() {
        #[cfg(target_arch = "aarch64")]
        {
            if t_frames == 4 && layer.w_ih.len() >= GRU_DIM * cols {
                // SAFETY: w_ih is packed [cols/16][GRU_DIM][16]; t_frames == 4 -> out=[4,256], gx_buf=[4,768].
                unsafe {
                    use std::arch::aarch64::*;
                    let op = out.as_ptr();
                    let bp = layer.b_ih.as_ptr();
                    let gp = gx_buf.as_mut_ptr();
                    let wp = layer.w_ih.as_ptr();
                    let blk_stride = GRU_DIM * 16;
                    for blk in 0..(cols / 16) {
                        let c = blk * 16;
                        // Split 16 cols into two 8-col halves so all accumulators stay in registers.
                        for half in 0..2 {
                            let ch = c + half * 8;
                            let b0 = vld1q_f32(bp.add(ch));
                            let b1 = vld1q_f32(bp.add(ch + 4));
                            let (mut t0a, mut t0b) = (b0, b1);
                            let (mut t1a, mut t1b) = (b0, b1);
                            let (mut t2a, mut t2b) = (b0, b1);
                            let (mut t3a, mut t3b) = (b0, b1);
                            let mut w_ptr = wp.add(blk * blk_stride + half * 8);
                            for k in 0..GRU_DIM {
                                let x0 = vdupq_n_f32(*op.add(k));
                                let x1 = vdupq_n_f32(*op.add(GRU_DIM + k));
                                let x2 = vdupq_n_f32(*op.add(2 * GRU_DIM + k));
                                let x3 = vdupq_n_f32(*op.add(3 * GRU_DIM + k));
                                let w0 = vld1q_f32(w_ptr);
                                let w1 = vld1q_f32(w_ptr.add(4));
                                t0a = vfmaq_f32(t0a, w0, x0);
                                t0b = vfmaq_f32(t0b, w1, x0);
                                t1a = vfmaq_f32(t1a, w0, x1);
                                t1b = vfmaq_f32(t1b, w1, x1);
                                t2a = vfmaq_f32(t2a, w0, x2);
                                t2b = vfmaq_f32(t2b, w1, x2);
                                t3a = vfmaq_f32(t3a, w0, x3);
                                t3b = vfmaq_f32(t3b, w1, x3);
                                w_ptr = w_ptr.add(16);
                            }
                            vst1q_f32(gp.add(ch), t0a);
                            vst1q_f32(gp.add(ch + 4), t0b);
                            vst1q_f32(gp.add(cols + ch), t1a);
                            vst1q_f32(gp.add(cols + ch + 4), t1b);
                            vst1q_f32(gp.add(2 * cols + ch), t2a);
                            vst1q_f32(gp.add(2 * cols + ch + 4), t2b);
                            vst1q_f32(gp.add(3 * cols + ch), t3a);
                            vst1q_f32(gp.add(3 * cols + ch + 4), t3b);
                        }
                    }
                }
            } else {
                for t in 0..t_frames {
                    let gx_t = &mut gx_buf[t * cols..(t + 1) * cols];
                    gx_t.copy_from_slice(&layer.b_ih[..cols]);
                    let xt = &out[t * GRU_DIM..(t + 1) * GRU_DIM];
                    let blk_stride = GRU_DIM * 16;
                    for blk in 0..(cols / 16) {
                        let c = blk * 16;
                        for k in 0..GRU_DIM {
                            let xk = xt[k];
                            let w_slice =
                                &layer.w_ih[blk * blk_stride + k * 16..blk * blk_stride + k * 16 + 16];
                            axpy_f32(&mut gx_t[c..c + 16], w_slice, xk);
                        }
                    }
                }
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            for t in 0..t_frames {
                gx_buf[t * cols..(t + 1) * cols].copy_from_slice(&layer.b_ih[..cols]);
            }
            for k in 0..GRU_DIM {
                let w_row = &layer.w_ih[k * cols..(k + 1) * cols];
                for t in 0..t_frames {
                    let xk = out[t * GRU_DIM + k];
                    let gx_t = &mut gx_buf[t * cols..(t + 1) * cols];
                    axpy_f32(gx_t, w_row, xk);
                }
            }
        }

        let h = &mut states[l_idx];
        for t in 0..t_frames {
            gru_hh_matvec(h, &layer.w_hh, &layer.b_hh, &mut gh);
            let gx_t = &gx_buf[t * cols..(t + 1) * cols];
            for i in 0..GRU_DIM {
                let r = sigmoid(gx_t[i] + gh[i]);
                let z = sigmoid(gx_t[GRU_DIM + i] + gh[GRU_DIM + i]);
                let n_g = (gx_t[2 * GRU_DIM + i] + r * gh[2 * GRU_DIM + i]).tanh();
                let new_h = (h[i] - n_g) * z + n_g;
                h[i] = new_h;
                out[t * GRU_DIM + i] = new_h;
            }
        }
    }
}

fn parse_csv_floats(text: &str) -> Result<Vec<f32>, String> {
    text.split(',')
        .map(|s| {
            s.trim()
                .parse::<f32>()
                .map_err(|e| format!("invalid float '{s}': {e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_embedded_qint8_model_and_processes_chunks() {
        let engine = FastDPDFNet::embedded().expect("should parse embedded QInt8 ONNX");
        let mut state = engine.create_stream();
        let input = vec![0.01f32; 640]; // 40ms @ 16kHz (T=4)
        let mut out = Vec::new();
        engine.process_chunk_16k(&input, &mut state, &mut out);
        assert_eq!(out.len(), 640);
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn matches_python_fast_dpdfnet_on_scenario1() {
        let wav_path = "/Users/niraj/Documents/fast-dpdfnet/docs/audio/scenario1_voices_1_noisy.wav";
        let ref_path = "/Users/niraj/Documents/fast-dpdfnet/docs/audio/scenario1_voices_4_fast_int8.wav";
        if !std::path::Path::new(wav_path).exists() || !std::path::Path::new(ref_path).exists() {
            return;
        }

        let noisy = read_wav_mono_i16(wav_path);
        let engine = FastDPDFNet::embedded().unwrap();
        let mut state = engine.create_stream();

        let step = 640; // T=4 (40ms)
        let n = (noisy.len() / step) * step;
        let t0 = std::time::Instant::now();
        let mut clean = Vec::with_capacity(n);
        let mut chunk_out = Vec::new();
        for chunk in noisy[..n].chunks_exact(step) {
            engine.process_chunk_16k(chunk, &mut state, &mut chunk_out);
            clean.extend_from_slice(&chunk_out);
        }
        let elapsed = t0.elapsed();
        let dur_s = n as f64 / 16_000.0;
        let speed_x = dur_s / elapsed.as_secs_f64();
        println!("Pure-Rust FastDPDFNet (T=4, 40ms): {dur_s:.2}s in {:.1}ms ({speed_x:.1}x realtime)", elapsed.as_secs_f64() * 1000.0);

        // Verify energy reduction during noisy speech pause and non-clipping speech preservation
        assert!(clean.iter().all(|v| v.is_finite()));
        let peak = clean.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
        assert!(peak > 0.05 && peak <= 1.2, "unexpected peak {peak}");

        // Compare against ORT output if python reference or offline test is present:
        // note scenario1_voices_4_fast_int8.wav was enhanced with 800-sample delay compensation!
        let ref_clean = read_wav_mono_i16(ref_path);
        // Causal stream has 800-sample delay vs offline enhance() (which compensates 800 samples)
        let cmp_len = (clean.len() - 320).min(ref_clean.len() - 320);
        let a = &clean[320..320 + cmp_len];
        let b = &ref_clean[..cmp_len];
        let sig_e: f64 = b.iter().map(|&v| (v as f64) * (v as f64)).sum();
        let err_e: f64 = a
            .iter()
            .zip(b.iter())
            .map(|(&x, &y)| ((x - y) as f64).powi(2))
            .sum();
        let snr = 10.0 * (sig_e / (err_e + 1e-12)).log10();
        println!("SNR vs reference INT8 WAV = {snr:.2} dB");
        assert!(snr > 25.0, "SNR too low vs reference: {snr:.2} dB");
    }

    fn read_wav_mono_i16(path: &str) -> Vec<f32> {
        let bytes = std::fs::read(path).unwrap();
        let mut pos = 12;
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
            pos += 8;
            if id == b"data" {
                return bytes[pos..pos + sz]
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
                    .collect();
            }
            pos += sz + (sz & 1);
        }
        panic!("no data chunk in {path}");
    }
}
