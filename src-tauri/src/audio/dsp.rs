//! Platform-independent audio DSP primitives used by the desktop audio worker (`desktop.rs`).
//!
//! Includes:
//! - Built-in 10-band EQ preset definitions ([`builtin_eq_presets`]).
//! - Constant-power crossfade gain curve ([`equal_power_gains`]).
//! - Transparent soft limiter with non-finite sanitization ([`soft_limit`], [`soft_limit_interleaved`]).
//! - 10-band RBJ biquad equalizer filter bank ([`EqualizerDsp`]).
//! - Pitch-preserving stereo WSOLA time-stretcher ([`WsolaTimeStretch`]).
//!
//! Note on platform divergence: Android delegates runtime EQ, speed, and crossfading to the
//! native Kotlin/Media3 plugin (`tauri_plugin_marcy_audio`); only the preset/config DTOs are shared.
//!
//! Units invariant:
//! - EQ gains (`preamp_db`, `bands_db`) are in dB (`-12.0..=12.0`), converted to linear amplitude
//!   internally (`10^(dB / 20)` for preamp, `10^(dB / 40)` for RBJ biquad `A`).
//! - Sample rates are in Hz and floored to `8_000` Hz.
//! - [`WsolaTimeStretch`] stores internal ring/overlap buffers in **frames**, while its public
//!   `push_stereo` / `flush` slices are **interleaved stereo samples** (`2 * frames`).

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use super::{EqConfig, EqPreset, EQ_BAND_FREQUENCIES_HZ};

/// Returns the 7 built-in 10-band EQ presets (`Flat`, `Bass Boost`, `Vocal`, `Acoustic`,
/// `Electronic`, `Treble Boost`, `Audiobook Voice`).
///
/// Non-flat presets apply negative `preamp_db` headroom (`-2.0` to `-3.0` dB) so positive band
/// boosts are less likely to engage [`soft_limit`].
pub fn builtin_eq_presets() -> Vec<EqPreset> {
    vec![
        EqPreset {
            name: "Flat".to_string(),
            preamp_db: 0.0,
            bands_db: [0.0; 10],
            is_builtin: true,
        },
        EqPreset {
            name: "Bass Boost".to_string(),
            preamp_db: -3.0,
            bands_db: [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0],
            is_builtin: true,
        },
        EqPreset {
            name: "Vocal".to_string(),
            preamp_db: -2.0,
            bands_db: [-2.0, -1.0, 0.0, 2.0, 4.0, 4.0, 3.0, 2.0, 1.0, 0.0],
            is_builtin: true,
        },
        EqPreset {
            name: "Acoustic".to_string(),
            preamp_db: -2.0,
            bands_db: [3.0, 2.0, 1.0, 1.0, 2.0, 1.0, 2.0, 3.0, 3.0, 2.0],
            is_builtin: true,
        },
        EqPreset {
            name: "Electronic".to_string(),
            preamp_db: -3.0,
            bands_db: [5.0, 4.0, 2.0, 0.0, -1.0, 1.0, 1.0, 3.0, 4.0, 5.0],
            is_builtin: true,
        },
        EqPreset {
            name: "Treble Boost".to_string(),
            preamp_db: -3.0,
            bands_db: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0],
            is_builtin: true,
        },
        EqPreset {
            name: "Audiobook Voice".to_string(),
            preamp_db: -2.0,
            bands_db: [-6.0, -4.0, -1.0, 1.0, 3.0, 4.0, 4.0, 3.0, 1.0, -2.0],
            is_builtin: true,
        },
    ]
}

/// Equal-power crossfade gains `(fade_out, fade_in)` for `progress` in `0.0..=1.0`.
///
/// Clamps `progress` to `0.0..=1.0`, maps it linearly to `0..=π/2`, and returns
/// `(cos(t), sin(t))` so acoustic power remains constant (`fade_out^2 + fade_in^2 == 1.0`).
#[inline]
pub fn equal_power_gains(progress: f32) -> (f32, f32) {
    let t = progress.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (t.cos(), t.sin())
}

