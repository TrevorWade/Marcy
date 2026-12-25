//! Desktop [`AudioBackend`] implementation (Windows, macOS, Linux).
//!
//! Compiled only under `#[cfg(not(target_os = "android"))]`. Unlike [`super::android`] — which
//! delegates decoding, DSP, crossfading, and MediaSession handling to Kotlin/Media3 — this module
//! performs the full audio pipeline in Rust on a dedicated worker thread:
//! 1. Demux/decode via `symphonia` ([`open_decoder`], [`decode_next_chunk`]).
//! 2. Surround-to-stereo downmix and linear sample-rate conversion to the CPAL device rate.
//! 3. Pitch-preserving tempo scaling via [`WsolaTimeStretch`] (`0.5x`–`3.0x`).
//! 4. Dual-deck equal-power crossfading ([`equal_power_gains`]) with audiobook suppression.
//! 5. 10-band RBJ biquad EQ ([`EqualizerDsp`]) or bypass soft limiting ([`soft_limit_interleaved`]).
//! 6. Lock-free-try CPAL audio output callback ([`fill_stereo_frames`]) + `souvlaki` SMTC/MPRIS.
//!
//! Critical invariants:
//! - The CPAL output callback **must never block**: [`fill_stereo_frames`] uses `try_lock()` and
//!   emits silence on lock contention or while paused.
//! - Stream errors set `stream_error: AtomicBool` (`SeqCst`); the worker drops the stream and
//!   retries `setup_cpal_output` once per second, rescaling DSP/crossfade state if the hot-plugged
//!   output device reports a new sample rate.
//! - `decoded.capacity()` is in **frames**, whereas `SampleBuffer::capacity()` is in total
//!   interleaved **samples** (`frames * channels`). Never compare them directly.

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::Accessor;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use tauri::{AppHandle, Manager, Runtime};
use walkdir::WalkDir;

use super::dsp::{equal_power_gains, soft_limit_interleaved, EqualizerDsp, WsolaTimeStretch};
use super::{
    AudioBackend, AudioEvent, AudioTrackItem, EqConfig, MediaType, PermissionStatus,
    PlaybackStatus, PlayerController, RemoteCommand,
};

/// Commands sent asynchronously from [`DesktopAudioEngine`] (Tauri/controller threads) to the
/// single-threaded [`run_audio_worker`] loop.
enum DesktopCmd {
    LoadAndPlay {
        track: AudioTrackItem,
        /// Target start offset in milliseconds.
        start_pos_ms: u64,
    },
    StageNext(Option<AudioTrackItem>),
    Play,
    Pause,
    /// Target seek position in milliseconds.
    Seek(u64),
    /// Linear volume gain in `0.0..=1.0`.
    SetVolume(f32),
    /// Playback speed multiplier in `0.5..=3.0`.
    SetSpeed(f32),
    /// Effective crossfade duration in milliseconds (`0..=12_000`).
    SetCrossfadeMs(u32),
    SetEq(EqConfig),
}

/// Ring buffer and transport flags shared between [`run_audio_worker`] (producer) and the
/// real-time CPAL audio callback (consumer).
struct SharedAudioBuffer {
    /// Interleaved **stereo** `f32` samples (`L, R, L, R, ...`) ready for output.
    /// Pre-allocated for 1 second at 48 kHz (`48_000 * 2` samples); worker targets ~250 ms fill.
    samples: VecDeque<f32>,
    /// Linear output volume gain (`0.0..=1.0`).
    volume: f32,
    paused: bool,
    /// Set when the active decoder hits EOF (and WSOLA tail is flushed). `TrackCompleted` fires
    /// only after the CPAL callback drains `samples` to empty.
    eof_reached: bool,
}

impl Default for SharedAudioBuffer {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(48_000 * 2),
            volume: 1.0,
            paused: true,
            eof_reached: false,
        }
    }
}

/// Desktop [`AudioBackend`] handle backed by a dedicated audio worker thread and OS media controls.
pub struct DesktopAudioEngine {
    tx: Sender<DesktopCmd>,
    smtc: Arc<Mutex<Option<MediaControls>>>,
}

impl DesktopAudioEngine {
    /// Initializes OS media controls (`souvlaki`) and spawns the background [`run_audio_worker`] thread.
    pub fn new<R: Runtime>(app: AppHandle<R>) -> Self {
        let (tx, rx) = mpsc::channel::<DesktopCmd>();
        let smtc = Arc::new(Mutex::new(init_smtc(&app)));

        let smtc_worker = smtc.clone();
        let app_worker = app.clone();
        thread::spawn(move || {
            run_audio_worker(rx, app_worker, smtc_worker);
        });

        Self { tx, smtc }
    }
}

