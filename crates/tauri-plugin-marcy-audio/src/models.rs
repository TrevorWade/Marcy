//! Shared serde wire DTOs between Rust (`src/mobile.rs`) and Android Kotlin
//! (`MarcyAudioPlugin` `@InvokeArg` classes and `MarcyAudioBridge` `JSObject` payloads).
//!
//! Invariant: every struct uses `#[serde(rename_all = "camelCase")]`; field names must stay
//! in exact sync with the corresponding Kotlin properties and JSON keys.

use serde::{Deserialize, Serialize};

/// Persisted SAF document-tree grant returned by `pickFolder` / `buildPermissionStatus`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedFolder {
    pub uri: String,
    pub name: String,
}

/// Runtime permission snapshot returned by `checkStoragePermissions` and `requestStoragePermissions`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatusResponse {
    pub audio_granted: bool,
    pub notifications_granted: bool,
    pub persisted_folders: Vec<PersistedFolder>,
}

/// Audio track metadata returned by `scanMediaStoreAudio` and `listFolderAudio`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFileEntry {
    pub uri: String,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Track duration in milliseconds (`0` if unavailable).
    pub duration_ms: u64,
    /// `"music"` or `"audiobook"`.
    pub media_type: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Last modification timestamp in milliseconds since Unix epoch (defaults to `0`).
    #[serde(default)]
    pub last_modified_ms: i64,
    /// `true` when Android MediaStore marks this row as `IS_AUDIOBOOK != 0` (API 29+).
    #[serde(default)]
    pub is_audiobook: bool,
    /// Optional immediate parent folder display name (e.g. last segment of MediaStore `RELATIVE_PATH`).
    #[serde(default)]
    pub parent_dir: Option<String>,
}

/// Lightweight SAF audio file record returned by `listFolderEntries` (no tag decoding).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawFileEntry {
    pub uri: String,
    pub file_name: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Last modification timestamp in milliseconds since Unix epoch.
    pub last_modified_ms: i64,
    /// Optional sibling `.lrc` lyrics document URI matched by lowercased filename stem.
    pub lrc_uri: Option<String>,
    /// Optional immediate parent folder display name within the scanned SAF tree.
    #[serde(default)]
    pub parent_dir: Option<String>,
}

/// Envelope response for `listFolderEntries`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawFileListResponse {
    pub files: Vec<RawFileEntry>,
}

/// Request payload for Kotlin `openFileFd` (`OpenFdArgs`); `uri` must be `content://`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFdRequest {
    pub uri: String,
}

/// Response from Kotlin `openFileFd` transferring ownership of a detached POSIX descriptor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFdResponse {
    /// Detached read-only file descriptor owned by the Rust caller.
    pub fd: i32,
}

/// Envelope response for `listFolderAudio` and `scanMediaStoreAudio`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderAudioListResponse {
    pub files: Vec<AudioFileEntry>,
}

/// Request payload for Kotlin `listFolderAudio` / `listFolderEntries` (`FolderListArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderListRequest {
    pub tree_uri: String,
}

/// Track descriptor sent to Kotlin `loadAndPlay` / `stageNext` (`LoadTrackArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadTrackRequest {
    pub uri: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Track duration in milliseconds.
    pub duration_ms: u64,
    /// `"music"` or `"audiobook"` (controls speech audio focus and crossfade suppression).
    pub media_type: String,
    /// Initial playback offset in milliseconds.
    pub start_pos_ms: u64,
}

/// Request payload for Kotlin `stageNext` (`StageNextArgs`); `None` clears the staged track.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageNextRequest {
    pub track: Option<LoadTrackRequest>,
}

/// Request payload for Kotlin `seek` (`SeekArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeekRequest {
    /// Target playback position in milliseconds.
    pub position_ms: u64,
}

/// Request payload for Kotlin `setVolume` (`VolumeArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeRequest {
    /// Linear master gain in `[0.0, 1.0]`.
    pub volume: f32,
}

/// Request payload for Kotlin `setSpeed` (`SpeedArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedRequest {
    /// Playback speed multiplier (`[0.5, 3.0]`, pitch unchanged).
    pub speed: f32,
}