/// Applies a soft-knee hyperbolic-tangent limiter and sanitizes non-finite samples to `0.0`.
///
/// - `NaN` / `±Inf` → `0.0` (prevents poisoning downstream buffers or audio hardware).
/// - `|x| <= 0.90` → passed through untouched (unity linear region).
/// - `|x| > 0.90` → smoothly compressed via `0.90 + 0.10 * tanh((|x| - 0.90) / 0.10)` and
///   hard-capped at `0.999` (preserving sign), guaranteeing output stays strictly in `(-1.0, 1.0)`.
#[inline]
pub fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    const THRESH: f32 = 0.90;
    let ax = x.abs();
    if ax <= THRESH {
        x
    } else {
        let excess = (ax - THRESH) / (1.0 - THRESH);
        let limited = THRESH + (1.0 - THRESH) * excess.tanh();
        x.signum() * limited.min(0.999)
    }
}

/// Applies [`soft_limit`] in place to every sample in an interleaved buffer of any channel count.
pub fn soft_limit_interleaved(samples: &mut [f32]) {
    for s in samples.iter_mut() {
        *s = soft_limit(*s);
    }
}

/// Normalized RBJ Audio EQ Cookbook biquad coefficients (`a0` already divided out).
///
/// Stored in `f64` to preserve numerical precision for low-frequency bands (e.g. `31` Hz at
/// `48_000` Hz), where `f32` quantization can cause pole drift or instability.
#[derive(Debug, Clone, Copy)]
struct BiquadCoeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self::unity()
    }
}

impl BiquadCoeffs {
    /// Identity passthrough filter (`y[n] = x[n]`).
    fn unity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    /// Derives RBJ low-shelf coefficients for `freq_hz` (Hz) and `gain_db` (dB).
    ///
    /// Uses `alpha = sin(w0) * 1/sqrt(2)` (Butterworth shelf slope `S = 1`) and clamps `freq_hz`
    /// to `[10.0, sample_rate * 0.45]` to stay safely below Nyquist. Returns unity when
    /// `|gain_db| < 0.01` or `sample_rate <= 0.0`.
    fn low_shelf(sample_rate: f64, freq_hz: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 0.01 || sample_rate <= 0.0 {
            return Self::unity();
        }
        let freq = freq_hz.clamp(10.0, sample_rate * 0.45);
        // RBJ shelf/peaking amplitude factor: A = sqrt(10^(dB/20)) = 10^(dB/40).
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 * FRAC_1_SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// Derives RBJ high-shelf coefficients for `freq_hz` (Hz) and `gain_db` (dB).
    ///
    /// Mirrors [`Self::low_shelf`] (slope `S = 1`, frequency clamped to `10..=0.45*sr`, unity
    /// bypass when `|gain_db| < 0.01` or `sample_rate <= 0.0`) with high-shelf signs.
    fn high_shelf(sample_rate: f64, freq_hz: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 0.01 || sample_rate <= 0.0 {
            return Self::unity();
        }
        let freq = freq_hz.clamp(10.0, sample_rate * 0.45);
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 * FRAC_1_SQRT_2;
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// Derives RBJ peaking-EQ coefficients for center `freq_hz` (Hz), quality factor `q`, and
    /// `gain_db` (dB).
    ///
    /// Called with `q = 1.414` (`≈ sqrt(2)`, ~1-octave bandwidth) to match the octave-spaced
    /// center frequencies in [`EQ_BAND_FREQUENCIES_HZ`]. Returns unity when `|gain_db| < 0.01`
    /// or `sample_rate <= 0.0`.
    fn peaking(sample_rate: f64, freq_hz: f64, q: f64, gain_db: f64) -> Self {
        if gain_db.abs() < 0.01 || sample_rate <= 0.0 {
            return Self::unity();
        }
        let freq = freq_hz.clamp(10.0, sample_rate * 0.45);
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }
}

/// Per-channel Transposed Direct Form II delay registers (`z1`, `z2` in `f64`).
#[derive(Debug, Clone, Default)]
struct BiquadState {
    z1: f64,
    z2: f64,
}

impl BiquadState {
    /// Steps one sample `x` through the biquad using normalized coefficients `c`.
    ///
    /// On any non-finite intermediate (`NaN`/`Inf`), both delay lines are zeroed and `0.0` is
    /// returned so a bad sample cannot permanently poison the filter. Near-zero states
    /// (`|z| < 1e-18`) are flushed to `0.0` to prevent denormal CPU stalls during silence.
    #[inline]
    fn process(&mut self, x: f64, c: &BiquadCoeffs) -> f64 {
        let y = c.b0 * x + self.z1;
        let z1 = c.b1 * x - c.a1 * y + self.z2;
        let z2 = c.b2 * x - c.a2 * y;
        if y.is_finite() && z1.is_finite() && z2.is_finite() {
            self.z1 = if z1.abs() < 1e-18 { 0.0 } else { z1 };
            self.z2 = if z2.abs() < 1e-18 { 0.0 } else { z2 };
            y
        } else {
            self.z1 = 0.0;
            self.z2 = 0.0;
            0.0
        }
    }

    /// Clears the delay registers (`z1`, `z2`) to zero.
    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// 10-band graphic EQ filter bank (`31Hz`–`16kHz`) using Audio EQ Cookbook RBJ biquads,
/// preamp headroom scaling, and a transparent soft limiter.
pub struct EqualizerDsp {
    sample_rate: u32,
    channels: usize,
    config: EqConfig,
    preamp_linear: f64,
    coeffs: [BiquadCoeffs; 10],
    states: Vec<[BiquadState; 10]>,
}

impl EqualizerDsp {
    /// Constructs a bypassed 10-band EQ for `sample_rate` (Hz, floored to `8_000`) and
    /// `channels` (floored to `1`).
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let mut dsp = Self {
            sample_rate: sample_rate.max(8_000),
            channels: channels.max(1),
            config: EqConfig::default(),
            preamp_linear: 1.0,
            coeffs: [BiquadCoeffs::unity(); 10],
            states: vec![std::array::from_fn(|_| BiquadState::default()); channels.max(1)],
        };
        dsp.recompute_coeffs();
        dsp
    }

    /// Updates the sample rate (Hz, floored to `8_000`) and recomputes biquad coefficients only
    /// when the rate actually changes.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate != sr {
            self.sample_rate = sr;
            self.recompute_coeffs();
        }
    }

