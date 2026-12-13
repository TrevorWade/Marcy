use serde::{Deserialize, Serialize};

pub const EQ_BAND_FREQUENCIES_HZ: [u32; 10] = [
    31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Music,
    Audiobook,
}

impl Default for MediaType {
    fn default() -> Self {
        Self::Music
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackItem {
    pub uri: String,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub media_type: MediaType,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqPreset {
    pub name: String,
    pub preamp_db: f32,
    pub bands_db: [f32; 10],
    pub is_builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqConfig {
    pub enabled: bool,
    pub preamp_db: f32,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackStatus {
    Stopped,
    Buffering,
    Playing,
    Paused,
}

impl Default for PlaybackStatus {
    fn default() -> Self {
        Self::Stopped
    }
}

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
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "all",
            Self::One => "one",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "all" => Self::All,
            "one" => Self::One,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSnapshot {
    pub status: PlaybackStatus,
    pub current_track: Option<AudioTrackItem>,
    pub current_index: Option<usize>,
    pub queue_len: usize,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub speed: f32,
    pub crossfade_ms: u32,
    pub requested_crossfade_ms: u32,
    pub shuffle_enabled: bool,
    pub repeat_mode: RepeatMode,
    pub eq: EqConfig,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(u64),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AudioEvent {
    PlaybackStateChanged {
        status: PlaybackStatus,
        position_ms: u64,
        duration_ms: u64,
    },
    PositionTick {
        position_ms: u64,
        duration_ms: u64,
    },
    TrackCompleted,
    TrackTransitioned {
        uri: String,
        position_ms: u64,
        duration_ms: u64,
    },
    RemoteCommand {
        command: RemoteCommand,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedFolder {
    pub uri: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub audio_granted: bool,
    pub notifications_granted: bool,
    pub persisted_folders: Vec<PersistedFolder>,
}