/// Request payload for Kotlin `setCrossfadeMs` (`CrossfadeArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfadeRequest {
    /// Requested crossfade duration in milliseconds (`[0, 12000]`).
    pub duration_ms: u32,
}

/// Request payload for Kotlin `setEq` (`EqArgs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqRequest {
    pub enabled: bool,
    /// Pre-EQ gain in dB (clamped to `[-12.0, +12.0]` in Kotlin).
    pub preamp_db: f32,
    /// Up to 10 band gains in dB (31 Hz..16 kHz, each clamped to `[-12.0, +12.0]`).
    pub bands_db: Vec<f32>,
}

/// Event pushed over `"audioEvent"` from `MarcyAudioBridge.emit*`.
///
/// Discriminator `kind` values:
/// - `"state"`: populates `status` (`"playing" | "buffering" | "paused" | "stopped"`), `position_ms`, `duration_ms`
/// - `"position"`: populates `position_ms`, `duration_ms`
/// - `"completed"`: end of active track (`Player.STATE_ENDED`)
/// - `"transitioned"`: crossfade handoff populates `uri`, `position_ms`, `duration_ms`
/// - `"remote"`: populates `command` (`"next" | "previous"`) and optional `seek_ms`
/// - `"error"`: populates `message`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeAudioEvent {
    pub kind: String,
    pub status: Option<String>,
    pub uri: Option<String>,
    /// Playback position in milliseconds when present.
    pub position_ms: Option<u64>,
    /// Track duration in milliseconds when present.
    pub duration_ms: Option<u64>,
    pub command: Option<String>,
    /// Optional remote seek target in milliseconds.
    pub seek_ms: Option<u64>,
    pub message: Option<String>,
}

/// Response from Kotlin `checkBatteryOptimization`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryOptimizationStatus {
    /// `true` when the app is exempt from Doze battery optimizations (or on API < 23).
    pub ignoring: bool,
}

#[cfg(test)]
mod tests {
    use super::{AudioFileEntry, RawFileEntry};

    #[test]
    fn raw_file_entry_deserializes_with_and_without_parent_dir() {
        let with_parent = r#"{
            "uri": "content://example/tree/1/document/2",
            "fileName": "ch01.m4b",
            "sizeBytes": 12345,
            "lastModifiedMs": 1700000000000,
            "lrcUri": null,
            "parentDir": "Dungeon Crawler Carl"
        }"#;
        let parsed: RawFileEntry = serde_json::from_str(with_parent).unwrap();
        assert_eq!(parsed.parent_dir.as_deref(), Some("Dungeon Crawler Carl"));

        let without_parent = r#"{
            "uri": "content://example/tree/1/document/2",
            "fileName": "ch01.m4b",
            "sizeBytes": 12345,
            "lastModifiedMs": 1700000000000,
            "lrcUri": null
        }"#;
        let parsed_default: RawFileEntry = serde_json::from_str(without_parent).unwrap();
        assert_eq!(parsed_default.parent_dir, None);
    }

    #[test]
    fn audio_file_entry_deserializes_with_and_without_audiobook_and_parent_dir() {
        let with_fields = r#"{
            "uri": "content://media/external/audio/media/42",
            "fileName": "book.m4b",
            "title": "Book",
            "artist": "Author",
            "album": "Series",
            "durationMs": 60000,
            "mediaType": "audiobook",
            "sizeBytes": 99999,
            "lastModifiedMs": 1700000000000,
            "isAudiobook": true,
            "parentDir": "DCC"
        }"#;
        let parsed: AudioFileEntry = serde_json::from_str(with_fields).unwrap();
        assert!(parsed.is_audiobook);
        assert_eq!(parsed.parent_dir.as_deref(), Some("DCC"));

        let without_fields = r#"{
            "uri": "content://media/external/audio/media/42",
            "fileName": "book.m4b",
            "title": "Book",
            "artist": "Author",
            "album": "Series",
            "durationMs": 60000,
            "mediaType": "music",
            "sizeBytes": 99999
        }"#;
        let parsed_default: AudioFileEntry = serde_json::from_str(without_fields).unwrap();
        assert!(!parsed_default.is_audiobook);
        assert_eq!(parsed_default.parent_dir, None);
        assert_eq!(parsed_default.last_modified_ms, 0);
    }
}
