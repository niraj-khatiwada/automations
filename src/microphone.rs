//! Real-time `fast-dpdfnet` global virtual microphone pipeline and controller.
//!
//! Audio flow while enabled:
//!   Active physical mic (CoreAudio HALOutput, auto-following or pinned)
//!     -> lock-free SPSC ring buffer
//!     -> dedicated worker thread: resample -> FastDPDFNet (16 kHz, QInt8) -> resample
//!     -> (automatic raw-mic passthrough fallback if denoiser ever faults)
//!     -> lock-free SPSC ring buffer
//!     -> virtual mic output stream (custom HAL AudioServerPlugIn "fast-dpdfnet Clean Mic")
//!     -> macOS global default input device (only active on-demand when an app reads audio)

use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::ffi::CStr;
use std::future::Future;
use std::os::raw::c_char;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context as TaskContext, Poll, Waker};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fast_dpdfnet::{FastDPDFNet, StreamingResampler};

use crate::bridge::{self, CleanMicBridgeStatus};
use crate::model::Store;

const RING_CAPACITY: usize = 32_768; // ~682 ms @ 48 kHz
const STEP_16K: usize = 160; // T = 1 frame (10 ms @ 16 kHz)
const MODEL_CHUNK_16K: usize = 640; // T = 4 frames (40 ms @ 16 kHz)
const ACTIVE_REFRESH_INTERVAL: Duration = Duration::from_secs(15);
const IDLE_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const STREAM_GAP_RESET_MS: u64 = 250;

static PIPELINE: OnceLock<Arc<AudioPipeline>> = OnceLock::new();
static MODEL_CACHE: OnceLock<Result<FastDPDFNet, String>> = OnceLock::new();
static PENDING_RESTORE: Mutex<Option<PendingRestore>> = Mutex::new(None);

#[derive(Debug, Clone)]
enum MenuBarAction {
    ToggleDenoiser(bool),
    SelectInput(String),
    SetPinShowOnAllSpaces(bool),
}

struct MenuBarSignalState {
    pending: bool,
    waker: Option<Waker>,
}

static MENU_BAR_ACTIONS: OnceLock<Mutex<VecDeque<MenuBarAction>>> = OnceLock::new();
static MENU_BAR_SIGNAL: Mutex<MenuBarSignalState> = Mutex::new(MenuBarSignalState {
    pending: false,
    waker: None,
});

fn push_menu_bar_action(action: MenuBarAction) {
    let queue = MENU_BAR_ACTIONS.get_or_init(|| Mutex::new(VecDeque::new()));
    if let Ok(mut q) = queue.lock() {
        q.push_back(action);
    }
    if let Ok(mut sig) = MENU_BAR_SIGNAL.lock() {
        sig.pending = true;
        if let Some(waker) = sig.waker.take() {
            waker.wake();
        }
    }
}

struct WaitForMenuBarAction;