/// Updates OS media-control metadata (title/artist/album/duration) and playing progress (`ms`).
fn update_smtc_track(
    smtc: &Arc<Mutex<Option<MediaControls>>>,
    track: &AudioTrackItem,
    position_ms: u64,
) {
    if let Ok(mut guard) = smtc.lock() {
        if let Some(controls) = guard.as_mut() {
            let dur = if track.duration_ms > 0 {
                Some(Duration::from_millis(track.duration_ms))
            } else {
                None
            };
            let _ = controls.set_metadata(MediaMetadata {
                title: Some(&track.title),
                artist: Some(&track.artist),
                album: Some(&track.album),
                duration: dur,
                cover_url: None,
            });
            let _ = controls.set_playback(MediaPlayback::Playing {
                progress: Some(souvlaki::MediaPosition(Duration::from_millis(position_ms))),
            });
        }
    }
}

impl AudioBackend for DesktopAudioEngine {
    fn load_and_play(&self, track: AudioTrackItem, start_pos_ms: u64) -> Result<(), String> {
        update_smtc_track(&self.smtc, &track, start_pos_ms);
        self.tx
            .send(DesktopCmd::LoadAndPlay {
                track,
                start_pos_ms,
            })
            .map_err(|e| e.to_string())
    }

    fn stage_next(&self, track: Option<AudioTrackItem>) -> Result<(), String> {
        self.tx
            .send(DesktopCmd::StageNext(track))
            .map_err(|e| e.to_string())
    }

    fn play(&self) -> Result<(), String> {
        if let Ok(mut guard) = self.smtc.lock() {
            if let Some(controls) = guard.as_mut() {
                let _ = controls.set_playback(MediaPlayback::Playing { progress: None });
            }
        }
        self.tx.send(DesktopCmd::Play).map_err(|e| e.to_string())
    }

    fn pause(&self) -> Result<(), String> {
        if let Ok(mut guard) = self.smtc.lock() {
            if let Some(controls) = guard.as_mut() {
                let _ = controls.set_playback(MediaPlayback::Paused { progress: None });
            }
        }
        self.tx.send(DesktopCmd::Pause).map_err(|e| e.to_string())
    }

    fn seek(&self, pos_ms: u64) -> Result<(), String> {
        self.tx
            .send(DesktopCmd::Seek(pos_ms))
            .map_err(|e| e.to_string())
    }

    fn set_volume(&self, gain: f32) -> Result<(), String> {
        self.tx
            .send(DesktopCmd::SetVolume(gain))
            .map_err(|e| e.to_string())
    }

    fn set_speed(&self, rate: f32) -> Result<(), String> {
        self.tx
            .send(DesktopCmd::SetSpeed(rate))
            .map_err(|e| e.to_string())
    }

    fn set_crossfade_ms(&self, duration_ms: u32) -> Result<(), String> {
        self.tx
            .send(DesktopCmd::SetCrossfadeMs(duration_ms))
            .map_err(|e| e.to_string())
    }

    fn set_eq(&self, config: EqConfig) -> Result<(), String> {
        self.tx
            .send(DesktopCmd::SetEq(config))
            .map_err(|e| e.to_string())
    }
}

/// Initializes `souvlaki` OS media controls (Windows SMTC, Linux MPRIS, macOS Now Playing).
///
/// On Windows, attaches the `"main"` webview `HWND` (required by SMTC). Failures log a warning
/// and degrade gracefully to `None` so audio playback still works without media keys.
fn init_smtc<R: Runtime>(app: &AppHandle<R>) -> Option<MediaControls> {
    #[cfg(target_os = "windows")]
    let hwnd = app
        .get_webview_window("main")
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as *mut std::ffi::c_void);
    #[cfg(not(target_os = "windows"))]
    let hwnd = None;

    let config = PlatformConfig {
        dbus_name: "marcy",
        display_name: "Marcy",
        hwnd,
    };

    let mut controls = match MediaControls::new(config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[Marcy] Warning: SMTC MediaControls init failed: {e:?}");
            return None;
        }
    };

    let app_handle = app.clone();
    if let Err(e) = controls.attach(move |event: MediaControlEvent| {
        let cmd = match event {
            MediaControlEvent::Play => Some(RemoteCommand::Play),
            MediaControlEvent::Pause => Some(RemoteCommand::Pause),
            MediaControlEvent::Toggle => Some(RemoteCommand::Toggle),
            MediaControlEvent::Next => Some(RemoteCommand::Next),
            MediaControlEvent::Previous => Some(RemoteCommand::Previous),
            MediaControlEvent::SetPosition(pos) => {
                Some(RemoteCommand::Seek(pos.0.as_millis() as u64))
            }
            _ => None,
        };
        if let Some(command) = cmd {
            if let Some(ctrl) = app_handle.try_state::<Arc<PlayerController<R>>>() {
                ctrl.handle_backend_event(AudioEvent::RemoteCommand { command });
            }
        }
    }) {
        eprintln!("[Marcy] Warning: SMTC attach failed: {e:?}");
        return None;
    }

    Some(controls)
}