    /// Replaces the EQ configuration, sanitizing `NaN`/`Inf` gains to `0.0` dB and clamping
    /// `preamp_db` and every band to `-12.0..=12.0` dB before recomputing coefficients.
    pub fn set_config(&mut self, mut config: EqConfig) {
        config.preamp_db = if config.preamp_db.is_finite() {
            config.preamp_db.clamp(-12.0, 12.0)
        } else {
            0.0
        };
        for g in &mut config.bands_db {
            *g = if g.is_finite() {
                g.clamp(-12.0, 12.0)
            } else {
                0.0
            };
        }
        self.config = config;
        // Preserve filter delay lines across coefficient changes so live slider sweeps never click.
        self.recompute_coeffs();
    }

    /// Zeroes all per-channel biquad delay lines (call on track load or seek to avoid tail bleed).
    pub fn reset_state(&mut self) {
        for ch_states in &mut self.states {
            for s in ch_states {
                s.reset();
            }
        }
    }

    /// Recomputes `preamp_linear` (`10^(preamp_db / 20)`) and all 10 RBJ filter stages:
    /// band `0` low-shelf (`31` Hz), bands `1..=8` peaking (`Q = 1.414`), band `9` high-shelf (`16` kHz).
    fn recompute_coeffs(&mut self) {
        let sr = self.sample_rate as f64;
        self.preamp_linear = 10.0_f64.powf(self.config.preamp_db as f64 / 20.0);
        for (idx, &freq) in EQ_BAND_FREQUENCIES_HZ.iter().enumerate() {
            let gain = self.config.bands_db[idx] as f64;
            self.coeffs[idx] = match idx {
                0 => BiquadCoeffs::low_shelf(sr, freq as f64, gain),
                9 => BiquadCoeffs::high_shelf(sr, freq as f64, gain),
                _ => BiquadCoeffs::peaking(sr, freq as f64, 1.414, gain),
            };
        }
    }

