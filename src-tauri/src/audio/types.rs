//! Shared audio domain types, playback snapshots, backend events, and permission DTOs.
//!
//! These types form the wire contract across:
//! - Tauri IPC commands and events (`marcy://playback-state`, `marcy://queue-updated`,
//!   `marcy://audio-event`) consumed by the TypeScript frontend.
//! - [`crate::audio::PlayerController`] and [`crate::audio::AudioBackend`] implementations
//!   (`desktop` and `android`).
//! - [`crate::audio::dsp`] EQ preset/config processing.
//! - Queue and audio settings persistence in [`crate::db`].
//!
//! Invariant: all `#[serde(rename_all = ...)]` and `#[serde(tag = "kind", ...)]` attributes
//! must stay synchronized with frontend event/type definitions.

use serde::{Deserialize, Serialize};

/// Center frequencies (in Hz) for the 10-band graphic EQ.
///
/// Band index `0` (`31` Hz) is a low-shelf filter, indices `1..=8` (`62`–`8000` Hz) are
/// peaking filters, and index `9` (`16000` Hz) is a high-shelf filter. Indices map 1:1 to
/// [`EqConfig::bands_db`] and [`EqPreset::bands_db`].
pub const EQ_BAND_FREQUENCIES_HZ: [u32; 10] = [
    31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000,
];

/// Media classification that drives playback policy (crossfade suppression and speed isolation).
///
/// Serialized as `"music"` or `"audiobook"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    /// Standard music track; participates in crossfading and shares global `music_speed`.
    Music,
    /// Spoken-word audiobook; forces effective crossfade to `0` ms and isolates per-book
    /// playback speed and resume position in the database.
    Audiobook,
}

impl Default for MediaType {
    fn default() -> Self {
        Self::Music
    }
}

/// Serializable descriptor for a playable audio track across desktop and Android.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackItem {
    /// Absolute filesystem path on desktop, or a SAF / MediaStore `content://` URI on Android.
    pub uri: String,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Total track duration in milliseconds (`0` when metadata duration is unavailable).
    pub duration_ms: u64,
    pub media_type: MediaType,
    /// File size on disk/storage in bytes.
    pub size_bytes: u64,
}

/// Named 10-band equalizer preset (built-in or user-saved).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqPreset {
    pub name: String,
    /// Pre-filter headroom gain in dB (clamped to `-12.0..=12.0` when applied).
    pub preamp_db: f32,
    /// Per-band gains in dB aligned with [`EQ_BAND_FREQUENCIES_HZ`].
    pub bands_db: [f32; 10],
    /// `true` for presets returned by [`crate::audio::dsp::builtin_eq_presets`].
    pub is_builtin: bool,
}

/// Active equalizer configuration applied by audio backends.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqConfig {
    /// When `false`, audio bypasses the EQ filter bank entirely.
    pub enabled: bool,
    /// Pre-filter gain in dB (sanitized to `0.0` if non-finite and clamped to `-12.0..=12.0`).
    pub preamp_db: f32,
    /// Per-band gains in dB aligned with [`EQ_BAND_FREQUENCIES_HZ`], each clamped to `-12.0..=12.0`.
    pub bands_db: [f32; 10],
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands_db: [0.0; 10],
        }
    }
}

/// High-level playback transport state serialized to the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackStatus {
    /// No active playback (initial state or after queue exhaustion).
    Stopped,
    /// Track activation requested; waiting for backend to report ready/playing.
    Buffering,
    /// Audio is actively advancing.
    Playing,
    /// Track is loaded or cold-restored from persistence, but output is paused.
    Paused,
}

impl Default for PlaybackStatus {
    fn default() -> Self {
        Self::Stopped
    }
}

/// Queue repeat behavior serialized as `"off"`, `"all"`, or `"one"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl Default for RepeatMode {
    fn default() -> Self {
        Self::Off
    }
}

impl RepeatMode {
    /// Returns the lowercase persistence/wire string representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::One => "one",
        }
    }

    /// Parses a stored repeat mode string (case-insensitive); unknown values fall back to [`Self::Off`].
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "all" => Self::All,
            "one" => Self::One,
            _ => Self::Off,
        }
    }
}

/// Complete playback state snapshot emitted on `marcy://playback-state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSnapshot {
    pub status: PlaybackStatus,
    pub current_track: Option<AudioTrackItem>,
    /// 0-based index of `current_track` in the active playback context, if any.
    pub current_index: Option<usize>,
    pub queue_len: usize,
    /// Current playback position in milliseconds.
    pub position_ms: u64,
    /// Current track duration in milliseconds (`0` when unknown or stopped).
    pub duration_ms: u64,
    /// Linear output volume gain in `0.0..=1.0`.
    pub volume: f32,
    /// Active playback rate multiplier in `0.5..=3.0` (isolated per audiobook).
    pub speed: f32,
    /// Effective crossfade duration in milliseconds actually pushed to the backend.
    /// Forced to `0` when the current or next track is [`MediaType::Audiobook`].
    pub crossfade_ms: u32,
    /// User-configured crossfade preference in milliseconds (`0..=12_000`), preserved even
    /// while [`Self::crossfade_ms`] is suppressed for audiobooks.
    pub requested_crossfade_ms: u32,
    pub shuffle_enabled: bool,
    pub repeat_mode: RepeatMode,
    pub eq: EqConfig,
    /// Active preset name (`Some("Flat")` by default), or `None` for custom EQ tweaks.
    pub active_eq_preset: Option<String>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            current_track: None,
            current_index: None,
            queue_len: 0,
            position_ms: 0,
            duration_ms: 0,
            volume: 1.0,
            speed: 1.0,
            crossfade_ms: 0,
            requested_crossfade_ms: 0,
            shuffle_enabled: false,
            repeat_mode: RepeatMode::Off,
            eq: EqConfig::default(),
            active_eq_preset: Some("Flat".to_string()),
        }
    }
}

/// Transport commands originating from OS/hardware media controls (SMTC, MPRIS, Android
/// MediaSession, Bluetooth headsets).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    /// Target seek position in milliseconds.
    Seek(u64),
}

/// Internally tagged (`"kind"`) event emitted by audio backends to
/// [`crate::audio::PlayerController::handle_backend_event`] and re-emitted on `marcy://audio-event`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AudioEvent {
    /// Backend transport status changed. A `duration_ms` of `0` leaves the controller's cached
    /// duration unchanged.
    PlaybackStateChanged {
        status: PlaybackStatus,
        position_ms: u64,
        duration_ms: u64,
    },
    /// Periodic playback position update (in milliseconds). Drives throttled DB progress writes.
    PositionTick {
        position_ms: u64,
        duration_ms: u64,
    },
    /// Active track finished draining all buffered audio samples after EOF.
    TrackCompleted,
    /// Backend natively crossfaded into the staged next track (`uri`) without requiring a new
    /// `load_and_play` call.
    TrackTransitioned {
        uri: String,
        position_ms: u64,
        duration_ms: u64,
    },
    /// Transport action triggered by OS or headset media controls.
    RemoteCommand {
        command: RemoteCommand,
    },
    /// Non-fatal or track-level backend error message.
    Error {
        message: String,
    },
}

/// User-authorized library folder (filesystem path on desktop, SAF tree URI on Android).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedFolder {
    pub uri: String,
    pub name: String,
}

/// Runtime permission and persisted-folder status returned to the frontend.
///
/// On desktop, both permission booleans are always `true` and `persisted_folders` is empty.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub audio_granted: bool,
    pub notifications_granted: bool,
    pub persisted_folders: Vec<PersistedFolder>,
}