impl Future for WaitForMenuBarAction {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let Ok(mut sig) = MENU_BAR_SIGNAL.lock() else {
            return Poll::Pending;
        };
        if sig.pending {
            sig.pending = false;
            Poll::Ready(())
        } else {
            sig.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

pub fn wait_for_menu_bar_action() -> impl Future<Output = ()> {
    WaitForMenuBarAction
}

extern "C" fn on_menu_bar_toggle_denoiser(enable: i32) {
    push_menu_bar_action(MenuBarAction::ToggleDenoiser(enable != 0));
}

extern "C" fn on_menu_bar_select_input(uid: *const c_char) {
    if uid.is_null() {
        return;
    }
    // SAFETY: Swift passes a valid NUL-terminated UTF-8 string scoped to the callback call.
    let uid = unsafe { CStr::from_ptr(uid) }.to_string_lossy().into_owned();
    if !uid.is_empty() {
        push_menu_bar_action(MenuBarAction::SelectInput(uid));
    }
}

/// Called from the status menu when "Show on all spaces" is toggled.
pub(crate) extern "C" fn on_menu_bar_set_pin_show_all_spaces(on: i32) {
    push_menu_bar_action(MenuBarAction::SetPinShowOnAllSpaces(on != 0));
}

fn cached_model() -> Result<&'static FastDPDFNet, String> {
    MODEL_CACHE
        .get_or_init(|| {
            let t0 = Instant::now();
            let res = FastDPDFNet::embedded().map_err(|err| err.to_string());
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            match &res {
                Ok(_) => bridge::clean_mic_log(
                    false,
                    &format!("rust: fast-dpdfnet model unpacked & cached in {ms:.1} ms"),
                ),
                Err(err) => bridge::clean_mic_log(
                    true,
                    &format!("rust: fast-dpdfnet model load failed in {ms:.1} ms: {err}"),
                ),
            }
            res
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingRestore {
    saved_default_uid: Option<String>,
    restore_global_default: bool,
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn pipeline() -> &'static Arc<AudioPipeline> {
    PIPELINE.get_or_init(|| {
        let p = Arc::new(AudioPipeline::new());
        bridge::clean_mic_set_callbacks(c_push_input, c_pull_output, c_on_app_shutdown);
        p
    })
}

unsafe extern "C" fn c_push_input(samples: *const f32, frame_count: u32, sample_rate: f64) {
    if samples.is_null() || frame_count == 0 {
        return;
    }
    let Some(p) = PIPELINE.get() else { return };
    if sample_rate > 0.0 {
        p.in_sample_rate_bits
            .store(sample_rate.to_bits(), Ordering::Relaxed);
    }

    let now_ms = epoch_ms();
    let prev_ms = p.last_push_ms.swap(now_ms, Ordering::Relaxed);
    if prev_ms > 0 && now_ms.saturating_sub(prev_ms) > STREAM_GAP_RESET_MS {
        p.stream_generation.fetch_add(1, Ordering::Release);
    }

    let slice = unsafe { std::slice::from_raw_parts(samples, frame_count as usize) };
    p.input_ring.push_slice(slice);

    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    if p.worker_waiting.load(Ordering::Acquire) {
        if let Ok(guard) = p.worker_wakeup.try_lock() {
            if let Some(thread) = guard.as_ref() {
                thread.unpark();
            }
        }
    }
}

unsafe extern "C" fn c_pull_output(samples: *mut f32, frame_count: u32, sample_rate: f64) {
    if samples.is_null() || frame_count == 0 {
        return;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(samples, frame_count as usize) };
    let Some(p) = PIPELINE.get() else {
        out.fill(0.0);
        return;
    };
    if sample_rate > 0.0 {
        p.out_sample_rate_bits
            .store(sample_rate.to_bits(), Ordering::Relaxed);
    }
    let read = p.output_ring.pop_slice(out);
    if read < out.len() {
        out[read..].fill(0.0);
    }
}

unsafe extern "C" fn c_on_app_shutdown() {
    shutdown_sync();
}

/// Synchronously stops audio and restores the saved macOS default mic on app quit.
pub fn shutdown_sync() {
    if let Some(p) = PIPELINE.get() {
        p.stop_worker();
    }
    let _ = bridge::clean_mic_stop();

    let restore = PENDING_RESTORE.lock().ok().and_then(|mut g| g.take());
    if let Some(r) = restore {
        if r.restore_global_default {
            let _ = bridge::clean_mic_restore_default_input(
                r.saved_default_uid.as_deref().unwrap_or(""),
            );
        }
    }
}

/// Lock-free single-producer / single-consumer ring buffer for f32 PCM samples.
struct SpscRingBuffer {
    buf: UnsafeCell<Box<[f32]>>,
    cap: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

unsafe impl Sync for SpscRingBuffer {}
unsafe impl Send for SpscRingBuffer {}

impl SpscRingBuffer {
    fn new(cap: usize) -> Self {
        assert!(cap.is_power_of_two());
        Self {
            buf: UnsafeCell::new(vec![0.0f32; cap].into_boxed_slice()),
            cap,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn mask(&self) -> usize {
        self.cap - 1
    }

    fn len(&self) -> usize {
        let tail = self.tail.load(Ordering::Acquire);
        let head = self.head.load(Ordering::Acquire);
        tail.wrapping_sub(head)
    }

    fn clear(&self) {
        let tail = self.tail.load(Ordering::Acquire);
        self.head.store(tail, Ordering::Release);
    }

    fn push_slice(&self, src: &[f32]) -> usize {
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Relaxed);
        let avail = self.cap - tail.wrapping_sub(head);
        let to_write = src.len().min(avail);
        if to_write == 0 {
            return 0;
        }
        let mask = self.mask();
        // SAFETY: SPSC contract ensures only producer writes to [tail..tail+to_write)
        let buf = unsafe { &mut *self.buf.get() };
        for (i, &sample) in src[..to_write].iter().enumerate() {
            buf[(tail + i) & mask] = sample;
        }
        self.tail.store(tail.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    fn pop_slice(&self, dst: &mut [f32]) -> usize {
        let tail = self.tail.load(Ordering::Acquire);
        let head = self.head.load(Ordering::Relaxed);
        let avail = tail.wrapping_sub(head);
        let to_read = dst.len().min(avail);
        if to_read == 0 {
            return 0;
        }
        let mask = self.mask();
        // SAFETY: SPSC contract ensures only consumer reads from [head..head+to_read)
        let buf = unsafe { &*self.buf.get() };
        for (i, slot) in dst[..to_read].iter_mut().enumerate() {
            *slot = buf[(head + i) & mask];
        }
        self.head.store(head.wrapping_add(to_read), Ordering::Release);
        to_read
    }

    fn drop_oldest(&self, count: usize) {
        let tail = self.tail.load(Ordering::Acquire);
        let head = self.head.load(Ordering::Relaxed);
        let avail = tail.wrapping_sub(head);
        let drop_n = count.min(avail);
        self.head.store(head.wrapping_add(drop_n), Ordering::Release);
    }
}

struct AudioPipeline {
    input_ring: SpscRingBuffer,
    output_ring: SpscRingBuffer,
    in_sample_rate_bits: AtomicU64,
    out_sample_rate_bits: AtomicU64,
    stream_generation: AtomicU64,
    last_push_ms: AtomicU64,
    worker_running: AtomicBool,
    worker_waiting: AtomicBool,
    passthrough_active: AtomicBool,
    worker_thread: Mutex<Option<JoinHandle<()>>>,
    worker_wakeup: Mutex<Option<thread::Thread>>,
    input_db_x10: AtomicI32,
    output_db_x10: AtomicI32,
    last_proc_us: AtomicU64,
    realtime_x10: AtomicU64,
    chunks_processed: AtomicU64,
    worker_error: Mutex<Option<String>>,
}

impl AudioPipeline {
    fn new() -> Self {
        Self {
            input_ring: SpscRingBuffer::new(RING_CAPACITY),
            output_ring: SpscRingBuffer::new(RING_CAPACITY),
            in_sample_rate_bits: AtomicU64::new(48_000.0f64.to_bits()),
            out_sample_rate_bits: AtomicU64::new(48_000.0f64.to_bits()),
            stream_generation: AtomicU64::new(0),
            last_push_ms: AtomicU64::new(0),
            worker_running: AtomicBool::new(false),
            worker_waiting: AtomicBool::new(false),
            passthrough_active: AtomicBool::new(false),
            worker_thread: Mutex::new(None),
            worker_wakeup: Mutex::new(None),
            input_db_x10: AtomicI32::new(-900),
            output_db_x10: AtomicI32::new(-900),
            last_proc_us: AtomicU64::new(0),
            realtime_x10: AtomicU64::new(0),
            chunks_processed: AtomicU64::new(0),
            worker_error: Mutex::new(None),
        }
    }

    fn start_worker(self: &Arc<Self>, initial_in_rate: f64, initial_out_rate: f64) -> Result<(), String> {
        let mut guard = self.worker_thread.lock().map_err(|_| "worker lock poisoned")?;
        if self.worker_running.load(Ordering::Acquire) && guard.is_some() {
            return Ok(());
        }

        self.input_ring.clear();
        self.output_ring.clear();
        self.last_push_ms.store(0, Ordering::Relaxed);
        self.in_sample_rate_bits
            .store(initial_in_rate.max(8000.0).to_bits(), Ordering::Relaxed);
        self.out_sample_rate_bits
            .store(initial_out_rate.max(8000.0).to_bits(), Ordering::Relaxed);
        self.passthrough_active.store(false, Ordering::Relaxed);
        self.input_db_x10.store(-900, Ordering::Relaxed);
        self.output_db_x10.store(-900, Ordering::Relaxed);
        self.last_proc_us.store(0, Ordering::Relaxed);
        self.realtime_x10.store(0, Ordering::Relaxed);
        self.chunks_processed.store(0, Ordering::Relaxed);
        if let Ok(mut err) = self.worker_error.lock() {
            *err = None;
        }

        self.worker_running.store(true, Ordering::Release);
        self.worker_waiting.store(false, Ordering::Release);
        let weak = Arc::clone(self);
        let handle = thread::Builder::new()
            .name("fast-dpdfnet-worker".into())
            .spawn(move || weak.run_worker())
            .map_err(|e| format!("failed to spawn denoiser worker: {e}"))?;
        if let Ok(mut wake) = self.worker_wakeup.lock() {
            *wake = Some(handle.thread().clone());
        }
        *guard = Some(handle);
        Ok(())
    }

    fn stop_worker(&self) {
        self.worker_running.store(false, Ordering::Release);
        if let Ok(mut wake) = self.worker_wakeup.lock() {
            if let Some(thread) = wake.take() {
                thread.unpark();
            }
        }
        if let Ok(mut guard) = self.worker_thread.lock() {
            if let Some(handle) = guard.take() {
                handle.thread().unpark();
                let _ = handle.join();
            }
        }
        self.input_ring.clear();
        self.output_ring.clear();
        self.passthrough_active.store(false, Ordering::Relaxed);
        self.input_db_x10.store(-900, Ordering::Relaxed);
        self.output_db_x10.store(-900, Ordering::Relaxed);
        self.last_proc_us.store(0, Ordering::Relaxed);
        self.realtime_x10.store(0, Ordering::Relaxed);
    }

    fn run_worker(&self) {
        let mut model: Option<&'static FastDPDFNet> = match cached_model() {
            Ok(m) => Some(m),
            Err(err) => {
                self.passthrough_active.store(true, Ordering::Relaxed);
                if let Ok(mut e) = self.worker_error.lock() {
                    *e = Some(format!(
                        "Denoiser unavailable ({err}); using raw mic passthrough."
                    ));
                }
                None
            }
        };
        let mut state = model.map(FastDPDFNet::create_stream);
        let mut cur_in_rate =
            f64::from_bits(self.in_sample_rate_bits.load(Ordering::Relaxed)).round() as u32;
        let mut cur_out_rate =
            f64::from_bits(self.out_sample_rate_bits.load(Ordering::Relaxed)).round() as u32;
        let mut in_resampler = StreamingResampler::new(cur_in_rate.max(8000), 16_000);
        let mut out_resampler = StreamingResampler::new(16_000, cur_out_rate.max(8000));
        let mut seen_generation = self.stream_generation.load(Ordering::Acquire);
        let mut burst_chunks: u32 = 0;
        let mut logged_first_chunk = false;

        bridge::clean_mic_log(
            false,
            &format!(
                "rust: worker started (in={} Hz out={} Hz model={})",
                cur_in_rate,
                cur_out_rate,
                if model.is_some() { "fast-dpdfnet" } else { "passthrough" }
            ),
        );

        let mut raw_in = vec![0.0f32; 2048];
        let mut resampled_in = Vec::with_capacity(1024);
        let mut pcm16k_queue = Vec::<f32>::with_capacity(4096);
        let mut clean16k = Vec::<f32>::with_capacity(MODEL_CHUNK_16K);
        let mut clean_out = Vec::<f32>::with_capacity(2048);
        let mut delay_line = vec![0.0f32; 800]; // 50 ms algorithmic alignment for metering

        while self.worker_running.load(Ordering::Acquire) {
            let gen_now = self.stream_generation.load(Ordering::Acquire);
            if gen_now != seen_generation {
                seen_generation = gen_now;
                burst_chunks = 0;
                in_resampler = StreamingResampler::new(cur_in_rate.max(8000), 16_000);
                out_resampler = StreamingResampler::new(16_000, cur_out_rate.max(8000));
                pcm16k_queue.clear();
                self.output_ring.clear();
                delay_line.fill(0.0);
                if let Some(m) = model {
                    state = Some(m.create_stream());
                }
            }

            let live_in =
                f64::from_bits(self.in_sample_rate_bits.load(Ordering::Relaxed)).round() as u32;
            if live_in >= 8000 && live_in != cur_in_rate {
                bridge::clean_mic_log(
                    false,
                    &format!("rust: worker input sample rate {cur_in_rate} -> {live_in} Hz"),
                );
                cur_in_rate = live_in;
                in_resampler = StreamingResampler::new(cur_in_rate, 16_000);
                pcm16k_queue.clear();
            }
            let live_out =
                f64::from_bits(self.out_sample_rate_bits.load(Ordering::Relaxed)).round() as u32;
            if live_out >= 8000 && live_out != cur_out_rate {
                bridge::clean_mic_log(
                    false,
                    &format!("rust: worker output sample rate {cur_out_rate} -> {live_out} Hz"),
                );
                cur_out_rate = live_out;
                out_resampler = StreamingResampler::new(16_000, cur_out_rate);
            }

            let read = self.input_ring.pop_slice(&mut raw_in);
            if read == 0 {
                self.worker_waiting.store(true, Ordering::Release);
                std::sync::atomic::fence(Ordering::SeqCst);
                if self.input_ring.len() == 0 && self.worker_running.load(Ordering::Acquire) {
                    thread::park();
                }
                self.worker_waiting.store(false, Ordering::Release);
                continue;
            }

            in_resampler.process(&raw_in[..read], &mut resampled_in);
            pcm16k_queue.extend_from_slice(&resampled_in);

            // Prevent runaway latency if system CPU is briefly saturated during a long call.
            let max_16k_backlog = MODEL_CHUNK_16K * 6;
            if pcm16k_queue.len() > max_16k_backlog {
                let drop_n = pcm16k_queue.len() - (MODEL_CHUNK_16K * 2);
                pcm16k_queue.drain(..drop_n);
            }

            loop {
                // Start with 10 ms (T = 1) chunks on wakeup for fast first-sound response,
                // then switch to 40 ms (T = 4) chunks for steady-state NEON efficiency.
                let chunk_target = if burst_chunks < 4 {
                    STEP_16K
                } else {
                    MODEL_CHUNK_16K
                };
                if pcm16k_queue.len() < chunk_target {
                    break;
                }
                let chunk = &pcm16k_queue[..chunk_target];
                let t0 = Instant::now();

                let mut used_passthrough = true;
                if let (Some(m), Some(st)) = (model, state.as_mut()) {
                    m.process_chunk_16k(chunk, st, &mut clean16k);
                    if clean16k.len() == chunk_target && clean16k.iter().all(|s| s.is_finite()) {
                        used_passthrough = false;
                    } else {
                        // Faulty output: fall back to clean raw passthrough rather than silence.
                        bridge::clean_mic_log(
                            true,
                            "rust: denoiser produced non-finite output; falling back to passthrough",
                        );
                        model = None;
                        state = None;
                        self.passthrough_active.store(true, Ordering::Relaxed);
                        if let Ok(mut err) = self.worker_error.lock() {
                            *err = Some(
                                "Denoiser output was non-finite; switched to raw mic passthrough."
                                    .into(),
                            );
                        }
                        clean16k.clear();
                        clean16k.extend_from_slice(chunk);
                    }
                } else {
                    clean16k.clear();
                    clean16k.extend_from_slice(chunk);
                }

                let dt_us = t0.elapsed().as_micros() as u64;

                delay_line.extend_from_slice(chunk);
                let aligned_in = &delay_line[..chunk_target];
                let in_db = rms_db(aligned_in);
                let out_db = rms_db(&clean16k);
                delay_line.drain(..chunk_target);

                self.input_db_x10
                    .store((in_db * 10.0).round() as i32, Ordering::Relaxed);
                self.output_db_x10
                    .store((out_db * 10.0).round() as i32, Ordering::Relaxed);
                if !used_passthrough {
                    self.last_proc_us.store(dt_us, Ordering::Relaxed);
                    if dt_us > 0 {
                        let audio_us = (chunk_target as u64 * 1_000_000) / 16_000;
                        let rt_x10 = ((audio_us * 10) / dt_us).min(9999);
                        self.realtime_x10.store(rt_x10, Ordering::Relaxed);
                    }
                } else {
                    self.last_proc_us.store(0, Ordering::Relaxed);
                    self.realtime_x10.store(0, Ordering::Relaxed);
                }
                self.chunks_processed.fetch_add(1, Ordering::Relaxed);
                burst_chunks = burst_chunks.saturating_add(1);
                if !logged_first_chunk {
                    logged_first_chunk = true;
                    bridge::clean_mic_log(
                        false,
                        &format!(
                            "rust: first denoised chunk ({} samples @ 16k -> {} -> {} Hz) in {:.2} ms",
                            chunk_target,
                            cur_in_rate,
                            cur_out_rate,
                            dt_us as f64 / 1000.0
                        ),
                    );
                }

                out_resampler.process(&clean16k, &mut clean_out);
                for sample in clean_out.iter_mut() {
                    *sample = if sample.is_finite() {
                        sample.clamp(-0.99, 0.99)
                    } else {
                        0.0
                    };
                }

                let max_out_buffered = (cur_out_rate as usize * 12) / 100; // 120 ms
                let target_out_buffered = (cur_out_rate as usize * 5) / 100; // 50 ms
                let cur_len = self.output_ring.len();
                if cur_len > max_out_buffered {
                    self.output_ring
                        .drop_oldest(cur_len.saturating_sub(target_out_buffered));
                }

                self.output_ring.push_slice(&clean_out);
                if let Some(virt_rate) = bridge::clean_mic_push_audio(&clean_out) {
                    self.out_sample_rate_bits
                        .store(virt_rate.to_bits(), Ordering::Relaxed);
                }
                pcm16k_queue.drain(..chunk_target);
            }
        }
        bridge::clean_mic_log(
            false,
            &format!(
                "rust: worker exited (chunks_processed={})",
                self.chunks_processed.load(Ordering::Relaxed)
            ),
        );
    }

    fn telemetry(&self) -> CleanMicTelemetry {
        let fallback_reason = self.worker_error.lock().ok().and_then(|g| g.clone());
        CleanMicTelemetry {
            input_db: self.input_db_x10.load(Ordering::Relaxed) as f32 / 10.0,
            output_db: self.output_db_x10.load(Ordering::Relaxed) as f32 / 10.0,
            last_proc_ms: self.last_proc_us.load(Ordering::Relaxed) as f32 / 1000.0,
            realtime_x: self.realtime_x10.load(Ordering::Relaxed) as f32 / 10.0,
            chunks_processed: self.chunks_processed.load(Ordering::Relaxed),
            passthrough_active: self.passthrough_active.load(Ordering::Relaxed),
            fallback_reason,
        }
    }
}

fn rms_db(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return -90.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    let rms = (sum_sq / samples.len() as f32).sqrt().max(1e-5);
    (20.0 * rms.log10()).clamp(-90.0, 0.0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CleanMicTelemetry {
    pub input_db: f32,
    pub output_db: f32,
    pub last_proc_ms: f32,
    pub realtime_x: f32,
    pub chunks_processed: u64,
    pub passthrough_active: bool,
    pub fallback_reason: Option<String>,
}

enum BackgroundEvent {
    Refreshed(CleanMicBridgeStatus),
    Toggled {
        enabled: bool,
        on_demand: bool,
        preferred_device: Option<String>,
        bridge_status: CleanMicBridgeStatus,
        saved_default_uid: Option<String>,
        default_overridden: bool,
        error: Option<String>,
    },
    DriverInstalled {
        ok: bool,
        error: Option<String>,
        bridge_status: CleanMicBridgeStatus,
    },
    ConfigUpdated(CleanMicBridgeStatus),
}

pub struct MicrophoneController {
    enabled: bool,
    on_demand: bool,
    preferred_device: Option<String>,
    saved_default_uid: Option<String>,
    default_overridden: bool,
    bridge_status: CleanMicBridgeStatus,
    busy: bool,
    installing_driver: bool,
    last_error: Option<String>,
    last_refresh: Option<Instant>,
    last_seen_revision: u64,
    refresh_in_flight: bool,
    tx: Sender<BackgroundEvent>,
    rx: Receiver<BackgroundEvent>,
}

impl MicrophoneController {
    pub fn new(store: &Store) -> Self {
        let _ = pipeline();
        let (tx, rx) = mpsc::channel();
        // Keep app startup instant by deferring CoreAudio queries to the background worker/tick.
        let bridge_status = CleanMicBridgeStatus::default();

        let controller = Self {
            enabled: store.mic_enabled,
            on_demand: store.mic_on_demand,
            preferred_device: store.mic_preferred_device.clone(),
            saved_default_uid: store.mic_saved_default_uid.clone(),
            default_overridden: store.mic_default_overridden,
            bridge_status,
            busy: false,
            installing_driver: false,
            last_error: None,
            last_refresh: None,
            last_seen_revision: 0,
            refresh_in_flight: false,
            tx,
            rx,
        };

        if store.mic_enabled {
            set_pending_restore(Some(PendingRestore {
                saved_default_uid: store.mic_saved_default_uid.clone(),
                restore_global_default: store.mic_default_overridden,
            }));
        } else {
            let on_demand = store.mic_on_demand;
            let pref = store.mic_preferred_device.clone().unwrap_or_default();
            let restore_uid = store
                .mic_default_overridden
                .then(|| store.mic_saved_default_uid.clone().unwrap_or_default());
            let bg_tx = controller.tx.clone();
            thread::Builder::new()
                .name("clean-mic-init".into())
                .spawn(move || {
                    if let Some(uid) = restore_uid {
                        let _ = bridge::clean_mic_restore_default_input(&uid);
                    }
                    let status = bridge::clean_mic_set_config(on_demand, &pref);
                    let _ = bg_tx.send(BackgroundEvent::Refreshed(status));
                })
                .ok();
        }

        // Pre-unpack denoiser weights asynchronously so mic startup has zero model-load latency.
        thread::Builder::new()
            .name("fast-dpdfnet-warmup".into())
            .spawn(|| {
                let _ = cached_model();
            })
            .ok();

        bridge::menu_bar_set_audio_callbacks(
            on_menu_bar_toggle_denoiser,
            on_menu_bar_select_input,
        );

        controller
    }

    /// Starts global Clean Mic at app launch if it was previously enabled.
    pub fn bootstrap_if_enabled(&mut self) {
        if self.enabled {
            self.set_enabled(true);
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn on_demand(&self) -> bool {
        self.on_demand
    }

    pub fn preferred_device(&self) -> Option<&str> {
        self.preferred_device.as_deref()
    }

    pub fn bridge_status(&self) -> &CleanMicBridgeStatus {
        &self.bridge_status
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn installing_driver(&self) -> bool {
        self.installing_driver
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error
            .as_deref()
            .or(self.bridge_status.error.as_deref())
    }

    pub fn telemetry(&self) -> CleanMicTelemetry {
        pipeline().telemetry()
    }

    pub fn set_enabled(&mut self, enable: bool) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.last_error = None;

        let on_demand = self.on_demand;
        let preferred_device = self.preferred_device.clone();
        let saved_default_uid = self.saved_default_uid.clone();
        let default_overridden = self.default_overridden;
        let tx = self.tx.clone();

        thread::Builder::new()
            .name("clean-mic-toggle".into())
            .spawn(move || {
                let evt = if enable {
                    enable_flow(
                        on_demand,
                        preferred_device,
                        saved_default_uid,
                        default_overridden,
                    )
                } else {
                    disable_flow(on_demand, preferred_device, saved_default_uid)
                };
                let _ = tx.send(evt);
            })
            .ok();
    }

    pub fn set_on_demand(&mut self, on_demand: bool, store: &mut Store) {
        self.on_demand = on_demand;
        store.mic_on_demand = on_demand;
        store.save();

        let pref = self.preferred_device.clone().unwrap_or_default();
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("clean-mic-config".into())
            .spawn(move || {
                let status = bridge::clean_mic_set_config(on_demand, &pref);
                let _ = tx.send(BackgroundEvent::ConfigUpdated(status));
            })
            .ok();
    }

    pub fn set_preferred_device(&mut self, uid: Option<String>, store: &mut Store) {
        let normalized = uid.filter(|s| !s.trim().is_empty());
        self.preferred_device = normalized.clone();
        store.mic_preferred_device = normalized.clone();
        store.save();

        let on_demand = self.on_demand;
        let pref = normalized.unwrap_or_default();
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("clean-mic-device".into())
            .spawn(move || {
                let status = bridge::clean_mic_set_config(on_demand, &pref);
                let _ = tx.send(BackgroundEvent::ConfigUpdated(status));
            })
            .ok();
    }

    pub fn install_driver(&mut self) {
        if self.installing_driver || self.busy {
            return;
        }
        self.installing_driver = true;
        self.last_error = None;
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("clean-mic-driver-install".into())
            .spawn(move || {
                let res = bridge::clean_mic_install_driver();
                let bridge_status = bridge::clean_mic_status();
                let _ = tx.send(BackgroundEvent::DriverInstalled {
                    ok: res.ok,
                    error: res.error,
                    bridge_status,
                });
            })
            .ok();
    }

    pub fn request_mic_permission(&mut self) {
        if self.refresh_in_flight {
            return;
        }
        self.refresh_in_flight = true;
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("clean-mic-permission".into())
            .spawn(move || {
                let _ = bridge::clean_mic_request_permission();
                let bridge_status = bridge::clean_mic_status();
                let _ = tx.send(BackgroundEvent::Refreshed(bridge_status));
            })
            .ok();
    }

    pub fn open_mic_settings(&self) {
        bridge::clean_mic_open_mic_settings();
    }

    pub fn trigger_refresh(&mut self) {
        if self.refresh_in_flight {
            return;
        }
        self.refresh_in_flight = true;
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("clean-mic-refresh".into())
            .spawn(move || {
                let bridge_status = bridge::clean_mic_status();
                let _ = tx.send(BackgroundEvent::Refreshed(bridge_status));
            })
            .ok();
    }

    /// Drains any audio actions triggered from the macOS status bar menu.
    pub fn drain_menu_bar_actions(&mut self, store: &mut Store) -> bool {
        let Some(queue) = MENU_BAR_ACTIONS.get() else {
            return false;
        };
        let actions: Vec<MenuBarAction> = match queue.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => return false,
        };
        if actions.is_empty() {
            return false;
        }

        let mut changed = false;
        for action in actions {
            match action {
                MenuBarAction::ToggleDenoiser(enable) => {
                    if !self.busy {
                        store.mic_enabled = enable;
                        store.save();
                        self.set_enabled(enable);
                        changed = true;
                    }
                }
                MenuBarAction::SelectInput(uid) => {
                    if self.enabled || self.preferred_device.is_some() {
                        self.saved_default_uid = Some(uid.clone());
                        store.mic_saved_default_uid = Some(uid.clone());
                        if self.default_overridden {
                            set_pending_restore(Some(PendingRestore {
                                saved_default_uid: Some(uid.clone()),
                                restore_global_default: true,
                            }));
                        }
                        self.set_preferred_device(Some(uid), store);
                    } else {
                        self.trigger_refresh();
                    }
                    changed = true;
                }
                MenuBarAction::SetPinShowOnAllSpaces(on) => {
                    store.pin_show_on_all_spaces = on;
                    store.save();
                    bridge::set_pin_show_on_all_spaces(on);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Polls async completions and refreshes CoreAudio state while viewing Microphone or running.
    pub fn tick(&mut self, now: Instant, observe: bool, store: &mut Store) -> bool {
        let mut changed = self.drain_menu_bar_actions(store);

        while let Ok(evt) = self.rx.try_recv() {
            match evt {
                BackgroundEvent::Refreshed(b) => {
                    self.refresh_in_flight = false;
                    self.last_refresh = Some(now);
                    if !self.busy && self.enabled && !b.running {
                        bridge::clean_mic_log(
                            true,
                            &format!(
                                "rust: bridge stopped unexpectedly while enabled (err={}); syncing UI off",
                                b.error.as_deref().unwrap_or("none")
                            ),
                        );
                        pipeline().stop_worker();
                        set_pending_restore(None);
                        self.enabled = false;
                        self.default_overridden = false;
                        self.saved_default_uid = None;
                        self.last_error = b.error.clone();
                        store.mic_enabled = false;
                        store.mic_default_overridden = false;
                        store.mic_saved_default_uid = None;
                        store.save();
                        self.bridge_status = b;
                        changed = true;
                    } else if b != self.bridge_status {
                        self.bridge_status = b;
                        changed = true;
                    }
                }
                BackgroundEvent::ConfigUpdated(b) => {
                    if !self.busy && self.enabled && !b.running {
                        bridge::clean_mic_log(
                            true,
                            &format!(
                                "rust: bridge stopped unexpectedly while enabled (err={}); syncing UI off",
                                b.error.as_deref().unwrap_or("none")
                            ),
                        );
                        pipeline().stop_worker();
                        set_pending_restore(None);
                        self.enabled = false;
                        self.default_overridden = false;
                        self.saved_default_uid = None;
                        self.last_error = b.error.clone();
                        store.mic_enabled = false;
                        store.mic_default_overridden = false;
                        store.mic_saved_default_uid = None;
                        store.save();
                        self.bridge_status = b;
                        changed = true;
                    } else if b != self.bridge_status {
                        self.bridge_status = b;
                        changed = true;
                    }
                }
                BackgroundEvent::Toggled {
                    enabled,
                    on_demand,
                    preferred_device,
                    bridge_status,
                    saved_default_uid,
                    default_overridden,
                    error,
                } => {
                    self.busy = false;
                    self.enabled = enabled;
                    self.on_demand = on_demand;
                    self.preferred_device = preferred_device.clone();
                    self.saved_default_uid = saved_default_uid.clone();
                    self.default_overridden = default_overridden;
                    self.bridge_status = bridge_status;
                    self.last_error = error;
                    self.last_refresh = Some(now);

                    store.mic_enabled = enabled;
                    store.mic_on_demand = on_demand;
                    store.mic_preferred_device = preferred_device;
                    store.mic_saved_default_uid = saved_default_uid.clone();
                    store.mic_default_overridden = default_overridden;
                    store.save();

                    if default_overridden {
                        set_pending_restore(Some(PendingRestore {
                            saved_default_uid,
                            restore_global_default: default_overridden,
                        }));
                    } else {
                        set_pending_restore(None);
                    }
                    changed = true;
                }
                BackgroundEvent::DriverInstalled {
                    ok,
                    error,
                    bridge_status,
                } => {
                    self.installing_driver = false;
                    self.bridge_status = bridge_status;
                    self.last_error = if ok { None } else { error };
                    self.last_refresh = Some(now);
                    changed = true;
                }
            }
        }

        // Recover store if startup crash recovery restored system default while disabled
        if !self.enabled && !self.busy && store.mic_default_overridden {
            store.mic_default_overridden = false;
            store.mic_saved_default_uid = None;
            store.save();
            self.default_overridden = false;
            self.saved_default_uid = None;
            changed = true;
        }

        let rev = bridge::clean_mic_revision();
        let revision_changed = rev != self.last_seen_revision;
        let interval = if self.enabled {
            ACTIVE_REFRESH_INTERVAL
        } else {
            IDLE_REFRESH_INTERVAL
        };
        let fallback_due = (observe || self.enabled)
            && self
                .last_refresh
                .is_none_or(|last| now.duration_since(last) >= interval);

        if (revision_changed || fallback_due) && !self.refresh_in_flight {
            self.last_seen_revision = rev;
            self.last_refresh = Some(now);
            self.trigger_refresh();
        }

        if observe && self.bridge_status.streams_running {
            changed = true;
        }

        changed
    }
}

fn set_pending_restore(val: Option<PendingRestore>) {
    if let Ok(mut guard) = PENDING_RESTORE.lock() {
        *guard = val;
    }
}

fn enable_flow(
    on_demand: bool,
    preferred_device: Option<String>,
    prev_default_uid: Option<String>,
    prev_default_overridden: bool,
) -> BackgroundEvent {
    let initial = bridge::clean_mic_set_config(
        on_demand,
        preferred_device.as_deref().unwrap_or(""),
    );
    if initial.mic_permission == "not_determined" {
        let _ = bridge::clean_mic_request_permission();
    }

    let in_rate = if initial.active_physical_sample_rate > 0.0 {
        initial.active_physical_sample_rate
    } else {
        48_000.0
    };
    let out_rate = if initial.virtual_mic_sample_rate > 0.0 {
        initial.virtual_mic_sample_rate
    } else {
        48_000.0
    };

    if let Err(err) = pipeline().start_worker(in_rate, out_rate) {
        return BackgroundEvent::Toggled {
            enabled: false,
            on_demand,
            preferred_device,
            bridge_status: initial,
            saved_default_uid: prev_default_uid,
            default_overridden: prev_default_overridden,
            error: Some(err),
        };
    }

    let t0 = Instant::now();
    let bridge_status = bridge::clean_mic_start();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    if !bridge_status.running || bridge_status.virtual_mic_name.is_empty() {
        pipeline().stop_worker();
        let err = bridge_status
            .error
            .clone()
            .unwrap_or_else(|| "Failed to start Clean Mic audio pipeline.".into());
        bridge::clean_mic_log(
            true,
            &format!("rust: enable_flow failed in {elapsed_ms:.1} ms: {err}"),
        );
        return BackgroundEvent::Toggled {
            enabled: false,
            on_demand,
            preferred_device,
            bridge_status,
            saved_default_uid: prev_default_uid,
            default_overridden: false,
            error: Some(err),
        };
    }
    bridge::clean_mic_log(
        false,
        &format!(
            "rust: enable_flow active in {elapsed_ms:.1} ms: virt='{}' phys='{}' on_demand={}",
            bridge_status.virtual_mic_name,
            bridge_status.active_physical_mic_name,
            bridge_status.on_demand
        ),
    );

    let saved_default = if !bridge_status.saved_default_uid.is_empty() {
        Some(bridge_status.saved_default_uid.clone())
    } else {
        prev_default_uid
    };
    let default_overridden = bridge_status.did_set_system_default || prev_default_overridden;

    BackgroundEvent::Toggled {
        enabled: true,
        on_demand,
        preferred_device,
        bridge_status,
        saved_default_uid: saved_default,
        default_overridden,
        error: None,
    }
}

fn disable_flow(
    on_demand: bool,
    preferred_device: Option<String>,
    prev_default_uid: Option<String>,
) -> BackgroundEvent {
    let bridge_status = bridge::clean_mic_stop();
    pipeline().stop_worker();

    if bridge_status.system_default_is_clean_mic {
        let _ = bridge::clean_mic_restore_default_input(
            prev_default_uid.as_deref().unwrap_or(""),
        );
    }

    let final_bridge = bridge::clean_mic_status();
    BackgroundEvent::Toggled {
        enabled: false,
        on_demand,
        preferred_device,
        bridge_status: final_bridge,
        saved_default_uid: None,
        default_overridden: false,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spsc_ring_buffer_wraps_and_drops_cleanly() {
        let ring = SpscRingBuffer::new(16);
        assert_eq!(ring.len(), 0);

        let a = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(ring.push_slice(&a), 10);
        assert_eq!(ring.len(), 10);

        let mut out = [0.0f32; 6];
        assert_eq!(ring.pop_slice(&mut out), 6);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(ring.len(), 4);

        let b = [11.0f32, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0];
        assert_eq!(ring.push_slice(&b), 8);
        assert_eq!(ring.len(), 12);

        ring.drop_oldest(5);
        assert_eq!(ring.len(), 7);
        let mut rest = [0.0f32; 7];
        assert_eq!(ring.pop_slice(&mut rest), 7);
        assert_eq!(rest, [12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0]);
    }

    #[test]
    fn live_detection_reports_coreaudio_state() {
        let live = crate::bridge::clean_mic_status();
        println!("live bridge={live:?}");
    }
}