    /// Returns `true` when EQ processing is enabled; otherwise [`Self::process_interleaved`] is a no-op.
    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    /// Processes an interleaved PCM buffer in place with stride `self.channels`.
    ///
    /// Signal chain per sample: `f64` cast → preamp linear gain → 10 cascaded RBJ biquads →
    /// [`soft_limit`] back to `f32`. Callers bypassing EQ when `!is_enabled()` should still run
    /// [`soft_limit_interleaved`] to guard against decoded peaks or non-finite samples.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if !self.config.enabled {
            return;
        }
        let ch_count = self.channels;
        if self.states.len() != ch_count {
            self.states = vec![std::array::from_fn(|_| BiquadState::default()); ch_count];
        }
        for frame in samples.chunks_mut(ch_count) {
            for (ch, s) in frame.iter_mut().enumerate() {
                let mut x = (*s as f64) * self.preamp_linear;
                for band in 0..10 {
                    x = self.states[ch][band].process(x, &self.coeffs[band]);
                }
                *s = soft_limit(x as f32);
            }
        }
    }
}

/// Pitch-preserving stereo WSOLA time-stretcher (`0.5x`–`3.0x`).
///
/// Uses a ~44 ms Hann window with 50% overlap (~22 ms hop, constant overlap-add since
/// `hann[i] + hann[i + half_frames] == 1.0`) and normalized cross-correlation search over a
/// ±`half_frames / 2` (~±11 ms) radius to align splice phases without pitch shifting.
/// At `|speed - 1.0| < 0.01`, flushes any pending stretched tail and passes input straight
/// through with zero added latency.
pub struct WsolaTimeStretch {
    /// Analysis/synthesis window length in **frames** (always even, >= 256).
    win_frames: usize,
    /// Output hop and overlap length in **frames** (`win_frames / 2`, 50% overlap).
    half_frames: usize,
    /// Half-width of the phase-alignment search window in **frames** (`max(half_frames / 2, 16)`).
    search_radius: usize,
    /// Periodic Hann window of length `win_frames` (`0.5 * (1 - cos(2πi / N))`).
    hann: Vec<f32>,
    /// Deinterleaved left/right input history buffers, indexed in **frames**.
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    /// Falling half-window carried from the previous synthesis step, indexed in **frames**.
    overlap_l: Vec<f32>,
    overlap_r: Vec<f32>,
    has_started: bool,
    /// Fractional input cursor (in **frames**) advanced by `half_frames * speed` per output hop.
    nominal_pos: f64,
    /// Natural continuation index (`prev_best + half_frames`) used as the cross-correlation template.
    prev_cont_pos: usize,
}

impl WsolaTimeStretch {
    /// Allocates WSOLA buffers sized for `sample_rate` (Hz): ~44 ms window, ~22 ms hop,
    /// ~11 ms search radius.
    pub fn new(sample_rate: u32) -> Self {
        let raw_win = ((sample_rate as usize * 44) / 1000).max(256);
        // Round up to an even frame count so `half_frames` splits the Hann window symmetrically.
        let win_frames = raw_win + (raw_win % 2);
        let half_frames = win_frames / 2;
        let search_radius = (half_frames / 2).max(16);

        let hann = (0..win_frames)
            .map(|i| {
                let phase = 2.0 * PI * (i as f64) / (win_frames as f64);
                (0.5 * (1.0 - phase.cos())) as f32
            })
            .collect();

        Self {
            win_frames,
            half_frames,
            search_radius,
            hann,
            in_l: Vec::new(),
            in_r: Vec::new(),
            overlap_l: vec![0.0; half_frames],
            overlap_r: vec![0.0; half_frames],
            has_started: false,
            nominal_pos: 0.0,
            prev_cont_pos: 0,
        }
    }

    /// Discards all buffered input, overlap tails, and cursor state (call on seek or rate change).
    pub fn reset(&mut self) {
        self.in_l.clear();
        self.in_r.clear();
        self.overlap_l.fill(0.0);
        self.overlap_r.fill(0.0);
        self.has_started = false;
        self.nominal_pos = 0.0;
        self.prev_cont_pos = 0;
    }