/// Per-track decoding, resampling, and WSOLA time-stretching state owned solely by the worker thread.
struct ActiveDecoder {
    track: AudioTrackItem,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    /// Total track duration in milliseconds (from container metadata, or `track.duration_ms`).
    duration_ms: u64,
    /// Current decoded packet timestamp in milliseconds.
    position_ms: u64,
    /// Native decoded sample rate in Hz (updated per packet).
    src_sample_rate: u32,
    /// Native decoded channel count (updated per packet, >= 1).
    src_channels: usize,
    /// Fractional source-frame read cursor carried across packets during linear resampling.
    resample_pos: f64,
    /// Unconsumed interleaved stereo tail carried into the next packet for linear interpolation.
    pending_interleaved: Vec<f32>,
    /// Reusable conversion buffer from Symphonia's planar/packed `AudioBufferRef` to interleaved `f32`.
    sample_buf: Option<SampleBuffer<f32>>,
    /// Sample rate (Hz) and channel count that `sample_buf` was allocated for.
    sample_buf_rate: u32,
    sample_buf_channels: usize,
    /// Consecutive `ResetRequired` / `DecodeError` counter (capped at `64`).
    consecutive_decode_errors: u32,
    stretch: WsolaTimeStretch,
    eof: bool,
    /// Interleaved stereo `f32` samples produced by WSOLA and waiting to be mixed/pushed to CPAL.
    ready_samples: VecDeque<f32>,
}

/// Active dual-deck equal-power crossfade state.
///
/// Counts are in **stereo frames** (not interleaved samples).
struct CrossfadeMix {
    outgoing: ActiveDecoder,
    frames_done: usize,
    total_frames: usize,
}

/// Opens `track.uri` from the local filesystem, probes container format, and constructs its decoder.
///
/// Initializes [`WsolaTimeStretch`] for the active CPAL output rate (`dst_sample_rate` in Hz).
fn open_decoder(track: &AudioTrackItem, dst_sample_rate: u32) -> Result<ActiveDecoder, String> {
    let path = &track.uri;
    let file = File::open(path).map_err(|e| format!("Failed to open audio file: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = Path::new(path).extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Unsupported audio format: {e}"))?;

    let format = probed.format;
    let sym_track = format
        .default_track()
        .ok_or_else(|| "No default audio track found".to_string())?;
    let track_id = sym_track.id;
    let codec_params = sym_track.codec_params.clone();

    let src_sample_rate = codec_params.sample_rate.unwrap_or(44_100);
    let src_channels = codec_params.channels.map(|c| c.count()).unwrap_or(2);
    let duration_ms = match (codec_params.n_frames, codec_params.sample_rate) {
        (Some(n), Some(sr)) if sr > 0 => (n * 1000) / sr as u64,
        _ => track.duration_ms,
    };

    let decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Failed to initialize decoder: {e}"))?;

    Ok(ActiveDecoder {
        track: track.clone(),
        format,
        decoder,
        track_id,
        duration_ms,
        position_ms: 0,
        src_sample_rate,
        src_channels,
        resample_pos: 0.0,
        pending_interleaved: Vec::new(),
        sample_buf: None,
        sample_buf_rate: 0,
        sample_buf_channels: 0,
        consecutive_decode_errors: 0,
        stretch: WsolaTimeStretch::new(dst_sample_rate),
        eof: false,
        ready_samples: VecDeque::new(),
    })
}

