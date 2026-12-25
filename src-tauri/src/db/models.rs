use serde::{Deserialize, Serialize};

use crate::audio::{AudioTrackItem, MediaType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderKind {
    Music,
    Audiobook,
}

impl FolderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Music => "music",
            Self::Audiobook => "audiobook",
        }
    }

    pub fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("audiobook") {
            Self::Audiobook
        } else {
            Self::Music
        }
    }
}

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
}

impl TrackRecord {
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
}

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

#[derive(Debug, Clone)]
pub struct NewChapterInput {
    pub index: u32,
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudiobookProgress {
    pub track_id: i64,
    pub position_ms: u64,
    pub chapter_index: u32,
    pub playback_speed: f32,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentAudiobook {
    pub track: TrackRecord,
    pub progress: AudiobookProgress,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkRecord {
    pub id: i64,
    pub track_id: i64,
    pub position_ms: u64,
    pub note: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistSummary {
    pub name: String,
    pub track_count: u32,
    pub album_count: u32,
    pub art_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumSummary {
    pub album: String,
    pub album_artist: String,
    pub track_count: u32,
    pub total_duration_ms: u64,
    pub art_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TopSearchResult {
    Song { track: TrackRecord },
    Audiobook { track: TrackRecord },
    Artist { artist: ArtistSummary },
    Album { album: AlbumSummary },
}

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