    /// Feeds interleaved stereo PCM samples (`2 * frames`) and emits time-stretched interleaved
    /// stereo samples for `speed` (clamped to `0.5..=3.0`).
    ///
    /// Trailing odd samples in `stereo` are ignored via `chunks_exact(2)`. Output length is
    /// quantized to `half_frames` hops except during near-`1.0x` passthrough.
    pub fn push_stereo(&mut self, stereo: &[f32], speed: f32) -> Vec<f32> {
        let clamped_speed = speed.clamp(0.5, 3.0);
        if (clamped_speed - 1.0).abs() < 0.01 {
            // Drain any previously buffered stretched audio before switching to zero-latency bypass.
            if self.has_started || !self.in_l.is_empty() {
                let mut out = if self.has_started {
                    self.drain_remaining()
                } else {
                    let mut raw = Vec::with_capacity(self.in_l.len() * 2);
                    for (l, r) in self.in_l.iter().zip(self.in_r.iter()) {
                        raw.push(*l);
                        raw.push(*r);
                    }
                    raw
                };
                self.reset();
                out.extend_from_slice(stereo);
                return out;
            }
            return stereo.to_vec();
        }

        for frame in stereo.chunks_exact(2) {
            self.in_l.push(frame[0]);
            self.in_r.push(frame[1]);
        }

        let mut out = Vec::new();
        loop {
            let nom = self.nominal_pos.round().max(0.0) as usize;
            let max_cand_start = nom + self.search_radius;
            if max_cand_start + self.win_frames > self.in_l.len() {
                break;
            }

            let best = if !self.has_started {
                self.has_started = true;
                0
            } else {
                let min_cand = nom.saturating_sub(self.search_radius);
                let max_cand = max_cand_start.min(self.in_l.len().saturating_sub(self.win_frames));
                self.find_best_offset(min_cand, max_cand, nom)
            };

            // Overlap-add rising half of candidate window with falling half saved from previous hop.
            out.reserve(self.half_frames * 2);
            for i in 0..self.half_frames {
                let win_in = self.hann[i];
                let l = self.overlap_l[i] + self.in_l[best + i] * win_in;
                let r = self.overlap_r[i] + self.in_r[best + i] * win_in;
                out.push(l);
                out.push(r);
            }

            for i in 0..self.half_frames {
                let win_out = self.hann[self.half_frames + i];
                self.overlap_l[i] = self.in_l[best + self.half_frames + i] * win_out;
                self.overlap_r[i] = self.in_r[best + self.half_frames + i] * win_out;
            }

            self.prev_cont_pos = best + self.half_frames;
            // Advance input cursor faster (>1.0x) to shorten or slower (<1.0x) to lengthen duration.
            self.nominal_pos += (self.half_frames as f64) * (clamped_speed as f64);

            self.compact_buffers();
        }

        out
    }

    /// Emits remaining overlap-add tail (or raw un-started input) at EOF and resets state.
    pub fn flush(&mut self) -> Vec<f32> {
        let out = if self.has_started {
            self.drain_remaining()
        } else {
            let mut raw = Vec::with_capacity(self.in_l.len() * 2);
            for (l, r) in self.in_l.iter().zip(self.in_r.iter()) {
                raw.push(*l);
                raw.push(*r);
            }
            raw
        };
        self.reset();
        out
    }

    /// Outputs the stored `half_frames` falling overlap tail and clears synthesis cursor state.
    fn drain_remaining(&mut self) -> Vec<f32> {
        let mut out = Vec::new();
        if self.has_started {
            out.reserve(self.half_frames * 2);
            for i in 0..self.half_frames {
                out.push(self.overlap_l[i]);
                out.push(self.overlap_r[i]);
            }
        }
        self.overlap_l.fill(0.0);
        self.overlap_r.fill(0.0);
        self.has_started = false;
        self.nominal_pos = 0.0;
        self.prev_cont_pos = 0;
        out
    }