/// Opens the default CPAL output device, builds a format-converting stream (`F32`, `I16`, `U16`),
/// and starts playback.
///
/// Returns `(stream, sample_rate_hz)`. Any runtime device/stream error sets `stream_error` so
/// [`run_audio_worker`] tears down and retries output initialization (handling hot-plug/unplug).
fn setup_cpal_output(
    shared: Arc<Mutex<SharedAudioBuffer>>,
    stream_error: Arc<AtomicBool>,
) -> Result<(Stream, u32), String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "No audio output device available".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("Failed to get default output config: {e}"))?;

    let sample_rate = supported.sample_rate().0;
    let channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let err_flag = stream_error.clone();
    let err_fn = move |err| {
        eprintln!("[Marcy] Audio output stream error: {err}");
        err_flag.store(true, Ordering::SeqCst);
    };

    let stream = match sample_format {
        SampleFormat::F32 => device.build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                fill_stereo_frames(data, channels, &shared, |s| s);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_output_stream(
            &config,
            move |data: &mut [i16], _| {
                fill_stereo_frames(data, channels, &shared, |s| {
                    (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
                });
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_output_stream(
            &config,
            move |data: &mut [u16], _| {
                fill_stereo_frames(data, channels, &shared, |s| {
                    ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16
                });
            },
            err_fn,
            None,
        ),
        other => return Err(format!("Unsupported output sample format: {other:?}")),
    }
    .map_err(|e| format!("Failed to build output stream: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("Failed to start output stream: {e}"))?;

    Ok((stream, sample_rate))
}

/// Real-time CPAL audio callback that drains interleaved stereo `f32` samples from `shared`.
///
/// Lock-safety invariant: uses `try_lock()` so the OS audio thread never blocks on the worker
/// thread; outputs silence (`convert(0.0)`) on contention or while `paused`. For devices with
/// `>2` channels, writes stereo to channels `0`/`1` and zeroes extra channels; for mono devices,
/// averages `(L + R) * 0.5`.
fn fill_stereo_frames<T: Copy>(
    out: &mut [T],
    out_channels: usize,
    shared: &Arc<Mutex<SharedAudioBuffer>>,
    convert: impl Fn(f32) -> T,
) {
    // Non-blocking lock: silence is preferable to blocking the real-time audio thread.
    let Ok(mut guard) = shared.try_lock() else {
        for sample in out.iter_mut() {
            *sample = convert(0.0);
        }
        return;
    };

    if guard.paused {
        for sample in out.iter_mut() {
            *sample = convert(0.0);
        }
        return;
    }

    let vol = guard.volume;
    for frame in out.chunks_mut(out_channels) {
        let raw_l = guard.samples.pop_front().unwrap_or(0.0);
        let raw_r = guard.samples.pop_front().unwrap_or(raw_l);
        let l = raw_l * vol;
        let r = raw_r * vol;
        if out_channels >= 2 {
            frame[0] = convert(l);
            frame[1] = convert(r);
            for ch in frame.iter_mut().skip(2) {
                *ch = convert(0.0);
            }
        } else if out_channels == 1 {
            frame[0] = convert((l + r) * 0.5);
        }
    }
}

/// Dispatches a backend [`AudioEvent`] to the managed `Arc<PlayerController<R>>`, if present.
fn emit_to_controller<R: Runtime>(app: &AppHandle<R>, event: AudioEvent) {
    if let Some(ctrl) = app.try_state::<Arc<PlayerController<R>>>() {
        ctrl.handle_backend_event(event);
    }
}

/// Main desktop audio worker loop spawned by [`DesktopAudioEngine::new`].
///
/// Polls every `8` ms to:
/// 1. Recover from CPAL stream errors / hot-plug changes (1-second retry cadence, rescaling DSP
///    and crossfade frame counts if the new device sample rate differs).
/// 2. Drain queued [`DesktopCmd`] commands.
/// 3. Trigger dual-deck equal-power crossfades for music tracks when wall-clock remaining time
///    (`remaining_ms / speed`) reaches effective crossfade duration.
/// 4. Keep `shared.samples` topped up to ~250 ms (`dst_sample_rate * 2 / 4` interleaved stereo
///    samples), running [`EqualizerDsp`] (or [`soft_limit_interleaved`] when EQ is bypassed).
/// 5. Emit `PositionTick` every `250` ms and `TrackCompleted` once `eof_reached && queued_len == 0`.
fn run_audio_worker<R: Runtime>(
    rx: Receiver<DesktopCmd>,
    app: AppHandle<R>,
    smtc: Arc<Mutex<Option<MediaControls>>>,
) {
    let shared = Arc::new(Mutex::new(SharedAudioBuffer::default()));
    let stream_error = Arc::new(AtomicBool::new(false));
    let (mut stream, mut dst_sample_rate) = match setup_cpal_output(shared.clone(), stream_error.clone()) {
        Ok((s, sr)) => (Some(s), sr),
        Err(e) => {
            emit_to_controller(&app, AudioEvent::Error { message: e });
            (None, 48_000)
        }
    };
    let mut last_stream_retry = Instant::now();

    let mut active: Option<ActiveDecoder> = None;
    let mut staged_next: Option<AudioTrackItem> = None;
    let mut crossfade: Option<CrossfadeMix> = None;
    let mut crossfade_ms: u32 = 0;
    let mut speed: f32 = 1.0;
    let mut eq_dsp = EqualizerDsp::new(dst_sample_rate, 2);
    let mut last_tick = Instant::now();
    let mut completed_emitted = false;
    let mut target_queue_samples = (dst_sample_rate as usize) * 2 / 4; // ~250ms stereo buffer

    loop {
        // Handle CPAL device disconnect/error flagged by the stream error callback.
        if stream_error.swap(false, Ordering::SeqCst) {
            stream = None;
            last_stream_retry = Instant::now();
        }
        if stream.is_none() && last_stream_retry.elapsed() >= Duration::from_secs(1) {
            last_stream_retry = Instant::now();
            match setup_cpal_output(shared.clone(), stream_error.clone()) {
                Ok((new_stream, new_sr)) => {
                    stream = Some(new_stream);
                    // Hot-plugged device changed sample rate: retune EQ, buffer target, WSOLA,
                    // and rescale in-flight crossfade frame progress proportionally.
                    if new_sr != dst_sample_rate {
                        let old_sr = dst_sample_rate.max(1);
                        dst_sample_rate = new_sr;
                        eq_dsp.set_sample_rate(new_sr);
                        target_queue_samples = (new_sr as usize) * 2 / 4;
                        if let Some(dec) = active.as_mut() {
                            dec.stretch = WsolaTimeStretch::new(new_sr);
                        }
                        if let Some(cf) = crossfade.as_mut() {
                            cf.outgoing.stretch = WsolaTimeStretch::new(new_sr);
                            cf.frames_done = ((cf.frames_done as u64 * new_sr as u64)
                                / old_sr as u64) as usize;
                            cf.total_frames = (((cf.total_frames as u64 * new_sr as u64)
                                / old_sr as u64) as usize)
                                .max(1);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("[Marcy] Audio output reconnect failed: {e}");
                }
            }
        }
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                DesktopCmd::LoadAndPlay {
                    track,
                    start_pos_ms,
                } => match open_decoder(&track, dst_sample_rate) {
                    Ok(mut dec) => {
                        if start_pos_ms > 0 {
                            let _ = seek_decoder(&mut dec, start_pos_ms);
                        }
                        {
                            let mut g = shared.lock().unwrap();
                            g.samples.clear();
                            g.paused = false;
                            g.eof_reached = false;
                        }
                        crossfade = None;
                        eq_dsp.reset_state();
                        completed_emitted = false;
                        emit_to_controller(
                            &app,
                            AudioEvent::PlaybackStateChanged {
                                status: PlaybackStatus::Playing,
                                position_ms: dec.position_ms,
                                duration_ms: dec.duration_ms,
                            },
                        );
                        active = Some(dec);
                    }
                    Err(e) => {
                        active = None;
                        crossfade = None;
                        emit_to_controller(&app, AudioEvent::Error { message: e });
                    }
                },
                DesktopCmd::StageNext(next) => {
                    staged_next = next;
                }
                DesktopCmd::Play => {
                    let mut g = shared.lock().unwrap();
                    g.paused = false;
                    drop(g);
                    if let Some(dec) = active.as_ref() {
                        emit_to_controller(
                            &app,
                            AudioEvent::PlaybackStateChanged {
                                status: PlaybackStatus::Playing,
                                position_ms: dec.position_ms,
                                duration_ms: dec.duration_ms,
                            },
                        );
                    }
                }
                DesktopCmd::Pause => {
                    let mut g = shared.lock().unwrap();
                    g.paused = true;
                    drop(g);
                    if let Some(dec) = active.as_ref() {
                        emit_to_controller(
                            &app,
                            AudioEvent::PlaybackStateChanged {
                                status: PlaybackStatus::Paused,
                                position_ms: dec.position_ms,
                                duration_ms: dec.duration_ms,
                            },
                        );
                    }
                }
                DesktopCmd::Seek(pos_ms) => {
                    if let Some(dec) = active.as_mut() {
                        crossfade = None;
                        eq_dsp.reset_state();
                        let _ = seek_decoder(dec, pos_ms);
                        let mut g = shared.lock().unwrap();
                        g.samples.clear();
                        g.eof_reached = false;
                        completed_emitted = false;
                        drop(g);
                        emit_to_controller(
                            &app,
                            AudioEvent::PositionTick {
                                position_ms: dec.position_ms,
                                duration_ms: dec.duration_ms,
                            },
                        );
                    }
                }
                DesktopCmd::SetVolume(vol) => {
                    shared.lock().unwrap().volume = vol.clamp(0.0, 1.0);
                }
                DesktopCmd::SetSpeed(rate) => {
                    speed = rate.clamp(0.5, 3.0);
                }
                DesktopCmd::SetCrossfadeMs(ms) => {
                    crossfade_ms = ms.min(12_000);
                }
                DesktopCmd::SetEq(config) => {
                    eq_dsp.set_config(config);
                }
            }
        }

        let (is_paused, queued_len, eof_reached) = {
            let g = shared.lock().unwrap();
            (g.paused, g.samples.len(), g.eof_reached)
        };

        // Check dual-deck crossfade trigger cleanly before hitting end of track.
        // Suppressed whenever either deck is an audiobook or effective duration < 200 ms.
        if !is_paused && crossfade.is_none() && crossfade_ms >= 200 {
            if let (Some(dec), Some(next_track)) = (active.as_ref(), staged_next.as_ref()) {
                let allows_cf = dec.track.media_type != MediaType::Audiobook
                    && next_track.media_type != MediaType::Audiobook
                    && dec.duration_ms > 1_000;
                if allows_cf {
                    // Cap crossfade to half of each track's duration (or 12 s if next duration unknown).
                    let max_cf_ms = dec.duration_ms / 2;
                    let max_next_ms = if next_track.duration_ms > 1_000 {
                        next_track.duration_ms / 2
                    } else {
                        12_000
                    };
                    let eff_cf_ms = (crossfade_ms as u64).min(max_cf_ms).min(max_next_ms);
                    let remaining_ms = dec.duration_ms.saturating_sub(dec.position_ms);
                    // Convert media-time remaining into wall-clock remaining at the active speed.
                    let wall_remaining_ms =
                        ((remaining_ms as f64) / (speed.clamp(0.5, 3.0) as f64)).round() as u64;
                    if eff_cf_ms >= 200 && wall_remaining_ms <= eff_cf_ms {
                        let next_item = staged_next.take().unwrap();
                        if let Ok(incoming_dec) = open_decoder(&next_item, dst_sample_rate) {
                            let outgoing_dec = active.take().unwrap();
                            let total_fade_frames =
                                ((dst_sample_rate as u64 * eff_cf_ms) / 1000).max(1) as usize;
                            let incoming_dur = incoming_dec.duration_ms;
                            let incoming_uri = next_item.uri.clone();
                            update_smtc_track(&smtc, &next_item, 0);
                            crossfade = Some(CrossfadeMix {
                                outgoing: outgoing_dec,
                                frames_done: 0,
                                total_frames: total_fade_frames,
                            });
                            active = Some(incoming_dec);
                            completed_emitted = false;
                            shared.lock().unwrap().eof_reached = false;
                            // Notify PlayerController immediately so UI/queue advance while decks mix.
                            emit_to_controller(
                                &app,
                                AudioEvent::TrackTransitioned {
                                    uri: incoming_uri,
                                    position_ms: 0,
                                    duration_ms: incoming_dur,
                                },
                            );
                        }
                    }
                }
            }
        }

        if let Some(dec) = active.as_mut() {
            if !is_paused && !eof_reached && queued_len < target_queue_samples {
                if let Some(cf) = crossfade.as_mut() {
                    if ensure_deck_samples(dec, dst_sample_rate, speed, 2048).is_ok()
                        && ensure_deck_samples(&mut cf.outgoing, dst_sample_rate, speed, 2048).is_ok()
                    {
                        let avail_in = dec.ready_samples.len() / 2;
                        let avail_out = cf.outgoing.ready_samples.len() / 2;
                        let mix_frames = if avail_in > 0 && avail_out > 0 {
                            avail_in.min(avail_out).min(2048)
                        } else if avail_in > 0 && cf.outgoing.eof {
                            avail_in.min(2048)
                        } else {
                            0
                        };

                        if mix_frames > 0 {
                            let mut mixed = Vec::with_capacity(mix_frames * 2);
                            for _ in 0..mix_frames {
                                let t = (cf.frames_done as f32 / cf.total_frames.max(1) as f32)
                                    .min(1.0);
                                let (gain_out, gain_in) = equal_power_gains(t);
                                let in_l = dec.ready_samples.pop_front().unwrap_or(0.0);
                                let in_r = dec.ready_samples.pop_front().unwrap_or(0.0);
                                let out_l = cf.outgoing.ready_samples.pop_front().unwrap_or(0.0);
                                let out_r = cf.outgoing.ready_samples.pop_front().unwrap_or(0.0);
                                mixed.push(out_l * gain_out + in_l * gain_in);
                                mixed.push(out_r * gain_out + in_r * gain_in);
                                cf.frames_done = (cf.frames_done + 1).min(cf.total_frames);
                            }
                            if eq_dsp.is_enabled() {
                                eq_dsp.process_interleaved(&mut mixed);
                            } else {
                                soft_limit_interleaved(&mut mixed);
                            }
                            shared.lock().unwrap().samples.extend(mixed);
                        }

                        if cf.frames_done >= cf.total_frames
                            || (cf.outgoing.eof && cf.outgoing.ready_samples.is_empty())
                        {
                            crossfade = None;
                        }
                    } else {
                        crossfade = None;
                    }
                } else {
                    match ensure_deck_samples(dec, dst_sample_rate, speed, 1024) {
                        Ok(()) if !dec.ready_samples.is_empty() => {
                            let mut chunk: Vec<f32> = dec.ready_samples.drain(..).collect();
                            if eq_dsp.is_enabled() {
                                eq_dsp.process_interleaved(&mut chunk);
                            } else {
                                soft_limit_interleaved(&mut chunk);
                            }
                            shared.lock().unwrap().samples.extend(chunk);
                        }
                        Ok(()) if dec.eof => {
                            shared.lock().unwrap().eof_reached = true;
                        }
                        Ok(()) => {}
                        Err(e) => {
                            shared.lock().unwrap().eof_reached = true;
                            emit_to_controller(&app, AudioEvent::Error { message: e });
                        }
                    }
                }
            } else if !is_paused && eof_reached && queued_len == 0 && !completed_emitted {
                completed_emitted = true;
                emit_to_controller(&app, AudioEvent::TrackCompleted);
            }

            if !is_paused && last_tick.elapsed() >= Duration::from_millis(250) {
                last_tick = Instant::now();
                emit_to_controller(
                    &app,
                    AudioEvent::PositionTick {
                        position_ms: dec.position_ms,
                        duration_ms: dec.duration_ms,
                    },
                );
            }
        }

        thread::sleep(Duration::from_millis(8));
    }
}

/// Decodes and time-stretches packets until `dec.ready_samples` holds at least `target_frames`
/// stereo frames (`target_frames * 2` interleaved samples) or EOF is reached.
///
/// Flushes the remaining [`WsolaTimeStretch`] overlap tail when `decode_next_chunk` hits EOF.
fn ensure_deck_samples(
    dec: &mut ActiveDecoder,
    dst_sample_rate: u32,
    speed: f32,
    target_frames: usize,
) -> Result<(), String> {
    while dec.ready_samples.len() < target_frames * 2 && !dec.eof {
        match decode_next_chunk(dec, dst_sample_rate)? {
            Some(resampled_stereo) => {
                let stretched = dec.stretch.push_stereo(&resampled_stereo, speed);
                dec.ready_samples.extend(stretched);
            }
            None => {
                dec.eof = true;
                let tail = dec.stretch.flush();
                dec.ready_samples.extend(tail);
            }
        }
    }
    Ok(())
}

/// Performs a coarse container seek to `pos_ms` ms and resets decoder, resampler, WSOLA, and
/// buffered sample state so subsequent output reflects the new position cleanly.
fn seek_decoder(dec: &mut ActiveDecoder, pos_ms: u64) -> Result<(), String> {
    let secs = pos_ms / 1000;
    let frac = (pos_ms % 1000) as f64 / 1000.0;
    dec.format
        .seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time::new(secs, frac),
                track_id: Some(dec.track_id),
            },
        )
        .map_err(|e| format!("Seek failed: {e}"))?;
    dec.decoder.reset();
    dec.pending_interleaved.clear();
    dec.ready_samples.clear();
    dec.resample_pos = 0.0;
    dec.consecutive_decode_errors = 0;
    dec.stretch.reset();
    dec.eof = false;
    dec.position_ms = pos_ms;
    Ok(())
}

/// Demuxes and decodes the next audio packet into resampled, interleaved stereo `f32` samples
/// at `dst_sample_rate` Hz.
///
/// Returns `Ok(None)` on unexpected EOF. Tolerates up to `64` consecutive `ResetRequired` or
/// `DecodeError` conditions before returning an error.
fn decode_next_chunk(
    dec: &mut ActiveDecoder,
    dst_sample_rate: u32,
) -> Result<Option<Vec<f32>>, String> {
    const MAX_CONSECUTIVE_DECODE_ERRORS: u32 = 64;
    loop {
        let packet = match dec.format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                return Ok(None);
            }
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(SymphoniaError::ResetRequired) => {
                dec.consecutive_decode_errors = dec.consecutive_decode_errors.saturating_add(1);
                if dec.consecutive_decode_errors > MAX_CONSECUTIVE_DECODE_ERRORS {
                    return Err("Decoder reset loop exceeded limit".to_string());
                }
                dec.decoder.reset();
                continue;
            }
            Err(e) => return Err(format!("Demux error: {e}")),
        };

        if packet.track_id() != dec.track_id {
            continue;
        }

        let decoded = match dec.decoder.decode(&packet) {
            Ok(d) => {
                dec.consecutive_decode_errors = 0;
                d
            }
            Err(SymphoniaError::DecodeError(err)) => {
                dec.consecutive_decode_errors = dec.consecutive_decode_errors.saturating_add(1);
                if dec.consecutive_decode_errors > MAX_CONSECUTIVE_DECODE_ERRORS {
                    return Err(format!("Too many consecutive decode errors: {err}"));
                }
                continue;
            }
            Err(e) => return Err(format!("Decode error: {e}")),
        };

        let spec = *decoded.spec();
        dec.src_sample_rate = spec.rate;
        dec.src_channels = spec.channels.count().max(1);

        if let Some(tb) = dec
            .format
            .tracks()
            .iter()
            .find(|t| t.id == dec.track_id)
            .and_then(|t| t.codec_params.time_base)
        {
            let time = tb.calc_time(packet.ts());
            dec.position_ms = (time.seconds * 1000) + ((time.frac * 1000.0) as u64);
        }

        // CRITICAL UNIT DISTINCTION: `decoded.capacity()` is in **frames**, while
        // `SampleBuffer::capacity()` is in total interleaved **samples** (`frames * channels`).
        // Comparing frames against samples would under-allocate by `src_channels` and panic in
        // `copy_interleaved_ref`. `SampleBuffer::new` takes frame count.
        let needed_frames = decoded.capacity();
        let needed_samples = needed_frames.saturating_mul(dec.src_channels);
        let needs_realloc = dec.sample_buf.as_ref().is_none_or(|b| {
            b.capacity() < needed_samples
                || dec.sample_buf_rate != spec.rate
                || dec.sample_buf_channels != dec.src_channels
        });
        if needs_realloc {
            dec.sample_buf = Some(SampleBuffer::<f32>::new(needed_frames as u64, spec));
            dec.sample_buf_rate = spec.rate;
            dec.sample_buf_channels = dec.src_channels;
        }
        let sample_buf = dec.sample_buf.as_mut().unwrap();
        sample_buf.copy_interleaved_ref(decoded);
        let src = sample_buf.samples();
        if src.is_empty() {
            continue;
        }

        // Convert to stereo interleaved (FC/RL/RR at -3 dB = 0.707; extra channel pairs >= 6 at -6 dB = 0.5)
        let frames = src.len() / dec.src_channels;
        let mut stereo = Vec::with_capacity(frames * 2);
        for f in 0..frames {
            let base = f * dec.src_channels;
            let (l, r) = match dec.src_channels {
                1 => (src[base], src[base]),
                2 => (src[base], src[base + 1]),
                3 => {
                    let c = src[base + 2] * 0.707;
                    (src[base] + c, src[base + 1] + c)
                }
                4 => (
                    src[base] + src[base + 2] * 0.707,
                    src[base + 1] + src[base + 3] * 0.707,
                ),
                5 => {
                    let c = src[base + 2] * 0.707;
                    (
                        src[base] + c + src[base + 3] * 0.707,
                        src[base + 1] + c + src[base + 4] * 0.707,
                    )
                }
                ch => {
                    // Assume FL, FR, FC, LFE (omitted), RL, RR, ...
                    let c = src[base + 2] * 0.707;
                    let mut out_l = src[base] + c;
                    let mut out_r = src[base + 1] + c;
                    if ch >= 6 {
                        out_l += src[base + 4] * 0.707;
                        out_r += src[base + 5] * 0.707;
                    }
                    let mut extra = 6;
                    while extra + 1 < ch {
                        out_l += src[base + extra] * 0.5;
                        out_r += src[base + extra + 1] * 0.5;
                        extra += 2;
                    }
                    (out_l, out_r)
                }
            };
            stereo.push(l);
            stereo.push(r);
        }

        // Resample to dst_sample_rate only (pitch-preserving tempo runs in WsolaTimeStretch)
        let step = dec.src_sample_rate as f64 / dst_sample_rate as f64;
        if (step - 1.0).abs() < 1e-4 {
            return Ok(Some(stereo));
        }

        // Carry unconsumed boundary frame across packets so linear interpolation stays continuous.
        let mut combined = std::mem::take(&mut dec.pending_interleaved);
        combined.extend_from_slice(&stereo);
        let total_frames = combined.len() / 2;
        if total_frames < 2 {
            dec.pending_interleaved = combined;
            continue;
        }

        let mut out = Vec::with_capacity(((total_frames as f64 / step) as usize + 2) * 2);
        let mut pos = dec.resample_pos;
        while (pos as usize) + 1 < total_frames {
            let i0 = pos as usize;
            let frac = (pos - i0 as f64) as f32;
            let l0 = combined[i0 * 2];
            let r0 = combined[i0 * 2 + 1];
            let l1 = combined[(i0 + 1) * 2];
            let r1 = combined[(i0 + 1) * 2 + 1];
            out.push(l0 + (l1 - l0) * frac);
            out.push(r0 + (r1 - r0) * frac);
            pos += step;
        }

        let consumed = pos.floor() as usize;
        let remain_start = consumed.min(total_frames) * 2;
        dec.pending_interleaved = combined[remain_start..].to_vec();
        dec.resample_pos = pos - consumed as f64;
        return Ok(Some(out));
    }
}

