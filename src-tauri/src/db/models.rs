//! Data transfer structs and enums shared between SQLite (`db/mod.rs`), the library
//! scanner, queue/player layers, and Tauri IPC responses.
//!
//! All IPC-facing types derive `Serialize`/`Deserialize` with `camelCase` field names
//! (or `lowercase` for `FolderKind`) to match the TypeScript frontend contract.
//! Re-exported from `crate::db` so callers import directly from `db::*`.
//!
//! Unit conventions:
//! - `*_ms` fields are durations or playback offsets in milliseconds.
//! - Timestamps (`last_scanned_at`, `updated_at`, `created_at`) are Unix epoch seconds.
//! - `chapter_index` / `index` on chapters are 0-based.

use serde::{Deserialize, Serialize};

use crate::audio::{AudioTrackItem, MediaType};

/// Version tag stamped onto tracks indexed by the current scanner metadata extractor.
/// Bump when metadata extraction or multi-signal classification rules change so
/// existing rows are automatically re-scanned on the next pass.
pub const CURRENT_METADATA_VERSION: i32 = 3;

/// Classification assigned to a watched library folder in the `folders` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderKind {
    Music,
    Audiobook,
}

impl FolderKind {
    /// Returns the lowercase SQLite storage token (`"music"` or `"audiobook"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Music => "music",
            Self::Audiobook => "audiobook",
        }
    }

    /// Parses a persisted folder kind case-insensitively, defaulting unrecognized values to `Music`.
    pub fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("audiobook") {
            Self::Audiobook
        } else {
            Self::Music
        }
    }
}

/// Determines whether a file is indexed as an audiobook or music track.
///
/// Files inside an `Audiobook` folder, as well as `.m4b` / `.m4b.mp4` files in any folder,
/// are always classified as `MediaType::Audiobook` so they stay isolated from music queues.
pub fn classify_media_type(file_name: &str, folder_kind: FolderKind) -> MediaType {
    let lower = file_name.to_ascii_lowercase();
    if folder_kind == FolderKind::Audiobook
        || lower.ends_with(".m4b")
        || lower.ends_with(".m4b.mp4")
    {
        MediaType::Audiobook
    } else {
        MediaType::Music
    }
}

/// Persisted watched folder record from the `folders` table.
///
/// `uri_or_path` is a filesystem path on desktop or a SAF tree URI on Android;
/// `last_scanned_at` is Unix epoch seconds; `custom_art_hash` references `ArtCache`
/// and is preserved across folder upserts/rescans.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRecord {
    pub id: i64,
    pub uri_or_path: String,
    pub name: String,
    pub kind: FolderKind,
    pub last_scanned_at: Option<i64>,
    pub custom_art_hash: Option<String>,
}

/// Indexed audio track record joined with its computed `chapter_count`.
///
/// `duration_ms` is in milliseconds, `size_bytes` in bytes, and `mtime` is the source
/// file modification timestamp in Unix epoch milliseconds (used with `size_bytes` for
/// incremental scan skipping).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackRecord {
    pub id: i64,
    pub folder_id: i64,
    pub uri: String,
    pub file_name: String,
    pub media_type: MediaType,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: u64,
    pub art_hash: Option<String>,
    pub mtime: i64,
    pub size_bytes: u64,
    pub lrc_uri: Option<String>,
    pub chapter_count: u32,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub subtitle: Option<String>,
    pub parent_dir: Option<String>,
    pub media_type_override: Option<MediaType>,
    pub metadata_version: i32,
}

impl TrackRecord {
    /// Projects this database record into the lighter `AudioTrackItem` used by the queue
    /// and playback backends.
    pub fn to_audio_track_item(&self) -> AudioTrackItem {
        AudioTrackItem {
            uri: self.uri.clone(),
            file_name: self.file_name.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            duration_ms: self.duration_ms,
            media_type: self.media_type,
            size_bytes: self.size_bytes,
        }
    }
}

/// Scanner write payload for inserting or updating a row in `tracks` keyed by `uri`.
///
/// `duration_ms` is in milliseconds; `size_bytes` is in bytes.
#[derive(Debug, Clone)]
pub struct NewTrackInput {
    pub folder_id: i64,
    pub uri: String,
    pub file_name: String,
    pub media_type: MediaType,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: u64,
    pub art_hash: Option<String>,
    pub mtime: i64,
    pub size_bytes: u64,
    pub lrc_uri: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub subtitle: Option<String>,
    pub parent_dir: Option<String>,
    pub scanned_folder_kind: FolderKind,
    pub metadata_version: i32,
}