    /// Finds the candidate start frame in `[min_cand, max_cand]` whose mono-summed waveform
    /// best matches `prev_cont_pos` by normalized cross-correlation (decimated by step 2 in both
    /// candidate offset and sample index to keep CPU overhead low).
    fn find_best_offset(&self, min_cand: usize, max_cand: usize, nom: usize) -> usize {
        if self.prev_cont_pos + self.half_frames > self.in_l.len() || min_cand >= max_cand {
            return nom.clamp(min_cand, max_cand);
        }

        let mut best_cand = nom.clamp(min_cand, max_cand);
        let mut best_score = f64::NEG_INFINITY;

        // Compute normalized cross-correlation over decimated steps for low CPU cost.
        let step = 2usize;
        for cand in (min_cand..=max_cand).step_by(2) {
            let mut dot = 0.0_f64;
            // Small floor avoids divide-by-zero / NaN correlation on digital silence.
            let mut norm_a = 1e-12_f64;
            let mut norm_b = 1e-12_f64;
            let mut i = 0;
            while i < self.half_frames {
                let a = (self.in_l[self.prev_cont_pos + i] + self.in_r[self.prev_cont_pos + i]) as f64;
                let b = (self.in_l[cand + i] + self.in_r[cand + i]) as f64;
                dot += a * b;
                norm_a += a * a;
                norm_b += b * b;
                i += step;
            }
            let corr = dot / (norm_a * norm_b).sqrt();
            if corr > best_score {
                best_score = corr;
                best_cand = cand;
            }
        }

        best_cand
    }

    /// Drains consumed input history once more than `4096` frames can be safely discarded while
    /// preserving both the `search_radius` lookback window and `prev_cont_pos` template.
    fn compact_buffers(&mut self) {
        let keep_from = (self.nominal_pos.floor() as usize)
            .saturating_sub(self.search_radius)
            .min(self.prev_cont_pos);
        if keep_from > 4096 {
            self.in_l.drain(..keep_from);
            self.in_r.drain(..keep_from);
            self.nominal_pos -= keep_from as f64;
            self.prev_cont_pos -= keep_from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: &[f32]) -> f32 {
        let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
        (sum / samples.len().max(1) as f64).sqrt() as f32
    }

    #[test]
    fn flat_eq_is_transparent_and_nan_free() {
        let mut eq = EqualizerDsp::new(48_000, 2);
        eq.set_config(EqConfig {
            enabled: true,
            preamp_db: 0.0,
            bands_db: [0.0; 10],
        });

        let original: Vec<f32> = (0..4096)
            .map(|i| ((2.0 * PI * 440.0 * (i / 2) as f64 / 48_000.0).sin() * 0.5) as f32)
            .collect();
        let mut processed = original.clone();
        eq.process_interleaved(&mut processed);

        let max_err = original
            .iter()
            .zip(processed.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_err < 1e-5, "Flat EQ altered signal by {max_err}");
    }

    #[test]
    fn eq_boosts_target_band_and_limits_without_clipping_or_nan() {
        let sr = 48_000u32;
        let mut eq = EqualizerDsp::new(sr, 2);
        let mut bands = [0.0_f32; 10];
        bands[5] = 12.0; // +12 dB at 1kHz
        bands[0] = 12.0; // +12 dB at 31Hz
        eq.set_config(EqConfig {
            enabled: true,
            preamp_db: 0.0,
            bands_db: bands,
        });

        // 1kHz sine at high amplitude to exercise boost + soft limiter
        let mut loud_1k: Vec<f32> = (0..8192)
            .map(|i| ((2.0 * PI * 1000.0 * (i / 2) as f64 / sr as f64).sin() * 0.6) as f32)
            .collect();
        eq.process_interleaved(&mut loud_1k);

        assert!(loud_1k.iter().all(|s| s.is_finite() && s.abs() < 1.0));

        // Moderate 1kHz vs 250Hz gain comparison at 48kHz
        let mut eq_compare = EqualizerDsp::new(sr, 2);
        let mut bands_1k = [0.0_f32; 10];
        bands_1k[5] = 9.0; // +9dB at 1kHz
        eq_compare.set_config(EqConfig {
            enabled: true,
            preamp_db: 0.0,
            bands_db: bands_1k,
        });

        let mut tone_1k: Vec<f32> = (0..8192)
            .map(|i| ((2.0 * PI * 1000.0 * (i / 2) as f64 / sr as f64).sin() * 0.2) as f32)
            .collect();
        let in_rms = rms(&tone_1k);
        eq_compare.process_interleaved(&mut tone_1k);
        let out_1k_rms = rms(&tone_1k[4096..]);

        eq_compare.reset_state();
        let mut tone_62: Vec<f32> = (0..8192)
            .map(|i| ((2.0 * PI * 62.0 * (i / 2) as f64 / sr as f64).sin() * 0.2) as f32)
            .collect();
        eq_compare.process_interleaved(&mut tone_62);
        let out_62_rms = rms(&tone_62[4096..]);

        assert!(out_1k_rms > in_rms * 2.0, "Expected 1kHz boost, got {out_1k_rms} vs {in_rms}");
        assert!(out_1k_rms > out_62_rms * 2.0);
    }

    #[test]
    fn equal_power_crossfade_preserves_unity_power() {
        for step in 0..=20 {
            let t = step as f32 / 20.0;
            let (fade_out, fade_in) = equal_power_gains(t);
            let power = fade_out * fade_out + fade_in * fade_in;
            assert!((power - 1.0).abs() < 1e-5, "Power mismatch at {t}: {power}");
        }
    }

    #[test]
    fn wsola_2x_halves_duration_and_preserves_pitch() {
        let sr = 44_100u32;
        let frames = sr as usize; // 1.0 second
        let mut input = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = ((2.0 * PI * 440.0 * i as f64 / sr as f64).sin() * 0.6) as f32;
            input.push(s);
            input.push(s);
        }

        let mut stretch = WsolaTimeStretch::new(sr);
        let mut stretched = stretch.push_stereo(&input, 2.0);
        stretched.extend(stretch.flush());

        let out_frames = stretched.len() / 2;
        assert!(
            out_frames > (frames / 2).saturating_sub(2500) && out_frames < (frames / 2) + 2500,
            "Expected ~0.5s output at 2.0x, got {out_frames} frames (input {frames})"
        );

        // Estimate fundamental frequency from rising zero-crossings in steady middle section
        let mid_start = out_frames / 4;
        let mid_end = (out_frames * 3) / 4;
        let mut crossings = 0usize;
        for f in (mid_start + 1)..mid_end {
            let prev = stretched[(f - 1) * 2];
            let curr = stretched[f * 2];
            if prev < 0.0 && curr >= 0.0 {
                crossings += 1;
            }
        }
        let duration_sec = (mid_end - mid_start) as f64 / sr as f64;
        let est_hz = crossings as f64 / duration_sec;
        assert!(
            (est_hz - 440.0).abs() < 35.0,
            "Pitch shifted unexpectedly! Expected ~440Hz, measured {est_hz:.1}Hz"
        );
    }