/// Returns always-granted permissions on desktop (`persisted_folders` is unused outside Android SAF).
pub fn check_permissions() -> PermissionStatus {
    PermissionStatus {
        audio_granted: true,
        notifications_granted: true,
        persisted_folders: Vec::new(),
    }
}

/// Opens the native OS folder chooser via `rfd`, returning `None` if canceled.
pub fn pick_folder() -> Option<super::PersistedFolder> {
    rfd::FileDialog::new()
        .set_title("Select Music or Audiobook Folder")
        .pick_folder()
        .map(|path| super::PersistedFolder {
            uri: path.to_string_lossy().to_string(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string()),
        })
}

/// Recursively scans `folder_path` (max depth `8`) for supported audio files and reads tags
/// via `lofty`.
///
/// Supported extensions: `mp3`, `flac`, `ogg`, `wav`, `m4a`, `m4b`, `mp4`. Files ending in
/// `.m4b` or `.m4b.mp4` are classified as [`MediaType::Audiobook`]; all others as
/// [`MediaType::Music`]. Results are sorted case-insensitively by `title`.
pub fn list_folder_audio(folder_path: &str) -> Result<Vec<AudioTrackItem>, String> {
    let root = Path::new(folder_path);
    if !root.exists() {
        return Err(format!("Folder does not exist: {folder_path}"));
    }

    let exts = ["mp3", "flac", "ogg", "wav", "m4a", "m4b", "mp4"];
    let mut items = Vec::new();

    for entry in WalkDir::new(root)
        .max_depth(8)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !exts.contains(&ext.as_str()) {
            continue;
        }

        let file_name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        let fallback_title = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| file_name.clone());
        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let media_type = if ext == "m4b" || file_name.to_ascii_lowercase().ends_with(".m4b.mp4") {
            MediaType::Audiobook
        } else {
            MediaType::Music
        };

        let (title, artist, album, duration_ms) = match Probe::open(path).and_then(|p| p.read()) {
            Ok(tagged) => {
                let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
                let title = tag
                    .and_then(|t| t.title().map(|s| s.to_string()))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| fallback_title.clone());
                let artist = tag
                    .and_then(|t| t.artist().map(|s| s.to_string()))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Unknown Artist".to_string());
                let album = tag
                    .and_then(|t| t.album().map(|s| s.to_string()))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Unknown Album".to_string());
                let dur = tagged.properties().duration().as_millis() as u64;
                (title, artist, album, dur)
            }
            Err(_) => (
                fallback_title,
                "Unknown Artist".to_string(),
                "Unknown Album".to_string(),
                0,
            ),
        };

        items.push(AudioTrackItem {
            uri: path.to_string_lossy().to_string(),
            file_name,
            title,
            artist,
            album,
            duration_ms,
            media_type,
            size_bytes,
        });
    }

    items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    Ok(items)
}