/// Persisted chapter marker belonging to an audiobook (or chaptered audio file).
///
/// `index` is 0-based; `start_ms` and `end_ms` are absolute offsets in milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterRecord {
    pub id: i64,
    pub track_id: i64,
    pub index: u32,
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Scanner write payload for a chapter row replaced atomically alongside its parent track.
///
/// `index` is 0-based; `start_ms` and `end_ms` are in milliseconds.
#[derive(Debug, Clone)]
pub struct NewChapterInput {
    pub index: u32,
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Saved listening state for a single audiobook (`audiobook_progress` table).
///
/// `position_ms` is in milliseconds, `chapter_index` is 0-based, `playback_speed` is
/// clamped to `[0.5, 3.0]` on save, and `updated_at` is Unix epoch seconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudiobookProgress {
    pub track_id: i64,
    pub position_ms: u64,
    pub chapter_index: u32,
    pub playback_speed: f32,
    pub updated_at: i64,
}

/// Join projection pairing an audiobook track with its latest `AudiobookProgress`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentAudiobook {
    pub track: TrackRecord,
    pub progress: AudiobookProgress,
}

/// User-created timestamped note attached to a track (`bookmarks` table).
///
/// `position_ms` is in milliseconds; `created_at` is Unix epoch seconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkRecord {
    pub id: i64,
    pub track_id: i64,
    pub position_ms: u64,
    pub note: String,
    pub created_at: i64,
}

/// Aggregated music artist summary computed from `tracks` where `media_type = 'music'`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistSummary {
    pub name: String,
    pub track_count: u32,
    pub album_count: u32,
    pub art_hash: Option<String>,
}

/// Aggregated music album summary grouped by `(album, album_artist)`.
///
/// `total_duration_ms` is the summed duration of all music tracks in milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumSummary {
    pub album: String,
    pub album_artist: String,
    pub track_count: u32,
    pub total_duration_ms: u64,
    pub art_hash: Option<String>,
}

/// Internally tagged top-ranked FTS5 match returned by `Database::search_grouped`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TopSearchResult {
    Song { track: TrackRecord },
    Audiobook { track: TrackRecord },
    Artist { artist: ArtistSummary },
    Album { album: AlbumSummary },
}

/// Grouped FTS5 search response returned by `search_library`.
///
/// Each bucket is queried separately to prevent large song matches from starving other
/// entity types. `elapsed_ms` is measured wall-clock query time in milliseconds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupedSearchResults {
    pub top_result: Option<TopSearchResult>,
    pub artists: Vec<ArtistSummary>,
    pub albums: Vec<AlbumSummary>,
    pub songs: Vec<TrackRecord>,
    pub audiobooks: Vec<TrackRecord>,
    pub elapsed_ms: f64,
}

/// Summary statistics returned after scanning a folder (or importing MediaStore music).
///
/// `elapsed_ms` is wall-clock duration in milliseconds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSummary {
    pub folder_id: i64,
    pub scanned_files: usize,
    pub skipped_unchanged: usize,
    pub removed_files: usize,
    pub chapters_extracted: usize,
    pub elapsed_ms: u64,
}

/// Event payload emitted by the scanner to report incremental folder-scan progress to the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgressEvent {
    pub folder_id: i64,
    pub folder_name: String,
    pub folder_kind: FolderKind,
    pub phase: String,
    pub scanned: usize,
    pub total: usize,
}

/// Desktop Spotify importer configuration persisted in `importer_settings`.
///
/// `spotify_client_secret` is plaintext in memory/IPC responses but encrypted with Windows
/// DPAPI (`dpapi:` prefix) in SQLite on Windows builds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImporterSettings {
    pub download_root: String,
    pub audio_format: String,
    pub spotify_client_id: String,
    pub spotify_client_secret: String,
}

impl Default for ImporterSettings {
    fn default() -> Self {
        Self {
            download_root: String::new(),
            audio_format: "mp3".to_string(),
            spotify_client_id: String::new(),
            spotify_client_secret: String::new(),
        }
    }
}

/// Link record tracking a Spotify playlist/album/track imported into a library folder.
///
/// Multiple rows may share a `folder_id` (since schema v2) while `canonical_key` is unique.
/// `last_synced_at` and `created_at` are Unix epoch seconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyImportRecord {
    pub id: i64,
    pub folder_id: i64,
    pub canonical_key: String,
    pub spotify_url: String,
    pub kind: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub last_synced_at: Option<i64>,
    pub last_added_count: u32,
    pub last_skipped_count: u32,
    pub created_at: i64,
}

/// Summary view of a user-editable playlist (`user_playlists` + aggregated track stats).
///
/// `total_duration_ms` is in milliseconds; `art_hashes` holds up to 4 distinct track art
/// hashes ordered by earliest playlist position for mosaic covers; `created_at` and
/// `updated_at` are Unix epoch seconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPlaylistSummary {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub custom_art_hash: Option<String>,
    pub track_count: u32,
    pub total_duration_ms: u64,
    pub art_hashes: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