    #[test]
    fn nan_and_inf_eq_config_sanitized_to_zero_without_silencing() {
        let sr = 48_000u32;
        let mut eq = EqualizerDsp::new(sr, 2);
        eq.set_config(EqConfig {
            enabled: true,
            preamp_db: f32::NAN,
            bands_db: [
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NAN,
                0.0,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NAN,
                0.0,
                f32::NAN,
            ],
        });

        let mut stereo: Vec<f32> = (0..1024)
            .flat_map(|i| {
                let s = ((2.0 * PI * 440.0 * i as f64 / sr as f64).sin() * 0.4) as f32;
                [s, s]
            })
            .collect();
        let in_energy: f32 = stereo.iter().map(|s| s * s).sum();
        eq.process_interleaved(&mut stereo);
        assert!(stereo.iter().all(|s| s.is_finite()));
        let out_energy: f32 = stereo.iter().map(|s| s * s).sum();
        assert!(
            (out_energy - in_energy).abs() < 0.05 * in_energy,
            "Expected sanitized flat EQ passthrough, got out_energy={out_energy} vs in_energy={in_energy}"
        );
    }

    #[test]
    fn soft_limit_interleaved_clamps_peaks_and_sanitizes_non_finite() {
        let mut buf = vec![0.0_f32, 0.5, -0.5, 1.5, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        soft_limit_interleaved(&mut buf);
        assert_eq!(buf[0], 0.0);
        assert!((buf[1] - 0.5).abs() < 1e-6);
        assert!((buf[2] + 0.5).abs() < 1e-6);
        assert!(buf[3].is_finite() && buf[3] > 0.90 && buf[3] < 1.0);
        assert!(buf[4].is_finite() && buf[4] < -0.90 && buf[4] > -1.0);
        assert_eq!(buf[5], 0.0);
        assert_eq!(buf[6], 0.0);
        assert_eq!(buf[7], 0.0);
    }
}
