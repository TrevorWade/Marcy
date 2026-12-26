//! SQLite persistence layer for Marcy's library index, playback queue, audio DSP settings,
//! lyrics cache, audiobook progress/bookmarks, favorites, user playlists, and Spotify importer.
//!
//! Architecture & callers:
//! - Managed as a shared `Arc<Database>` Tauri singleton in `src/lib.rs`, used by Tauri IPC
//!   commands, `scanner`, `lyrics`, `importer`, and `PlayerController`.
//! - Schema DDL and ordered `PRAGMA user_version` (v0 -> v4) migrations live in `schema.rs`
//!   (`journal_mode = WAL`, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout = 5000`).
//! - Serde-serialized IPC records live in `models.rs` and are re-exported here.
//!
//! Critical invariants & concurrency:
//! - `Database` serializes all access through a non-reentrant `std::sync::Mutex<Connection>`.
//!   Methods that call another `Database` method (e.g., `upsert_folder` ->
//!   `reclassify_folder_tracks` -> `rebuild_search_index`, `remove_folder`,
//!   `save_eq_preset`) MUST drop the mutex guard before calling the helper to avoid deadlock.
//! - On Windows, `importer_settings.spotify_client_secret` is encrypted at rest with DPAPI
//!   (`dpapi:` hex prefix via `secret_store`). Legacy plaintext rows remain readable and are
//!   re-encrypted in place on read. Non-Windows builds (including Android) pass plaintext
//!   through because the desktop Spotify importer does not run there.
//! - Periodic playback position saves use `update_queue_position` (single-row `UPDATE` on
//!   `queue_meta`) rather than `save_queue_state` (full delete-and-reinsert of `queue_items`).
//! - Timestamps written via `unix_now_secs()` are Unix epoch seconds; `*_ms` fields are ms.

pub mod models;
pub mod schema;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::audio::dsp::builtin_eq_presets;
use crate::audio::{AudioTrackItem, EqConfig, EqPreset, MediaType};

/// Validates and trims a Spotify Client ID or Client Secret before persistence or CLI use.
///
/// Allows an empty string (credentials cleared). Non-empty values must be 16–64 ASCII
/// alphanumeric characters and must not start with `-`, blocking CLI flag injection when
/// credentials are forwarded to external importer tools.
pub(crate) fn validate_spotify_credential(label: &str, value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with('-')
        || trimmed.len() < 16
        || trimmed.len() > 64
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(format!(
            "Invalid {label}: expected 16-64 ASCII letters or digits."
        ));
    }
    Ok(trimmed.to_string())
}

/// Platform-specific at-rest protection for `importer_settings.spotify_client_secret`.
///
/// On Windows, wraps `CryptProtectData` / `CryptUnprotectData` (Windows DPAPI, user-scoped)
/// and stores ciphertext as lowercase hex prefixed with `dpapi:`. On non-Windows targets,
/// functions are no-op passthroughs.
mod secret_store {
    /// Prefix marking a SQLite secret value as DPAPI ciphertext rather than legacy plaintext.
    const DPAPI_PREFIX: &str = "dpapi:";

    /// Returns `true` if `stored` carries the `dpapi:` ciphertext prefix.
    pub fn is_encrypted(stored: &str) -> bool {
        stored.starts_with(DPAPI_PREFIX)
    }

    #[cfg(target_os = "windows")]
    mod platform {
        use super::DPAPI_PREFIX;
        use std::ffi::c_void;
        use std::ptr;

        // Disallow Windows credential UI prompts during headless background DB access.
        const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

        /// Win32 `DATA_BLOB` layout expected by `crypt32.dll`.
        #[repr(C)]
        struct DataBlob {
            cb_data: u32,
            pb_data: *mut u8,
        }

        #[link(name = "crypt32")]
        extern "system" {
            fn CryptProtectData(
                p_data_in: *const DataBlob,
                sz_data_descr: *const u16,
                p_optional_entropy: *const DataBlob,
                pv_reserved: *mut c_void,
                p_prompt_struct: *mut c_void,
                dw_flags: u32,
                p_data_out: *mut DataBlob,
            ) -> i32;

            fn CryptUnprotectData(
                p_data_in: *const DataBlob,
                ppsz_data_descr: *mut *mut u16,
                p_optional_entropy: *const DataBlob,
                pv_reserved: *mut c_void,
                p_prompt_struct: *mut c_void,
                dw_flags: u32,
                p_data_out: *mut DataBlob,
            ) -> i32;
        }

        #[link(name = "kernel32")]
        extern "system" {
            // Buffers returned in `out_blob.pb_data` by CryptProtectData/CryptUnprotectData
            // are allocated by Windows and must be released with `LocalFree`.
            fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        }

        fn hex_encode(bytes: &[u8]) -> String {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let mut out = String::with_capacity(bytes.len() * 2);
            for &b in bytes {
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
            out
        }

        fn hex_decode(hex: &str) -> Result<Vec<u8>, String> {
            if !hex.len().is_multiple_of(2) {
                return Err("Corrupted encrypted secret length.".to_string());
            }
            let mut out = Vec::with_capacity(hex.len() / 2);
            let bytes = hex.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                let hi = (bytes[i] as char)
                    .to_digit(16)
                    .ok_or_else(|| "Corrupted encrypted secret hex.".to_string())?;
                let lo = (bytes[i + 1] as char)
                    .to_digit(16)
                    .ok_or_else(|| "Corrupted encrypted secret hex.".to_string())?;
                out.push(((hi << 4) | lo) as u8);
                i += 2;
            }
            Ok(out)
        }

        /// Encrypts `plaintext` with user-scoped Windows DPAPI and returns `dpapi:<hex>`.
        /// Empty strings are stored unencrypted as `""`.
        pub fn protect(plaintext: &str) -> Result<String, String> {
            if plaintext.is_empty() {
                return Ok(String::new());
            }
            let mut input_bytes = plaintext.as_bytes().to_vec();
            let in_blob = DataBlob {
                cb_data: u32::try_from(input_bytes.len())
                    .map_err(|_| "Secret exceeds DPAPI size limit.".to_string())?,
                pb_data: input_bytes.as_mut_ptr(),
            };
            let mut out_blob = DataBlob {
                cb_data: 0,
                pb_data: ptr::null_mut(),
            };
            let ok = unsafe {
                CryptProtectData(
                    &in_blob,
                    ptr::null(),
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out_blob,
                )
            };
            if ok == 0 || out_blob.pb_data.is_null() {
                return Err("Failed to encrypt Spotify client secret with Windows DPAPI.".to_string());
            }
            let enc_bytes = unsafe {
                std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec()
            };
            unsafe {
                LocalFree(out_blob.pb_data as *mut c_void);
            }
            Ok(format!("{DPAPI_PREFIX}{}", hex_encode(&enc_bytes)))
        }

        /// Decrypts a `dpapi:<hex>` secret via Windows DPAPI.
        /// Empty strings return `""`; values lacking the `dpapi:` prefix are returned verbatim
        /// as legacy plaintext so `get_importer_settings` can migrate them in place.
        pub fn unprotect(stored: &str) -> Result<String, String> {
            if stored.is_empty() {
                return Ok(String::new());
            }
            let Some(hex) = stored.strip_prefix(DPAPI_PREFIX) else {
                // Legacy plaintext row; caller may re-encrypt in place.
                return Ok(stored.to_string());
            };
            let mut enc_bytes = hex_decode(hex)?;
            let in_blob = DataBlob {
                cb_data: u32::try_from(enc_bytes.len())
                    .map_err(|_| "Encrypted secret exceeds DPAPI size limit.".to_string())?,
                pb_data: enc_bytes.as_mut_ptr(),
            };
            let mut out_blob = DataBlob {
                cb_data: 0,
                pb_data: ptr::null_mut(),
            };
            let ok = unsafe {
                CryptUnprotectData(
                    &in_blob,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out_blob,
                )
            };
            if ok == 0 || out_blob.pb_data.is_null() {
                return Err("Failed to decrypt stored Spotify client secret.".to_string());
            }
            let dec_bytes = unsafe {
                std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec()
            };
            unsafe {
                LocalFree(out_blob.pb_data as *mut c_void);
            }
            String::from_utf8(dec_bytes)
                .map_err(|_| "Decrypted Spotify client secret is not valid UTF-8.".to_string())
        }
    }

    #[cfg(not(target_os = "windows"))]
    mod platform {
        // Non-Windows platforms: Android does not run the desktop Spotify importer.
        /// Passthrough fallback on non-Windows targets (stores secret unmodified).
        pub fn protect(plaintext: &str) -> Result<String, String> {
            Ok(plaintext.to_string())
        }

        /// Passthrough fallback on non-Windows targets (returns stored value unmodified).
        pub fn unprotect(stored: &str) -> Result<String, String> {
            Ok(stored.to_string())
        }
    }

    /// Encrypts `plaintext` using the platform secret store (DPAPI on Windows, no-op elsewhere).
    pub fn protect(plaintext: &str) -> Result<String, String> {
        platform::protect(plaintext)
    }

    /// Decrypts `stored` using the platform secret store (DPAPI on Windows, no-op elsewhere).
    pub fn unprotect(stored: &str) -> Result<String, String> {
        platform::unprotect(stored)
    }
}

/// Persisted global audio DSP settings stored in singleton row `audio_settings (id = 1)`.
///
/// `crossfade_ms` is clamped to `[0, 12_000]` ms; `music_speed` to `[0.5, 3.0]`; EQ preamp
/// and band gains are clamped to `[-12.0, 12.0]` dB on both save and load.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedAudioSettings {
    pub eq: EqConfig,
    pub active_eq_preset: Option<String>,
    pub crossfade_ms: u32,
    pub music_speed: f32,
}

/// Cached lyrics payload keyed by `track_uri` in the `lyrics_cache` table.
///
/// `offset_ms` is a signed sync adjustment in milliseconds; `fetched_at` is Unix epoch seconds.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedLyricsRecord {
    pub track_uri: String,
    pub source: String,
    pub synced_lrc: Option<String>,
    pub plain_lyrics: Option<String>,
    pub instrumental: bool,
    pub offset_ms: i64,
    pub fetched_at: i64,
}

/// Full serialized snapshot of `QueueManager` stored across `queue_meta` and `queue_items`.
///
/// `current_position_ms` is in milliseconds. `repeat_mode` stores `"off"`, `"all"`, or `"one"`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedQueueState {
    pub current_track: Option<AudioTrackItem>,
    pub current_position_ms: u64,
    pub shuffle_enabled: bool,
    pub repeat_mode: String,
    pub context_label: String,
    pub history: Vec<AudioTrackItem>,
    pub user_queue: Vec<AudioTrackItem>,
    pub context_queue: Vec<AudioTrackItem>,
    pub original_order: Vec<AudioTrackItem>,
}

pub use models::{
    classify_media_type, AlbumSummary, ArtistSummary, AudiobookProgress, BookmarkRecord,
    ChapterRecord, FolderKind, FolderRecord, GroupedSearchResults, ImporterSettings,
    NewChapterInput, NewTrackInput, RecentAudiobook, ScanProgressEvent, ScanSummary,
    SpotifyImportRecord, TopSearchResult, TrackRecord, UserPlaylistSummary,
    CURRENT_METADATA_VERSION,
};

/// Lightweight file fingerprint
/// `(mtime_ms, size_bytes, lrc_uri, scanned_folder_kind, media_type_override, metadata_version)`
/// (Unix epoch milliseconds for `mtime_ms`) used by the scanner to skip unchanged files
/// without re-reading audio tags.
pub type FileFingerprint = (i64, u64, Option<String>, Option<String>, Option<MediaType>, i32);

/// Thread-safe handle to Marcy's SQLite database protected by a `Mutex<Connection>`.
pub struct Database {
    conn: Mutex<Connection>,
}

/// Returns the current wall-clock time as Unix epoch seconds (or `0` if before epoch).
fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn media_type_str(mt: MediaType) -> &'static str {
    match mt {
        MediaType::Audiobook => "audiobook",
        MediaType::Music => "music",
    }
}

fn parse_media_type(s: &str) -> MediaType {
    if s.eq_ignore_ascii_case("audiobook") {
        MediaType::Audiobook
    } else {
        MediaType::Music
    }
}

fn row_to_track(row: &Row<'_>) -> rusqlite::Result<TrackRecord> {
    let mt_raw: String = row.get("media_type")?;
    let override_raw: Option<String> = row.get("media_type_override")?;
    Ok(TrackRecord {
        id: row.get("id")?,
        folder_id: row.get("folder_id")?,
        uri: row.get("uri")?,
        file_name: row.get("file_name")?,
        media_type: parse_media_type(&mt_raw),
        title: row.get("title")?,
        artist: row.get("artist")?,
        album_artist: row.get("album_artist")?,
        album: row.get("album")?,
        track_no: row.get::<_, Option<i64>>("track_no")?.map(|v| v as u32),
        disc_no: row.get::<_, Option<i64>>("disc_no")?.map(|v| v as u32),
        duration_ms: row.get::<_, i64>("duration_ms")?.max(0) as u64,
        art_hash: row.get("art_hash")?,
        mtime: row.get("mtime")?,
        size_bytes: row.get::<_, i64>("size_bytes")?.max(0) as u64,
        lrc_uri: row.get("lrc_uri")?,
        chapter_count: row.get::<_, Option<i64>>("chapter_count")?.unwrap_or(0).max(0) as u32,
        series: row.get("series")?,
        series_index: row.get("series_index")?,
        subtitle: row.get("subtitle")?,
        parent_dir: row.get("parent_dir")?,
        media_type_override: override_raw.as_deref().map(parse_media_type),
        metadata_version: row.get::<_, i64>("metadata_version")? as i32,
    })
}

/// Shared `SELECT` projection for `TrackRecord`, including the correlated `chapter_count`.
const TRACK_SELECT_SQL: &str = "
    SELECT t.id, t.folder_id, t.uri, t.file_name, t.media_type, t.title, t.artist,
           t.album_artist, t.album, t.track_no, t.disc_no, t.duration_ms, t.art_hash,
           t.mtime, t.size_bytes, t.lrc_uri, t.series, t.series_index, t.subtitle,
           t.parent_dir, t.media_type_override, t.metadata_version,
           (SELECT COUNT(*) FROM chapters c WHERE c.track_id = t.id) AS chapter_count
    FROM tracks t
";

/// Extracts `(authority, document_id)` from an Android SAF document URI of the form
/// `content://<authority>/tree/<tree_id>/document/<doc_id>`.
pub(crate) fn extract_saf_authority_and_doc_id(uri: &str) -> Option<(&str, &str)> {
    let without_query = uri.split(['?', '#']).next()?;
    let rest = without_query.strip_prefix("content://")?;
    let (authority, after_authority) = rest.split_once("/tree/")?;
    if authority.is_empty() || authority.contains('/') {
        return None;
    }
    let (tree_id, doc_id) = after_authority.split_once("/document/")?;
    if tree_id.is_empty() || doc_id.is_empty() {
        return None;
    }
    Some((authority, doc_id))
}

/// Maps `(authority, doc_id)` to `(owner_folder_id, owner_folder_uri_len)` for SAF overlap checks.
pub type SafDocOwnersMap = HashMap<(String, String), (i64, usize)>;

/// Normalized identity key for a non-MediaStore track used to detect MediaStore duplicates.
#[derive(Debug, Clone)]
pub struct NonMediaStoreFileKey {
    pub lower_file_name: String,
    pub size_bytes: u64,
    pub lower_parent_dir: Option<String>,
    pub duration_ms: u64,
    pub lower_title: String,
    pub lower_artist: String,
}

fn normalized_opt_dir(dir: Option<&str>) -> Option<&str> {
    dir.map(str::trim).filter(|s| !s.is_empty())
}

fn compatible_duration(a: u64, b: u64) -> bool {
    a == 0 || b == 0 || a.abs_diff(b) <= 2_000
}

fn is_known_artist(lower_artist: &str) -> bool {
    !lower_artist.is_empty() && lower_artist != "unknown artist"
}

/// Returns `true` when a MediaStore entry matches a candidate non-MediaStore track
/// (callers must have already matched `file_name` case-insensitively and positive `size_bytes`).
///
/// When both sides know `parent_dir`, requires directory equality and compatible duration.
/// When either side lacks `parent_dir` (e.g. Android API < 29 or pre-v4 rows), requires positive
/// matching duration, non-empty matching title, and compatible artist to prevent false merges of
/// generic filenames like `01.mp3`.
#[allow(clippy::too_many_arguments)]
pub fn is_mediastore_duplicate_match(
    ms_dir: Option<&str>,
    ms_dur: u64,
    ms_title: &str,
    ms_artist: &str,
    candidate_dir: Option<&str>,
    candidate_dur: u64,
    candidate_title: &str,
    candidate_artist: &str,
) -> bool {
    match (normalized_opt_dir(ms_dir), normalized_opt_dir(candidate_dir)) {
        (Some(da), Some(db)) => da.eq_ignore_ascii_case(db) && compatible_duration(ms_dur, candidate_dur),
        _ => {
            if ms_dur == 0 || candidate_dur == 0 || ms_dur.abs_diff(candidate_dur) > 2_000 {
                return false;
            }
            let t_a = ms_title.trim();
            let t_b = candidate_title.trim();
            if t_a.is_empty() || t_b.is_empty() || !t_a.eq_ignore_ascii_case(t_b) {
                return false;
            }
            let a_a = ms_artist.trim().to_ascii_lowercase();
            let a_b = candidate_artist.trim().to_ascii_lowercase();
            if is_known_artist(&a_a) && is_known_artist(&a_b) {
                a_a == a_b
            } else {
                true
            }
        }
    }
}

impl Database {
    /// Opens (or creates) the SQLite database file at `path`, creates missing parent
    /// directories, applies PRAGMAs, and runs pending v0 -> v4 schema migrations.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create DB directory: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("Failed to open SQLite: {e}"))?;
        schema::initialize_schema(&conn)
            .map_err(|e| format!("Failed to initialize SQLite schema: {e}"))?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        if let Err(err) = db.deduplicate_overlapping_tracks() {
            eprintln!("[marcy] startup dedup warning: {err}");
        }
        Ok(db)
    }

    /// Returns identity keys for every track outside the virtual `mediastore://audio` folder
    /// so MediaStore scans can skip duplicates already indexed via SAF or local folders.
    pub fn list_non_mediastore_file_keys(&self) -> Result<Vec<NonMediaStoreFileKey>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT t.file_name, t.size_bytes, t.parent_dir, t.duration_ms, t.title, t.artist
                 FROM tracks t
                 JOIN folders f ON f.id = t.folder_id
                 WHERE f.uri_or_path != 'mediastore://audio'",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let file_name: String = row.get(0)?;
                let size_bytes = row.get::<_, i64>(1)?.max(0) as u64;
                let parent_dir: Option<String> = row.get(2)?;
                let duration_ms = row.get::<_, i64>(3)?.max(0) as u64;
                let title: String = row.get(4)?;
                let artist: String = row.get(5)?;
                Ok(NonMediaStoreFileKey {
                    lower_file_name: file_name.to_ascii_lowercase(),
                    size_bytes,
                    lower_parent_dir: normalized_opt_dir(parent_dir.as_deref())
                        .map(|s| s.to_ascii_lowercase()),
                    duration_ms,
                    lower_title: title.trim().to_ascii_lowercase(),
                    lower_artist: artist.trim().to_ascii_lowercase(),
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Returns `(authority, doc_id) -> (folder_id, folder_uri_len)` keeping the most specific
    /// (longest `folder_uri`) non-MediaStore SAF folder owning each document.
    pub fn list_saf_doc_owners(&self) -> Result<SafDocOwnersMap, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT t.folder_id, t.uri, f.uri_or_path
                 FROM tracks t
                 JOIN folders f ON f.id = t.folder_id
                 WHERE f.uri_or_path != 'mediastore://audio'
                   AND t.uri LIKE 'content://%'",
            )
            .map_err(|e| e.to_string())?;
        let mut owners: HashMap<(String, String), (i64, usize)> = HashMap::new();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (folder_id, uri, folder_uri) = row.map_err(|e| e.to_string())?;
            if let Some((auth, doc_id)) = extract_saf_authority_and_doc_id(&uri) {
                let len = folder_uri.len();
                let key = (auth.to_string(), doc_id.to_string());
                let replace = match owners.get(&key) {
                    None => true,
                    Some(&(_, existing_len)) => len > existing_len,
                };
                if replace {
                    owners.insert(key, (folder_id, len));
                }
            }
        }
        Ok(owners)
    }

    /// Losslessly removes duplicate tracks produced by overlapping Android SAF parent/child tree
    /// grants or by having both `mediastore://audio` and SAF/local folders index the same file.
    ///
    /// Migrates favorites, playlist memberships (re-compacting affected playlist positions),
    /// audiobook progress (keeping newest `updated_at`), bookmarks, `media_type_override`, and
    /// newest `last_played_at` from each deleted duplicate onto the surviving row before deleting
    /// the duplicate. Rebuilds FTS5 if any rows were removed.
    pub fn deduplicate_overlapping_tracks(&self) -> Result<usize, String> {
        struct DedupRow {
            id: i64,
            uri: String,
            file_name: String,
            size_bytes: u64,
            duration_ms: u64,
            parent_dir: Option<String>,
            title: String,
            artist: String,
            folder_uri: String,
        }

        let removed = {
            let mut conn = self.conn.lock().unwrap();
            let rows: Vec<DedupRow> = {
                let mut stmt = conn
                    .prepare(
                        "SELECT t.id, t.uri, t.file_name, t.size_bytes, t.duration_ms,
                                t.parent_dir, t.title, t.artist, f.uri_or_path
                         FROM tracks t
                         JOIN folders f ON f.id = t.folder_id
                         ORDER BY t.id ASC",
                    )
                    .map_err(|e| e.to_string())?;
                let mapped = stmt
                    .query_map([], |row| {
                        Ok(DedupRow {
                            id: row.get(0)?,
                            uri: row.get(1)?,
                            file_name: row.get(2)?,
                            size_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                            duration_ms: row.get::<_, i64>(4)?.max(0) as u64,
                            parent_dir: row.get(5)?,
                            title: row.get(6)?,
                            artist: row.get(7)?,
                            folder_uri: row.get(8)?,
                        })
                    })
                    .map_err(|e| e.to_string())?;
                mapped
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            };

            let mut dup_to_keep: Vec<(i64, i64)> = Vec::new();
            let mut removed_ids: HashSet<i64> = HashSet::new();

            // Pass 1: overlapping SAF tree grants pointing at the exact same (authority, doc_id).
            let mut saf_groups: HashMap<(String, String), Vec<usize>> = HashMap::new();
            for (idx, row) in rows.iter().enumerate() {
                if row.folder_uri == "mediastore://audio" {
                    continue;
                }
                if let Some((auth, doc_id)) = extract_saf_authority_and_doc_id(&row.uri) {
                    saf_groups
                        .entry((auth.to_string(), doc_id.to_string()))
                        .or_default()
                        .push(idx);
                }
            }
            for indices in saf_groups.into_values() {
                if indices.len() < 2 {
                    continue;
                }
                // Keep the row in the more specific folder (longest folder_uri), tie-break lowest id.
                let keep_idx = *indices
                    .iter()
                    .max_by_key(|&&i| (rows[i].folder_uri.len(), std::cmp::Reverse(rows[i].id)))
                    .unwrap();
                let keep_id = rows[keep_idx].id;
                for i in indices {
                    if i != keep_idx {
                        let dup_id = rows[i].id;
                        if removed_ids.insert(dup_id) {
                            dup_to_keep.push((dup_id, keep_id));
                        }
                    }
                }
            }

            // Pass 2: `mediastore://audio` entries duplicating a surviving non-MediaStore track.
            let mut non_ms_index: HashMap<(String, u64), Vec<&DedupRow>> = HashMap::new();
            for r in &rows {
                if r.folder_uri != "mediastore://audio"
                    && r.size_bytes > 0
                    && !removed_ids.contains(&r.id)
                {
                    non_ms_index
                        .entry((r.file_name.to_ascii_lowercase(), r.size_bytes))
                        .or_default()
                        .push(r);
                }
            }
            for row in &rows {
                if row.folder_uri != "mediastore://audio" || row.size_bytes == 0 {
                    continue;
                }
                let key = (row.file_name.to_ascii_lowercase(), row.size_bytes);
                if let Some(candidates) = non_ms_index.get(&key) {
                    if let Some(target) = candidates.iter().find(|saf| {
                        is_mediastore_duplicate_match(
                            row.parent_dir.as_deref(),
                            row.duration_ms,
                            &row.title,
                            &row.artist,
                            saf.parent_dir.as_deref(),
                            saf.duration_ms,
                            &saf.title,
                            &saf.artist,
                        )
                    }) {
                        if removed_ids.insert(row.id) {
                            dup_to_keep.push((row.id, target.id));
                        }
                    }
                }
            }

            if !dup_to_keep.is_empty() {
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                let mut touched_playlists: HashSet<i64> = HashSet::new();
                for &(dup_id, keep_id) in &dup_to_keep {
                    {
                        let mut pl_stmt = tx
                            .prepare(
                                "SELECT DISTINCT playlist_id FROM user_playlist_tracks WHERE track_id = ?1",
                            )
                            .map_err(|e| e.to_string())?;
                        let pl_rows = pl_stmt
                            .query_map(params![dup_id], |row| row.get::<_, i64>(0))
                            .map_err(|e| e.to_string())?;
                        for pl_id in pl_rows {
                            touched_playlists.insert(pl_id.map_err(|e| e.to_string())?);
                        }
                    }

                    tx.execute(
                        "UPDATE tracks
                         SET media_type_override = (SELECT media_type_override FROM tracks WHERE id = ?2),
                             media_type = (SELECT media_type_override FROM tracks WHERE id = ?2)
                         WHERE id = ?1
                           AND media_type_override IS NULL
                           AND (SELECT media_type_override FROM tracks WHERE id = ?2) IS NOT NULL",
                        params![keep_id, dup_id],
                    )
                    .map_err(|e| e.to_string())?;

                    tx.execute(
                        "UPDATE tracks
                         SET last_played_at = CASE
                             WHEN last_played_at IS NULL THEN (SELECT last_played_at FROM tracks WHERE id = ?2)
                             WHEN (SELECT last_played_at FROM tracks WHERE id = ?2) IS NULL THEN last_played_at
                             WHEN (SELECT last_played_at FROM tracks WHERE id = ?2) > last_played_at THEN (SELECT last_played_at FROM tracks WHERE id = ?2)
                             ELSE last_played_at
                         END
                         WHERE id = ?1",
                        params![keep_id, dup_id],
                    )
                    .map_err(|e| e.to_string())?;

                    tx.execute(
                        "INSERT OR IGNORE INTO favorites (track_id, created_at)
                         SELECT ?1, created_at FROM favorites WHERE track_id = ?2",
                        params![keep_id, dup_id],
                    )
                    .map_err(|e| e.to_string())?;

                    tx.execute(
                        "INSERT OR IGNORE INTO user_playlist_tracks (playlist_id, track_id, position, added_at)
                         SELECT playlist_id, ?1, position, added_at FROM user_playlist_tracks WHERE track_id = ?2",
                        params![keep_id, dup_id],
                    )
                    .map_err(|e| e.to_string())?;

                    tx.execute(
                        "INSERT INTO audiobook_progress (track_id, position_ms, chapter_index, playback_speed, updated_at)
                         SELECT ?1, position_ms, chapter_index, playback_speed, updated_at
                         FROM audiobook_progress WHERE track_id = ?2
                         ON CONFLICT(track_id) DO UPDATE SET
                             position_ms = CASE WHEN excluded.updated_at > audiobook_progress.updated_at THEN excluded.position_ms ELSE audiobook_progress.position_ms END,
                             chapter_index = CASE WHEN excluded.updated_at > audiobook_progress.updated_at THEN excluded.chapter_index ELSE audiobook_progress.chapter_index END,
                             playback_speed = CASE WHEN excluded.updated_at > audiobook_progress.updated_at THEN excluded.playback_speed ELSE audiobook_progress.playback_speed END,
                             updated_at = CASE WHEN excluded.updated_at > audiobook_progress.updated_at THEN excluded.updated_at ELSE audiobook_progress.updated_at END",
                        params![keep_id, dup_id],
                    )
                    .map_err(|e| e.to_string())?;

                    tx.execute(
                        "UPDATE bookmarks SET track_id = ?1 WHERE track_id = ?2",
                        params![keep_id, dup_id],
                    )
                    .map_err(|e| e.to_string())?;

                    tx.execute("DELETE FROM tracks WHERE id = ?1", params![dup_id])
                        .map_err(|e| e.to_string())?;
                }

                let now = unix_now_secs();
                for playlist_id in touched_playlists {
                    let row_ids: Vec<i64> = {
                        let mut stmt = tx
                            .prepare(
                                "SELECT id FROM user_playlist_tracks
                                 WHERE playlist_id = ?1
                                 ORDER BY position ASC, id ASC",
                            )
                            .map_err(|e| e.to_string())?;
                        let mapped = stmt
                            .query_map(params![playlist_id], |row| row.get::<_, i64>(0))
                            .map_err(|e| e.to_string())?;
                        mapped
                            .collect::<Result<Vec<_>, _>>()
                            .map_err(|e| e.to_string())?
                    };
                    for (pos, entry_id) in row_ids.into_iter().enumerate() {
                        tx.execute(
                            "UPDATE user_playlist_tracks SET position = ?1 WHERE id = ?2",
                            params![pos as i64, entry_id],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                    tx.execute(
                        "UPDATE user_playlists SET updated_at = ?1 WHERE id = ?2",
                        params![now, playlist_id],
                    )
                    .map_err(|e| e.to_string())?;
                }

                tx.commit().map_err(|e| e.to_string())?;
            }

            dup_to_keep.len()
        };

        if removed > 0 {
            self.rebuild_search_index()?;
        }
        Ok(removed)
    }

    /// Opens an isolated in-memory SQLite database initialized to schema v4 (used by tests).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        schema::initialize_schema(&conn).map_err(|e| e.to_string())?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Inserts or updates a watched folder by `uri_or_path` while preserving `custom_art_hash`.
    ///
    /// Also reclassifies existing tracks in that folder if `kind` changed (and rebuilds
    /// FTS5 when any track flips between music and audiobook).
    pub fn upsert_folder(
        &self,
        uri_or_path: &str,
        name: &str,
        kind: FolderKind,
    ) -> Result<FolderRecord, String> {
        let folder = {
            let conn = self.conn.lock().unwrap();
            // Do not include `custom_art_hash` in DO UPDATE so rescans preserve user cover art.
            conn.execute(
                "INSERT INTO folders (uri_or_path, name, kind)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(uri_or_path) DO UPDATE SET name = excluded.name, kind = excluded.kind",
                params![uri_or_path, name, kind.as_str()],
            )
            .map_err(|e| e.to_string())?;

            conn.query_row(
                "SELECT id, uri_or_path, name, kind, last_scanned_at, custom_art_hash FROM folders WHERE uri_or_path = ?1",
                params![uri_or_path],
                |row| {
                    let kind_raw: String = row.get(3)?;
                    Ok(FolderRecord {
                        id: row.get(0)?,
                        uri_or_path: row.get(1)?,
                        name: row.get(2)?,
                        kind: FolderKind::from_str(&kind_raw),
                        last_scanned_at: row.get(4)?,
                        custom_art_hash: row.get(5)?,
                    })
                },
            )
            .map_err(|e| e.to_string())?
        };

        // Mutex guard is already dropped above to avoid deadlocking on `reclassify_folder_tracks`.
        self.reclassify_folder_tracks(folder.id, kind)?;
        Ok(folder)
    }

    /// Updates `tracks.media_type` for any unpinned track in `folder_id` whose current
    /// classification differs from `classify_media_type(file_name, folder_kind)`, resetting
    /// `metadata_version = 0` on affected rows.
    ///
    /// Tracks with `media_type_override IS NOT NULL` are skipped. Rebuilds the FTS5 index
    /// if at least one track changed; returns the count of updated rows.
    pub fn reclassify_folder_tracks(
        &self,
        folder_id: i64,
        folder_kind: FolderKind,
    ) -> Result<usize, String> {
        let updates: Vec<(i64, &'static str)> = {
            let mut conn = self.conn.lock().unwrap();
            let rows: Vec<(i64, String, String)> = {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, file_name, media_type FROM tracks
                         WHERE folder_id = ?1 AND media_type_override IS NULL",
                    )
                    .map_err(|e| e.to_string())?;
                let mapped = stmt
                    .query_map(params![folder_id], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                    })
                    .map_err(|e| e.to_string())?;
                mapped.collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            };

            let pending: Vec<(i64, &'static str)> = rows
                .into_iter()
                .filter_map(|(id, file_name, mt_raw)| {
                    let expected = classify_media_type(&file_name, folder_kind);
                    (parse_media_type(&mt_raw) != expected)
                        .then_some((id, media_type_str(expected)))
                })
                .collect();

            if !pending.is_empty() {
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                {
                    let mut upd = tx
                        .prepare(
                            "UPDATE tracks SET media_type = ?1, metadata_version = 0 WHERE id = ?2",
                        )
                        .map_err(|e| e.to_string())?;
                    for &(id, mt_str) in &pending {
                        upd.execute(params![mt_str, id]).map_err(|e| e.to_string())?;
                    }
                }
                tx.commit().map_err(|e| e.to_string())?;
            }

            pending
        };

        let updated = updates.len();
        if updated > 0 {
            self.rebuild_search_index()?;
        }
        Ok(updated)
    }

    /// Changes a folder's `FolderKind`, resets `metadata_version = 0` on all unpinned rows
    /// so the next scan re-evaluates multi-signal detection, reclassifies its unpinned tracks
    /// (and FTS5 index), and returns the updated `FolderRecord`. Errors if `folder_id` does not exist.
    pub fn set_folder_kind(
        &self,
        folder_id: i64,
        kind: FolderKind,
    ) -> Result<FolderRecord, String> {
        let changed = {
            let conn = self.conn.lock().unwrap();
            let updated = conn
                .execute(
                    "UPDATE folders SET kind = ?1 WHERE id = ?2",
                    params![kind.as_str(), folder_id],
                )
                .map_err(|e| e.to_string())?;
            if updated > 0 {
                conn.execute(
                    "UPDATE tracks SET metadata_version = 0
                     WHERE folder_id = ?1 AND media_type_override IS NULL",
                    params![folder_id],
                )
                .map_err(|e| e.to_string())?;
            }
            updated
        };
        if changed == 0 {
            return Err(format!("Folder {folder_id} not found"));
        }
        self.reclassify_folder_tracks(folder_id, kind)?;
        self.get_folder(folder_id)?
            .ok_or_else(|| format!("Folder {folder_id} not found"))
    }

    /// Manually overrides a track's classification (`music` or `audiobook`), pinning
    /// `media_type_override` so folder reclassification and rescans preserve the choice.
    pub fn set_track_media_type(
        &self,
        track_id: i64,
        media_type: MediaType,
    ) -> Result<TrackRecord, String> {
        let mt = media_type_str(media_type);
        let changed = {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE tracks SET media_type = ?1, media_type_override = ?1 WHERE id = ?2",
                params![mt, track_id],
            )
            .map_err(|e| e.to_string())?
        };
        if changed == 0 {
            return Err(format!("Track {track_id} not found"));
        }
        self.rebuild_search_index()?;
        self.get_track(track_id)?
            .ok_or_else(|| format!("Track {track_id} not found"))
    }

    pub fn list_folders(&self) -> Result<Vec<FolderRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT id, uri_or_path, name, kind, last_scanned_at, custom_art_hash FROM folders ORDER BY kind, name COLLATE NOCASE")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let kind_raw: String = row.get(3)?;
                Ok(FolderRecord {
                    id: row.get(0)?,
                    uri_or_path: row.get(1)?,
                    name: row.get(2)?,
                    kind: FolderKind::from_str(&kind_raw),
                    last_scanned_at: row.get(4)?,
                    custom_art_hash: row.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_folder(&self, folder_id: i64) -> Result<Option<FolderRecord>, String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, uri_or_path, name, kind, last_scanned_at, custom_art_hash FROM folders WHERE id = ?1",
            params![folder_id],
            |row| {
                let kind_raw: String = row.get(3)?;
                Ok(FolderRecord {
                    id: row.get(0)?,
                    uri_or_path: row.get(1)?,
                    name: row.get(2)?,
                    kind: FolderKind::from_str(&kind_raw),
                    last_scanned_at: row.get(4)?,
                    custom_art_hash: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Sets or clears (`None`) the custom cover art hash stored on a watched folder.
    /// Errors if `folder_id` does not exist.
    pub fn set_folder_custom_art(
        &self,
        folder_id: i64,
        art_hash: Option<&str>,
    ) -> Result<FolderRecord, String> {
        let changed = {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE folders SET custom_art_hash = ?1 WHERE id = ?2",
                params![art_hash, folder_id],
            )
            .map_err(|e| e.to_string())?
        };
        if changed == 0 {
            return Err(format!("Folder {folder_id} not found"));
        }
        self.get_folder(folder_id)?
            .ok_or_else(|| format!("Folder {folder_id} not found"))
    }

    /// Deletes a folder and relies on `ON DELETE CASCADE` to remove its tracks, chapters,
    /// audiobook progress, bookmarks, favorites, playlist entries, and `spotify_imports` rows,
    /// then rebuilds the FTS5 index.
    pub fn remove_folder(&self, folder_id: i64) -> Result<(), String> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])
                .map_err(|e| e.to_string())?;
        }
        self.rebuild_search_index()
    }

    pub fn touch_folder_scanned(&self, folder_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE folders SET last_scanned_at = ?1 WHERE id = ?2",
            params![unix_now_secs(), folder_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_folder_file_fingerprints(
        &self,
        folder_id: i64,
    ) -> Result<HashMap<String, FileFingerprint>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT uri, mtime, size_bytes, lrc_uri, scanned_folder_kind,
                        media_type_override, metadata_version
                 FROM tracks WHERE folder_id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![folder_id], |row| {
                let override_raw: Option<String> = row.get(5)?;
                Ok((
                    row.get::<_, String>(0)?,
                    (
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?.max(0) as u64,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        override_raw.as_deref().map(parse_media_type),
                        row.get::<_, i64>(6)? as i32,
                    ),
                ))
            })
            .map_err(|e| e.to_string())?;

        let mut map = HashMap::new();
        for item in rows {
            let (uri, fp) = item.map_err(|e| e.to_string())?;
            map.insert(uri, fp);
        }
        Ok(map)
    }

    /// Upserts a track keyed by `uri` and atomically replaces all of its `chapters` rows
    /// inside a single transaction. Preserves `tracks.id` and any manual `media_type_override`.
    /// Returns the track's row ID.
    pub fn upsert_track_with_chapters(
        &self,
        input: &NewTrackInput,
        chapters: &[NewChapterInput],
    ) -> Result<i64, String> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        tx.execute(
            "INSERT INTO tracks (
                folder_id, uri, file_name, media_type, title, artist, album_artist,
                album, track_no, disc_no, duration_ms, art_hash, mtime, size_bytes, lrc_uri,
                series, series_index, subtitle, parent_dir, scanned_folder_kind, metadata_version
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
            ON CONFLICT(uri) DO UPDATE SET
                folder_id = excluded.folder_id,
                file_name = excluded.file_name,
                media_type = COALESCE(tracks.media_type_override, excluded.media_type),
                title = excluded.title,
                artist = excluded.artist,
                album_artist = excluded.album_artist,
                album = excluded.album,
                track_no = excluded.track_no,
                disc_no = excluded.disc_no,
                duration_ms = excluded.duration_ms,
                art_hash = excluded.art_hash,
                mtime = excluded.mtime,
                size_bytes = excluded.size_bytes,
                lrc_uri = excluded.lrc_uri,
                series = excluded.series,
                series_index = excluded.series_index,
                subtitle = excluded.subtitle,
                parent_dir = excluded.parent_dir,
                scanned_folder_kind = excluded.scanned_folder_kind,
                metadata_version = excluded.metadata_version",
            params![
                input.folder_id,
                input.uri,
                input.file_name,
                media_type_str(input.media_type),
                input.title,
                input.artist,
                input.album_artist,
                input.album,
                input.track_no.map(|v| v as i64),
                input.disc_no.map(|v| v as i64),
                input.duration_ms as i64,
                input.art_hash,
                input.mtime,
                input.size_bytes as i64,
                input.lrc_uri,
                input.series,
                input.series_index,
                input.subtitle,
                input.parent_dir,
                input.scanned_folder_kind.as_str(),
                input.metadata_version as i64,
            ],
        )
        .map_err(|e| e.to_string())?;

        let track_id: i64 = tx
            .query_row(
                "SELECT id FROM tracks WHERE uri = ?1",
                params![input.uri],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;

        tx.execute("DELETE FROM chapters WHERE track_id = ?1", params![track_id])
            .map_err(|e| e.to_string())?;

        if !chapters.is_empty() {
            let mut ch_stmt = tx
                .prepare(
                    "INSERT INTO chapters (track_id, chapter_index, title, start_ms, end_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|e| e.to_string())?;
            for ch in chapters {
                ch_stmt
                    .execute(params![
                        track_id,
                        ch.index as i64,
                        ch.title,
                        ch.start_ms as i64,
                        ch.end_ms as i64
                    ])
                    .map_err(|e| e.to_string())?;
            }
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(track_id)
    }

    pub fn delete_missing_folder_tracks(
        &self,
        folder_id: i64,
        active_uris: &HashSet<String>,
    ) -> Result<usize, String> {
        let mut conn = self.conn.lock().unwrap();
        let existing: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare("SELECT id, uri FROM tracks WHERE folder_id = ?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };

        let to_delete: Vec<i64> = existing
            .into_iter()
            .filter_map(|(id, uri)| (!active_uris.contains(&uri)).then_some(id))
            .collect();

        if to_delete.is_empty() {
            return Ok(0);
        }

        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut del_stmt = tx
            .prepare("DELETE FROM tracks WHERE id = ?1")
            .map_err(|e| e.to_string())?;
        for id in &to_delete {
            del_stmt.execute(params![id]).map_err(|e| e.to_string())?;
        }
        drop(del_stmt);
        tx.commit().map_err(|e| e.to_string())?;
        Ok(to_delete.len())
    }

    pub fn list_tracks(&self, media_type: Option<MediaType>) -> Result<Vec<TrackRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let sql = match media_type {
            Some(_) => format!(
                "{TRACK_SELECT_SQL} WHERE t.media_type = ?1 ORDER BY t.album COLLATE NOCASE, COALESCE(t.disc_no, 1), COALESCE(t.track_no, 9999), t.title COLLATE NOCASE"
            ),
            None => format!(
                "{TRACK_SELECT_SQL} ORDER BY t.media_type, t.album COLLATE NOCASE, COALESCE(t.disc_no, 1), COALESCE(t.track_no, 9999), t.title COLLATE NOCASE"
            ),
        };
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = if let Some(mt) = media_type {
            stmt.query_map(params![media_type_str(mt)], row_to_track)
        } else {
            stmt.query_map([], row_to_track)
        }
        .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_track(&self, track_id: i64) -> Result<Option<TrackRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let sql = format!("{TRACK_SELECT_SQL} WHERE t.id = ?1");
        conn.query_row(&sql, params![track_id], row_to_track)
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn get_track_by_uri(&self, uri: &str) -> Result<Option<TrackRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let sql = format!("{TRACK_SELECT_SQL} WHERE t.uri = ?1");
        conn.query_row(&sql, params![uri], row_to_track)
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn get_chapters(&self, track_id: i64) -> Result<Vec<ChapterRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, track_id, chapter_index, title, start_ms, end_ms
                 FROM chapters WHERE track_id = ?1 ORDER BY chapter_index ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![track_id], |row| {
                Ok(ChapterRecord {
                    id: row.get(0)?,
                    track_id: row.get(1)?,
                    index: row.get::<_, i64>(2)?.max(0) as u32,
                    title: row.get(3)?,
                    start_ms: row.get::<_, i64>(4)?.max(0) as u64,
                    end_ms: row.get::<_, i64>(5)?.max(0) as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn list_artists(&self) -> Result<Vec<ArtistSummary>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT artist, COUNT(*) AS track_count, COUNT(DISTINCT album) AS album_count, MAX(art_hash) AS art_hash
                 FROM tracks
                 WHERE media_type = 'music'
                 GROUP BY artist
                 ORDER BY artist COLLATE NOCASE ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ArtistSummary {
                    name: row.get(0)?,
                    track_count: row.get::<_, i64>(1)?.max(0) as u32,
                    album_count: row.get::<_, i64>(2)?.max(0) as u32,
                    art_hash: row.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn list_albums(&self) -> Result<Vec<AlbumSummary>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT album, album_artist, COUNT(*) AS track_count, COALESCE(SUM(duration_ms), 0) AS total_ms, MAX(art_hash) AS art_hash
                 FROM tracks
                 WHERE media_type = 'music'
                 GROUP BY album, album_artist
                 ORDER BY album COLLATE NOCASE ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AlbumSummary {
                    album: row.get(0)?,
                    album_artist: row.get(1)?,
                    track_count: row.get::<_, i64>(2)?.max(0) as u32,
                    total_duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                    art_hash: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Updates `tracks.last_played_at` to the current Unix epoch second for recently played views.
    pub fn mark_track_played(&self, track_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE tracks SET last_played_at = ?1 WHERE id = ?2",
            params![unix_now_secs(), track_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_recently_played(&self, limit: usize) -> Result<Vec<TrackRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT t.id, t.folder_id, t.uri, t.file_name, t.media_type, t.title, t.artist,
                        t.album_artist, t.album, t.track_no, t.disc_no, t.duration_ms, t.art_hash,
                        t.mtime, t.size_bytes, t.lrc_uri, t.series, t.series_index, t.subtitle,
                        t.parent_dir, t.media_type_override, t.metadata_version,
                        (SELECT COUNT(*) FROM chapters c WHERE c.track_id = t.id) AS chapter_count
                 FROM tracks t
                 WHERE t.media_type = 'music' AND t.last_played_at IS NOT NULL
                 ORDER BY t.last_played_at DESC, t.id DESC
                 LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], row_to_track)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Upserts resume position (`position_ms` in ms), 0-based `chapter_index`, and
    /// `playback_speed` (clamped to `[0.5, 3.0]`) for an audiobook.
    pub fn save_audiobook_progress(
        &self,
        track_id: i64,
        position_ms: u64,
        chapter_index: u32,
        playback_speed: f32,
    ) -> Result<AudiobookProgress, String> {
        let now = unix_now_secs();
        let clamped_speed = playback_speed.clamp(0.5, 3.0);
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO audiobook_progress (track_id, position_ms, chapter_index, playback_speed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(track_id) DO UPDATE SET
                position_ms = excluded.position_ms,
                chapter_index = excluded.chapter_index,
                playback_speed = excluded.playback_speed,
                updated_at = excluded.updated_at",
            params![
                track_id,
                position_ms as i64,
                chapter_index as i64,
                clamped_speed as f64,
                now
            ],
        )
        .map_err(|e| e.to_string())?;

        Ok(AudiobookProgress {
            track_id,
            position_ms,
            chapter_index,
            playback_speed: clamped_speed,
            updated_at: now,
        })
    }

    pub fn get_audiobook_progress(
        &self,
        track_id: i64,
    ) -> Result<Option<AudiobookProgress>, String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT track_id, position_ms, chapter_index, playback_speed, updated_at
             FROM audiobook_progress WHERE track_id = ?1",
            params![track_id],
            |row| {
                Ok(AudiobookProgress {
                    track_id: row.get(0)?,
                    position_ms: row.get::<_, i64>(1)?.max(0) as u64,
                    chapter_index: row.get::<_, i64>(2)?.max(0) as u32,
                    playback_speed: row.get::<_, f64>(3)? as f32,
                    updated_at: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn list_recent_audiobooks(&self, limit: usize) -> Result<Vec<RecentAudiobook>, String> {
        let conn = self.conn.lock().unwrap();
        let sql = "
            SELECT t.id, t.folder_id, t.uri, t.file_name, t.media_type, t.title, t.artist,
                   t.album_artist, t.album, t.track_no, t.disc_no, t.duration_ms, t.art_hash,
                   t.mtime, t.size_bytes, t.lrc_uri, t.series, t.series_index, t.subtitle,
                   t.parent_dir, t.media_type_override, t.metadata_version,
                   (SELECT COUNT(*) FROM chapters c WHERE c.track_id = t.id) AS chapter_count,
                   p.position_ms, p.chapter_index, p.playback_speed, p.updated_at
            FROM audiobook_progress p
            JOIN tracks t ON t.id = p.track_id
            WHERE t.media_type = 'audiobook'
            ORDER BY p.updated_at DESC
            LIMIT ?1
        ";
        let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let track = row_to_track(row)?;
                let progress = AudiobookProgress {
                    track_id: track.id,
                    position_ms: row.get::<_, i64>("position_ms")?.max(0) as u64,
                    chapter_index: row.get::<_, i64>("chapter_index")?.max(0) as u32,
                    playback_speed: row.get::<_, f64>("playback_speed")? as f32,
                    updated_at: row.get("updated_at")?,
                };
                Ok(RecentAudiobook { track, progress })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn add_bookmark(
        &self,
        track_id: i64,
        position_ms: u64,
        note: &str,
    ) -> Result<BookmarkRecord, String> {
        let now = unix_now_secs();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO bookmarks (track_id, position_ms, note, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![track_id, position_ms as i64, note.trim(), now],
        )
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        Ok(BookmarkRecord {
            id,
            track_id,
            position_ms,
            note: note.trim().to_string(),
            created_at: now,
        })
    }

    pub fn list_bookmarks(&self, track_id: i64) -> Result<Vec<BookmarkRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, track_id, position_ms, note, created_at
                 FROM bookmarks WHERE track_id = ?1 ORDER BY position_ms ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![track_id], |row| {
                Ok(BookmarkRecord {
                    id: row.get(0)?,
                    track_id: row.get(1)?,
                    position_ms: row.get::<_, i64>(2)?.max(0) as u64,
                    note: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn delete_bookmark(&self, bookmark_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM bookmarks WHERE id = ?1", params![bookmark_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Rebuilds the entire `search_fts` virtual table from `tracks` inside a single transaction.
    ///
    /// Indexes four entity types: `song`, `audiobook`, `artist` (music only), and `album`
    /// (music only, using `album\talbum_artist` as the composite `entity_id`).
    pub fn rebuild_search_index(&self) -> Result<(), String> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM search_fts", [])
            .map_err(|e| e.to_string())?;

        // Songs & Audiobooks
        tx.execute(
            "INSERT INTO search_fts (entity_type, entity_id, title, subtitle, album)
             SELECT CASE WHEN media_type = 'audiobook' THEN 'audiobook' ELSE 'song' END,
                    CAST(id AS TEXT),
                    title,
                    artist,
                    TRIM(COALESCE(series, '') || ' ' || COALESCE(subtitle, '') || ' ' || album)
             FROM tracks",
            [],
        )
        .map_err(|e| e.to_string())?;

        // Artists (music)
        tx.execute(
            "INSERT INTO search_fts (entity_type, entity_id, title, subtitle, album)
             SELECT 'artist',
                    artist,
                    artist,
                    'Artist',
                    ''
             FROM tracks
             WHERE media_type = 'music'
             GROUP BY artist",
            [],
        )
        .map_err(|e| e.to_string())?;

        // Albums (music)
        tx.execute(
            "INSERT INTO search_fts (entity_type, entity_id, title, subtitle, album)
             SELECT 'album',
                    album || char(9) || album_artist,
                    album,
                    album_artist,
                    album
             FROM tracks
             WHERE media_type = 'music'
             GROUP BY album, album_artist",
            [],
        )
        .map_err(|e| e.to_string())?;

        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Executes a grouped FTS5 prefix search across songs, audiobooks, artists, and albums.
    ///
    /// Anti-starvation strategy:
    /// 1. Queries 1 global top hit ordered by `bm25(search_fts) ASC` to anchor `top_result`.
    /// 2. Runs a separate BM25-ranked query per entity type (`song`: 25, `audiobook`: 15,
    ///    `artist`: 12, `album`: 12 candidates) before hydrating and capping results to
    ///    10 songs, 6 audiobooks, 5 artists, and 6 albums. This prevents large song matches
    ///    from starving artists, albums, or audiobooks out of the top-N window.
    ///
    /// Returns an empty `GroupedSearchResults` if `query` yields no alphanumeric tokens.
    pub fn search_grouped(&self, query: &str) -> Result<GroupedSearchResults, String> {
        let started = Instant::now();
        let Some(fts_query) = build_fts_prefix_query(query) else {
            return Ok(GroupedSearchResults::default());
        };

        let conn = self.conn.lock().unwrap();
        // Phase 1: global best match determines `top_result` regardless of entity type.
        let mut global_stmt = conn
            .prepare(
                "SELECT entity_type, entity_id
                 FROM search_fts
                 WHERE search_fts MATCH ?1
                 ORDER BY bm25(search_fts) ASC
                 LIMIT 1",
            )
            .map_err(|e| e.to_string())?;
        let top_global: Option<(String, String)> = global_stmt
            .query_row(params![fts_query], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(|e| e.to_string())?;

        // Phase 2: per-group candidate fetch prevents high-count song libraries from crowding
        // out matching artists, albums, or audiobooks; headroom above display caps handles
        // duplicates and stale rows.
        let mut group_stmt = conn
            .prepare(
                "SELECT entity_type, entity_id
                 FROM search_fts
                 WHERE search_fts MATCH ?1 AND entity_type = ?2
                 ORDER BY bm25(search_fts) ASC
                 LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;

        let mut matches: Vec<(String, String)> = Vec::with_capacity(65);
        if let Some(top) = top_global {
            matches.push(top);
        }
        for (entity_type, limit) in [("song", 25i64), ("audiobook", 15i64), ("artist", 12i64), ("album", 12i64)] {
            let group_rows: Vec<(String, String)> = group_stmt
                .query_map(params![fts_query, entity_type, limit], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            matches.extend(group_rows);
        }

        let mut results = GroupedSearchResults::default();
        let mut seen_artists = HashSet::new();
        let mut seen_albums = HashSet::new();
        let mut seen_songs = HashSet::new();
        let mut seen_books = HashSet::new();

        let track_sql = format!("{TRACK_SELECT_SQL} WHERE t.id = ?1");
        let mut track_stmt = conn.prepare(&track_sql).map_err(|e| e.to_string())?;
        let mut artist_stmt = conn
            .prepare(
                "SELECT artist, COUNT(*) AS tc, COUNT(DISTINCT album) AS ac, MAX(art_hash)
                 FROM tracks WHERE media_type = 'music' AND artist = ?1 GROUP BY artist",
            )
            .map_err(|e| e.to_string())?;
        let mut album_stmt = conn
            .prepare(
                "SELECT album, album_artist, COUNT(*) AS tc, COALESCE(SUM(duration_ms), 0), MAX(art_hash)
                 FROM tracks WHERE media_type = 'music' AND album = ?1 AND album_artist = ?2
                 GROUP BY album, album_artist",
            )
            .map_err(|e| e.to_string())?;

        for (entity_type, entity_id) in matches {
            match entity_type.as_str() {
                "song" => {
                    if results.songs.len() >= 10 {
                        continue;
                    }
                    if let Ok(id) = entity_id.parse::<i64>() {
                        if seen_songs.insert(id) {
                            if let Some(track) = track_stmt
                                .query_row(params![id], row_to_track)
                                .optional()
                                .map_err(|e| e.to_string())?
                            {
                                if results.top_result.is_none() {
                                    results.top_result = Some(TopSearchResult::Song {
                                        track: track.clone(),
                                    });
                                }
                                results.songs.push(track);
                            }
                        }
                    }
                }
                "audiobook" => {
                    if results.audiobooks.len() >= 6 {
                        continue;
                    }
                    if let Ok(id) = entity_id.parse::<i64>() {
                        if seen_books.insert(id) {
                            if let Some(track) = track_stmt
                                .query_row(params![id], row_to_track)
                                .optional()
                                .map_err(|e| e.to_string())?
                            {
                                if results.top_result.is_none() {
                                    results.top_result = Some(TopSearchResult::Audiobook {
                                        track: track.clone(),
                                    });
                                }
                                results.audiobooks.push(track);
                            }
                        }
                    }
                }
                "artist" => {
                    if results.artists.len() >= 5 {
                        continue;
                    }
                    if seen_artists.insert(entity_id.clone()) {
                        if let Some(artist) = artist_stmt
                            .query_row(params![entity_id], |row| {
                                Ok(ArtistSummary {
                                    name: row.get(0)?,
                                    track_count: row.get::<_, i64>(1)?.max(0) as u32,
                                    album_count: row.get::<_, i64>(2)?.max(0) as u32,
                                    art_hash: row.get(3)?,
                                })
                            })
                            .optional()
                            .map_err(|e| e.to_string())?
                        {
                            if results.top_result.is_none() {
                                results.top_result = Some(TopSearchResult::Artist {
                                    artist: artist.clone(),
                                });
                            }
                            results.artists.push(artist);
                        }
                    }
                }
                "album" => {
                    if results.albums.len() >= 6 {
                        continue;
                    }
                    if seen_albums.insert(entity_id.clone()) {
                        if let Some((album_name, album_artist)) = entity_id.split_once('\t') {
                            if let Some(album) = album_stmt
                                .query_row(params![album_name, album_artist], |row| {
                                    Ok(AlbumSummary {
                                        album: row.get(0)?,
                                        album_artist: row.get(1)?,
                                        track_count: row.get::<_, i64>(2)?.max(0) as u32,
                                        total_duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                                        art_hash: row.get(4)?,
                                    })
                                })
                                .optional()
                                .map_err(|e| e.to_string())?
                            {
                                if results.top_result.is_none() {
                                    results.top_result = Some(TopSearchResult::Album {
                                        album: album.clone(),
                                    });
                                }
                                results.albums.push(album);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        results.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        Ok(results)
    }

    /// Atomically replaces the entire persisted queue (`queue_meta` row and all `queue_items`
    /// sections: `history`, `user_queue`, `context_queue`, `original_order`).
    ///
    /// Use this when queue membership, order, shuffle, or repeat mode changes. For periodic
    /// playback position ticks alone, prefer `update_queue_position`.
    pub fn save_queue_state(&self, state: &PersistedQueueState) -> Result<(), String> {
        let now = unix_now_secs();
        let current_json = state
            .current_track
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;

        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        tx.execute(
            "INSERT INTO queue_meta (id, current_track_json, current_position_ms, shuffle_enabled, repeat_mode, context_label, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                current_track_json = excluded.current_track_json,
                current_position_ms = excluded.current_position_ms,
                shuffle_enabled = excluded.shuffle_enabled,
                repeat_mode = excluded.repeat_mode,
                context_label = excluded.context_label,
                updated_at = excluded.updated_at",
            params![
                current_json,
                state.current_position_ms as i64,
                if state.shuffle_enabled { 1i64 } else { 0i64 },
                state.repeat_mode,
                state.context_label,
                now
            ],
        )
        .map_err(|e| e.to_string())?;

        tx.execute("DELETE FROM queue_items", [])
            .map_err(|e| e.to_string())?;

        {
            let mut stmt = tx
                .prepare("INSERT INTO queue_items (section, position, track_json) VALUES (?1, ?2, ?3)")
                .map_err(|e| e.to_string())?;

            let sections: [(&str, &[AudioTrackItem]); 4] = [
                ("history", &state.history),
                ("user_queue", &state.user_queue),
                ("context_queue", &state.context_queue),
                ("original_order", &state.original_order),
            ];
            for (section, items) in sections {
                for (pos, item) in items.iter().enumerate() {
                    let json = serde_json::to_string(item).map_err(|e| e.to_string())?;
                    stmt.execute(params![section, pos as i64, json])
                        .map_err(|e| e.to_string())?;
                }
            }
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Lightweight partial update that writes only `current_position_ms` (ms) and `updated_at`
    /// on `queue_meta (id = 1)`, leaving `queue_items`, shuffle, repeat, and context untouched.
    pub fn update_queue_position(&self, position_ms: u64) -> Result<(), String> {
        let now = unix_now_secs();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE queue_meta SET current_position_ms = ?1, updated_at = ?2 WHERE id = 1",
            params![position_ms as i64, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Loads the persisted queue snapshot if `queue_meta (id = 1)` exists.
    ///
    /// Corrupt or unparseable JSON items are skipped individually so one bad row does not
    /// break queue restoration on startup.
    pub fn load_queue_state(&self) -> Result<Option<PersistedQueueState>, String> {
        let conn = self.conn.lock().unwrap();
        let meta = conn
            .query_row(
                "SELECT current_track_json, current_position_ms, shuffle_enabled, repeat_mode, context_label
                 FROM queue_meta WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, i64>(1)?.max(0) as u64,
                        row.get::<_, i64>(2)? != 0,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some((current_json, current_position_ms, shuffle_enabled, repeat_mode, context_label)) =
            meta
        else {
            return Ok(None);
        };

        let current_track = current_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<AudioTrackItem>(s).ok());

        let mut stmt = conn
            .prepare("SELECT section, track_json FROM queue_items ORDER BY section, position ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut state = PersistedQueueState {
            current_track,
            current_position_ms,
            shuffle_enabled,
            repeat_mode,
            context_label,
            ..Default::default()
        };

        for row in rows {
            let (section, json) = row.map_err(|e| e.to_string())?;
            let Ok(item) = serde_json::from_str::<AudioTrackItem>(&json) else {
                continue;
            };
            match section.as_str() {
                "history" => state.history.push(item),
                "user_queue" => state.user_queue.push(item),
                "context_queue" => state.context_queue.push(item),
                "original_order" => state.original_order.push(item),
                _ => {}
            }
        }

        Ok(Some(state))
    }

    /// Saves global EQ, preset name, crossfade duration (`0..=12_000` ms), and music playback
    /// speed (`0.5..=3.0`) to singleton row `audio_settings (id = 1)`.
    pub fn save_audio_settings(&self, settings: &PersistedAudioSettings) -> Result<(), String> {
        let now = unix_now_secs();
        let bands_json = serde_json::to_string(&settings.eq.bands_db).map_err(|e| e.to_string())?;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO audio_settings (
                id, eq_enabled, eq_preamp_db, eq_bands_json, active_eq_preset, crossfade_ms, music_speed, updated_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                eq_enabled = excluded.eq_enabled,
                eq_preamp_db = excluded.eq_preamp_db,
                eq_bands_json = excluded.eq_bands_json,
                active_eq_preset = excluded.active_eq_preset,
                crossfade_ms = excluded.crossfade_ms,
                music_speed = excluded.music_speed,
                updated_at = excluded.updated_at",
            params![
                if settings.eq.enabled { 1i64 } else { 0i64 },
                settings.eq.preamp_db.clamp(-12.0, 12.0) as f64,
                bands_json,
                settings.active_eq_preset,
                settings.crossfade_ms.min(12_000) as i64,
                settings.music_speed.clamp(0.5, 3.0) as f64,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Loads persisted audio settings from `audio_settings (id = 1)`, clamping EQ gains to
    /// `[-12.0, 12.0]` dB, crossfade to `[0, 12_000]` ms, and speed to `[0.5, 3.0]`.
    pub fn load_audio_settings(&self) -> Result<Option<PersistedAudioSettings>, String> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT eq_enabled, eq_preamp_db, eq_bands_json, active_eq_preset, crossfade_ms, music_speed
                 FROM audio_settings WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? != 0,
                        row.get::<_, f64>(1)? as f32,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, i64>(4)?.clamp(0, 12_000) as u32,
                        row.get::<_, f64>(5)? as f32,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some((enabled, preamp_db, bands_json, active_eq_preset, crossfade_ms, music_speed)) =
            row
        else {
            return Ok(None);
        };

        let bands_db: [f32; 10] = serde_json::from_str(&bands_json).unwrap_or([0.0; 10]);
        Ok(Some(PersistedAudioSettings {
            eq: EqConfig {
                enabled,
                preamp_db: preamp_db.clamp(-12.0, 12.0),
                bands_db: bands_db.map(|g| g.clamp(-12.0, 12.0)),
            },
            active_eq_preset,
            crossfade_ms,
            music_speed: music_speed.clamp(0.5, 3.0),
        }))
    }

    pub fn list_eq_presets(&self) -> Result<Vec<EqPreset>, String> {
        let mut presets = builtin_eq_presets();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT name, preamp_db, bands_json FROM eq_presets ORDER BY name COLLATE NOCASE ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let name: String = row.get(0)?;
                let preamp_db = row.get::<_, f64>(1)? as f32;
                let bands_json: String = row.get(2)?;
                let bands_db: [f32; 10] = serde_json::from_str(&bands_json).unwrap_or([0.0; 10]);
                Ok(EqPreset {
                    name,
                    preamp_db: preamp_db.clamp(-12.0, 12.0),
                    bands_db: bands_db.map(|g| g.clamp(-12.0, 12.0)),
                    is_builtin: false,
                })
            })
            .map_err(|e| e.to_string())?;

        for r in rows {
            presets.push(r.map_err(|e| e.to_string())?);
        }
        Ok(presets)
    }

    /// Creates or updates a user-defined EQ preset and returns the refreshed preset list.
    ///
    /// Rejects empty names and case-insensitive collisions with built-in preset names; clamps
    /// `preamp_db` and all 10 band gains to `[-12.0, 12.0]` dB.
    pub fn save_eq_preset(
        &self,
        name: &str,
        preamp_db: f32,
        bands_db: [f32; 10],
    ) -> Result<Vec<EqPreset>, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Preset name cannot be empty".to_string());
        }
        if builtin_eq_presets()
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(clean))
        {
            return Err(format!("\"{clean}\" is a built-in preset name; choose another name"));
        }
        let clamped_bands = bands_db.map(|g| g.clamp(-12.0, 12.0));
        let bands_json = serde_json::to_string(&clamped_bands).map_err(|e| e.to_string())?;
        let now = unix_now_secs();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO eq_presets (name, preamp_db, bands_json, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(name) DO UPDATE SET
                    preamp_db = excluded.preamp_db,
                    bands_json = excluded.bands_json",
                params![clean, preamp_db.clamp(-12.0, 12.0) as f64, bands_json, now],
            )
            .map_err(|e| e.to_string())?;
        }
        self.list_eq_presets()
    }

    pub fn delete_eq_preset(&self, name: &str) -> Result<Vec<EqPreset>, String> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("DELETE FROM eq_presets WHERE name = ?1", params![name.trim()])
                .map_err(|e| e.to_string())?;
        }
        self.list_eq_presets()
    }

    pub fn get_cached_lyrics(&self, track_uri: &str) -> Result<Option<CachedLyricsRecord>, String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT track_uri, source, synced_lrc, plain_lyrics, instrumental, offset_ms, fetched_at
             FROM lyrics_cache WHERE track_uri = ?1",
            params![track_uri],
            |row| {
                Ok(CachedLyricsRecord {
                    track_uri: row.get(0)?,
                    source: row.get(1)?,
                    synced_lrc: row.get(2)?,
                    plain_lyrics: row.get(3)?,
                    instrumental: row.get::<_, i64>(4)? != 0,
                    offset_ms: row.get(5)?,
                    fetched_at: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn save_cached_lyrics(&self, record: &CachedLyricsRecord) -> Result<(), String> {
        let fetched_at = if record.fetched_at > 0 {
            record.fetched_at
        } else {
            unix_now_secs()
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO lyrics_cache (
                track_uri, source, synced_lrc, plain_lyrics, instrumental, offset_ms, fetched_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(track_uri) DO UPDATE SET
                source = excluded.source,
                synced_lrc = excluded.synced_lrc,
                plain_lyrics = excluded.plain_lyrics,
                instrumental = excluded.instrumental,
                offset_ms = excluded.offset_ms,
                fetched_at = excluded.fetched_at",
            params![
                record.track_uri,
                record.source,
                record.synced_lrc,
                record.plain_lyrics,
                if record.instrumental { 1i64 } else { 0i64 },
                record.offset_ms,
                fetched_at
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn delete_cached_lyrics(&self, track_uri: &str) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM lyrics_cache WHERE track_uri = ?1",
            params![track_uri],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Loads `importer_settings (id = 1)` (or defaults if unset), decrypting
    /// `spotify_client_secret` via `secret_store`.
    ///
    /// On Windows, if a non-empty secret lacks the `dpapi:` prefix (legacy plaintext row),
    /// it is best-effort re-encrypted in place before returning plaintext to the caller.
    pub fn get_importer_settings(&self) -> Result<ImporterSettings, String> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT download_root, audio_format, spotify_client_id, spotify_client_secret
                 FROM importer_settings WHERE id = 1",
                [],
                |row| {
                    Ok(ImporterSettings {
                        download_root: row.get(0)?,
                        audio_format: row.get(1)?,
                        spotify_client_id: row.get(2)?,
                        spotify_client_secret: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let mut settings = row.unwrap_or_default();
        let stored_secret = settings.spotify_client_secret.clone();
        if !stored_secret.is_empty() {
            let decrypted = secret_store::unprotect(&stored_secret)?;
            // Migrate legacy plaintext rows to DPAPI ciphertext transparently on Windows.
            #[cfg(target_os = "windows")]
            if !secret_store::is_encrypted(&stored_secret) {
                if let Ok(encrypted) = secret_store::protect(&decrypted) {
                    let _ = conn.execute(
                        "UPDATE importer_settings SET spotify_client_secret = ?1 WHERE id = 1",
                        params![encrypted],
                    );
                }
            }
            settings.spotify_client_secret = decrypted;
        }
        Ok(settings)
    }

    /// Validates, normalizes, and persists `importer_settings (id = 1)`.
    ///
    /// Accepts `mp3`, `m4a`, `flac`, or `ogg` (blank defaults to `mp3`). Requires both Spotify
    /// credentials to be provided together or both left blank, validates both via
    /// `validate_spotify_credential`, and encrypts `spotify_client_secret` via `secret_store`
    /// before writing to SQLite. Returns the normalized settings with plaintext secret.
    pub fn save_importer_settings(
        &self,
        settings: &ImporterSettings,
    ) -> Result<ImporterSettings, String> {
        let format = settings.audio_format.trim().to_ascii_lowercase();
        let normalized_format = match format.as_str() {
            "mp3" | "m4a" | "flac" | "ogg" => format,
            "" => "mp3".to_string(),
            other => {
                return Err(format!(
                    "Unsupported audio format '{other}'. Use mp3, m4a, flac, or ogg."
                ));
            }
        };
        let client_id = validate_spotify_credential("Spotify Client ID", &settings.spotify_client_id)?;
        let client_secret =
            validate_spotify_credential("Spotify Client Secret", &settings.spotify_client_secret)?;
        if client_id.is_empty() != client_secret.is_empty() {
            return Err(
                "Provide both Spotify Client ID and Client Secret, or leave both blank."
                    .to_string(),
            );
        }
        let stored_secret = secret_store::protect(&client_secret)?;
        let normalized = ImporterSettings {
            download_root: settings.download_root.trim().to_string(),
            audio_format: normalized_format,
            spotify_client_id: client_id,
            spotify_client_secret: client_secret,
        };
        let now = unix_now_secs();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO importer_settings (
                id, download_root, audio_format, spotify_client_id, spotify_client_secret, updated_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                download_root = excluded.download_root,
                audio_format = excluded.audio_format,
                spotify_client_id = excluded.spotify_client_id,
                spotify_client_secret = excluded.spotify_client_secret,
                updated_at = excluded.updated_at",
            params![
                normalized.download_root,
                normalized.audio_format,
                normalized.spotify_client_id,
                stored_secret,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(normalized)
    }

    fn row_to_spotify_import(row: &Row<'_>) -> rusqlite::Result<SpotifyImportRecord> {
        Ok(SpotifyImportRecord {
            id: row.get(0)?,
            folder_id: row.get(1)?,
            canonical_key: row.get(2)?,
            spotify_url: row.get(3)?,
            kind: row.get(4)?,
            title: row.get(5)?,
            thumbnail_url: row.get(6)?,
            last_synced_at: row.get(7)?,
            last_added_count: row.get::<_, i64>(8)?.max(0) as u32,
            last_skipped_count: row.get::<_, i64>(9)?.max(0) as u32,
            created_at: row.get(10)?,
        })
    }

    pub fn list_spotify_imports(&self) -> Result<Vec<SpotifyImportRecord>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, folder_id, canonical_key, spotify_url, kind, title, thumbnail_url,
                        last_synced_at, last_added_count, last_skipped_count, created_at
                 FROM spotify_imports
                 ORDER BY COALESCE(last_synced_at, created_at) DESC, id DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], Self::row_to_spotify_import)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn find_spotify_import_by_key(
        &self,
        canonical_key: &str,
    ) -> Result<Option<SpotifyImportRecord>, String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, folder_id, canonical_key, spotify_url, kind, title, thumbnail_url,
                    last_synced_at, last_added_count, last_skipped_count, created_at
             FROM spotify_imports WHERE canonical_key = ?1",
            params![canonical_key],
            Self::row_to_spotify_import,
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn find_spotify_import_by_folder(
        &self,
        folder_id: i64,
    ) -> Result<Option<SpotifyImportRecord>, String> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, folder_id, canonical_key, spotify_url, kind, title, thumbnail_url,
                    last_synced_at, last_added_count, last_skipped_count, created_at
             FROM spotify_imports WHERE folder_id = ?1
             ORDER BY COALESCE(last_synced_at, created_at) DESC, id DESC
             LIMIT 1",
            params![folder_id],
            Self::row_to_spotify_import,
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Upserts a Spotify import record keyed by `canonical_key`.
    ///
    /// Preserves an existing `thumbnail_url` via `COALESCE` when a re-sync omits one.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_spotify_import(
        &self,
        folder_id: i64,
        canonical_key: &str,
        spotify_url: &str,
        kind: &str,
        title: &str,
        thumbnail_url: Option<&str>,
        added_count: u32,
        skipped_count: u32,
    ) -> Result<SpotifyImportRecord, String> {
        let now = unix_now_secs();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO spotify_imports (
                    folder_id, canonical_key, spotify_url, kind, title, thumbnail_url,
                    last_synced_at, last_added_count, last_skipped_count, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?7)
                 ON CONFLICT(canonical_key) DO UPDATE SET
                    folder_id = excluded.folder_id,
                    spotify_url = excluded.spotify_url,
                    kind = excluded.kind,
                    title = excluded.title,
                    thumbnail_url = COALESCE(excluded.thumbnail_url, spotify_imports.thumbnail_url),
                    last_synced_at = excluded.last_synced_at,
                    last_added_count = excluded.last_added_count,
                    last_skipped_count = excluded.last_skipped_count",
                params![
                    folder_id,
                    canonical_key,
                    spotify_url,
                    kind,
                    title,
                    thumbnail_url,
                    now,
                    added_count as i64,
                    skipped_count as i64
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        self.find_spotify_import_by_key(canonical_key)?
            .ok_or_else(|| "Failed to load saved Spotify import record".to_string())
    }

    /// Clears `spotify_imports` and `importer_settings` without deleting library `folders`.
    pub fn clear_importer_data(&self) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM spotify_imports", [])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM importer_settings", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    // ---------- Favorites ("Liked Songs") ----------

    /// Toggles a track's Liked Songs membership, returning `true` if now favorited or `false`
    /// if removed. Recovers from a poisoned mutex rather than panicking.
    pub fn toggle_favorite(&self, track_id: i64) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let deleted = conn
            .execute("DELETE FROM favorites WHERE track_id = ?1", params![track_id])
            .map_err(|e| e.to_string())?;
        if deleted > 0 {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO favorites (track_id, created_at) VALUES (?1, ?2)",
            params![track_id, unix_now_secs()],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn list_favorite_track_ids(&self) -> Result<Vec<i64>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare("SELECT track_id FROM favorites ORDER BY created_at DESC, track_id DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn list_favorite_tracks(&self) -> Result<Vec<TrackRecord>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!(
            "{TRACK_SELECT_SQL}
             JOIN favorites f ON f.track_id = t.id
             ORDER BY f.created_at DESC, t.id DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], row_to_track)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    // ---------- Editable User Playlists ----------

    /// Loads a playlist summary including track count, total duration (ms), and up to 4
    /// distinct cover `art_hashes` ordered by earliest `position` for mosaic artwork.
    fn load_user_playlist_summary(
        conn: &Connection,
        playlist_id: i64,
    ) -> Result<Option<UserPlaylistSummary>, String> {
        let base: Option<UserPlaylistSummary> = conn
            .query_row(
                "SELECT p.id, p.name, p.description, p.custom_art_hash, p.created_at, p.updated_at,
                        COUNT(pt.track_id) AS tc,
                        COALESCE(SUM(t.duration_ms), 0) AS total_dur
                 FROM user_playlists p
                 LEFT JOIN user_playlist_tracks pt ON pt.playlist_id = p.id
                 LEFT JOIN tracks t ON t.id = pt.track_id
                 WHERE p.id = ?1
                 GROUP BY p.id",
                params![playlist_id],
                |row| {
                    Ok(UserPlaylistSummary {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        description: row.get(2)?,
                        custom_art_hash: row.get(3)?,
                        created_at: row.get(4)?,
                        updated_at: row.get(5)?,
                        track_count: row.get::<_, i64>(6)?.max(0) as u32,
                        total_duration_ms: row.get::<_, i64>(7)?.max(0) as u64,
                        art_hashes: Vec::new(),
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some(mut summary) = base else {
            return Ok(None);
        };

        let mut art_stmt = conn
            .prepare(
                "SELECT t.art_hash
                 FROM user_playlist_tracks pt
                 JOIN tracks t ON t.id = pt.track_id
                 WHERE pt.playlist_id = ?1 AND t.art_hash IS NOT NULL AND t.art_hash != ''
                 GROUP BY t.art_hash
                 ORDER BY MIN(pt.position) ASC
                 LIMIT 4",
            )
            .map_err(|e| e.to_string())?;
        summary.art_hashes = art_stmt
            .query_map(params![summary.id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        Ok(Some(summary))
    }

    pub fn create_user_playlist(
        &self,
        name: &str,
        description: &str,
    ) -> Result<UserPlaylistSummary, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty.".to_string());
        }
        let now = unix_now_secs();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO user_playlists (name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3)",
            params![clean, description.trim(), now],
        )
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        Self::load_user_playlist_summary(&conn, id)?
            .ok_or_else(|| "Failed to load created playlist.".to_string())
    }

    pub fn rename_user_playlist(
        &self,
        playlist_id: i64,
        name: &str,
    ) -> Result<UserPlaylistSummary, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty.".to_string());
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn
            .execute(
                "UPDATE user_playlists SET name = ?1, updated_at = ?2 WHERE id = ?3",
                params![clean, unix_now_secs(), playlist_id],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("Playlist {playlist_id} not found."));
        }
        Self::load_user_playlist_summary(&conn, playlist_id)?
            .ok_or_else(|| format!("Playlist {playlist_id} not found."))
    }

    pub fn delete_user_playlist(&self, playlist_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("DELETE FROM user_playlists WHERE id = ?1", params![playlist_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_user_playlist_custom_art(
        &self,
        playlist_id: i64,
        art_hash: Option<&str>,
    ) -> Result<UserPlaylistSummary, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let changed = conn
            .execute(
                "UPDATE user_playlists SET custom_art_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![art_hash, unix_now_secs(), playlist_id],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("Playlist {playlist_id} not found."));
        }
        Self::load_user_playlist_summary(&conn, playlist_id)?
            .ok_or_else(|| format!("Playlist {playlist_id} not found."))
    }

    pub fn list_user_playlists(&self) -> Result<Vec<UserPlaylistSummary>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<i64> = {
            let mut stmt = conn
                .prepare("SELECT id FROM user_playlists ORDER BY updated_at DESC, id DESC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(summary) = Self::load_user_playlist_summary(&conn, id)? {
                out.push(summary);
            }
        }
        Ok(out)
    }

    pub fn get_user_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<TrackRecord>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!(
            "{TRACK_SELECT_SQL}
             JOIN user_playlist_tracks pt ON pt.track_id = t.id
             WHERE pt.playlist_id = ?1
             ORDER BY pt.position ASC, pt.id ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![playlist_id], row_to_track)
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Appends `track_id` to `playlist_id` idempotently (`ON CONFLICT DO NOTHING`).
    ///
    /// Returns `true` if the track was newly inserted, or `false` if already present.
    pub fn add_track_to_playlist(&self, playlist_id: i64, track_id: i64) -> Result<bool, String> {
        let now = unix_now_secs();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let next_pos: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM user_playlist_tracks WHERE playlist_id = ?1",
                params![playlist_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        let inserted = conn
            .execute(
                "INSERT INTO user_playlist_tracks (playlist_id, track_id, position, added_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(playlist_id, track_id) DO NOTHING",
                params![playlist_id, track_id, next_pos, now],
            )
            .map_err(|e| e.to_string())?;
        if inserted > 0 {
            conn.execute(
                "UPDATE user_playlists SET updated_at = ?1 WHERE id = ?2",
                params![now, playlist_id],
            )
            .map_err(|e| e.to_string())?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Removes `track_id` from `playlist_id` and compacts remaining `position` values to a
    /// dense 0-based sequence inside a single transaction.
    pub fn remove_track_from_playlist(&self, playlist_id: i64, track_id: i64) -> Result<(), String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM user_playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )
        .map_err(|e| e.to_string())?;
        let remaining: Vec<i64> = {
            let mut stmt = tx
                .prepare("SELECT track_id FROM user_playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC, id ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![playlist_id], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        {
            let mut upd = tx
                .prepare("UPDATE user_playlist_tracks SET position = ?1 WHERE playlist_id = ?2 AND track_id = ?3")
                .map_err(|e| e.to_string())?;
            for (pos, tid) in remaining.iter().enumerate() {
                upd.execute(params![pos as i64, playlist_id, tid])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.execute(
            "UPDATE user_playlists SET updated_at = ?1 WHERE id = ?2",
            params![unix_now_secs(), playlist_id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Moves the track at 0-based `from_index` to `to_index` and rewrites dense 0-based
    /// `position` values atomically. Errors if either index is out of bounds.
    pub fn reorder_playlist_track(
        &self,
        playlist_id: i64,
        from_index: usize,
        to_index: usize,
    ) -> Result<(), String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut track_ids: Vec<i64> = {
            let mut stmt = tx
                .prepare("SELECT track_id FROM user_playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC, id ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![playlist_id], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        if from_index >= track_ids.len() || to_index >= track_ids.len() {
            return Err(format!(
                "Playlist reorder index out of bounds ({from_index} -> {to_index}, len={})",
                track_ids.len()
            ));
        }
        if from_index == to_index {
            return Ok(());
        }
        let moved = track_ids.remove(from_index);
        track_ids.insert(to_index, moved);
        {
            let mut upd = tx
                .prepare("UPDATE user_playlist_tracks SET position = ?1 WHERE playlist_id = ?2 AND track_id = ?3")
                .map_err(|e| e.to_string())?;
            for (pos, tid) in track_ids.iter().enumerate() {
                upd.execute(params![pos as i64, playlist_id, tid])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.execute(
            "UPDATE user_playlists SET updated_at = ?1 WHERE id = ?2",
            params![unix_now_secs(), playlist_id],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Sanitizes raw user search input into an FTS5 prefix-match expression.
///
/// Splits on non-alphanumeric characters and wraps each token as `"<token>"*` joined by
/// spaces. Quoting prevents FTS5 reserved operators (`AND`, `OR`, `NOT`, `NEAR`) and stray
/// punctuation from causing query syntax errors or injection. Returns `None` if no tokens remain.
pub fn build_fts_prefix_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{}\"*", tok))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audiobook_progress_and_bookmarks_round_trip() {
        let db = Database::open_in_memory().unwrap();
        let folder = db
            .upsert_folder("/books", "Audiobooks", FolderKind::Audiobook)
            .unwrap();
        let track_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/books/dune.m4b".into(),
                    file_name: "dune.m4b".into(),
                    media_type: MediaType::Audiobook,
                    title: "Dune".into(),
                    artist: "Frank Herbert".into(),
                    album_artist: "Frank Herbert".into(),
                    album: "Dune".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 3600_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 5000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Audiobook,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[
                    NewChapterInput {
                        index: 0,
                        title: "Chapter 1".into(),
                        start_ms: 0,
                        end_ms: 1800_000,
                    },
                    NewChapterInput {
                        index: 1,
                        title: "Chapter 2".into(),
                        start_ms: 1800_000,
                        end_ms: 3600_000,
                    },
                ],
            )
            .unwrap();

        let chapters = db.get_chapters(track_id).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[1].title, "Chapter 2");

        db.save_audiobook_progress(track_id, 1_950_000, 1, 1.75)
            .unwrap();
        let loaded = db.get_audiobook_progress(track_id).unwrap().unwrap();
        assert_eq!(loaded.position_ms, 1_950_000);
        assert_eq!(loaded.chapter_index, 1);
        assert!((loaded.playback_speed - 1.75).abs() < 0.001);

        let bm = db.add_bookmark(track_id, 1_950_000, "Paul meets Stilgar").unwrap();
        let bms = db.list_bookmarks(track_id).unwrap();
        assert_eq!(bms.len(), 1);
        assert_eq!(bms[0].note, "Paul meets Stilgar");

        db.delete_bookmark(bm.id).unwrap();
        assert!(db.list_bookmarks(track_id).unwrap().is_empty());
    }

    #[test]
    fn fts5_grouped_search_across_1200_rows_under_15ms() {
        let db = Database::open_in_memory().unwrap();
        let music_folder = db
            .upsert_folder("/music", "Music", FolderKind::Music)
            .unwrap();
        let book_folder = db
            .upsert_folder("/books", "Audiobooks", FolderKind::Audiobook)
            .unwrap();

        for i in 0..1195 {
            db.upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: music_folder.id,
                    uri: format!("/music/track_{i}.mp3"),
                    file_name: format!("track_{i}.mp3"),
                    media_type: MediaType::Music,
                    title: format!("Synthetic Song {i}"),
                    artist: format!("Artist {}", i % 40),
                    album_artist: format!("Artist {}", i % 40),
                    album: format!("Album {}", i % 80),
                    track_no: Some((i % 15) as u32 + 1),
                    disc_no: Some(1),
                    duration_ms: 200_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        }

        // Insert specific Marceline music & audiobook targets
        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id: music_folder.id,
                uri: "/music/marcy_fries.flac".into(),
                file_name: "marcy_fries.flac".into(),
                media_type: MediaType::Music,
                title: "Daddy Why Did You Eat My Fries".into(),
                artist: "Marceline".into(),
                album_artist: "Marceline".into(),
                album: "Nightosphere Sessions".into(),
                track_no: Some(1),
                disc_no: Some(1),
                duration_ms: 145_000,
                art_hash: Some("deadbeef".into()),
                mtime: 2,
                size_bytes: 2048,
                lrc_uri: None,
                series: None,
                series_index: None,
                subtitle: None,
                parent_dir: None,
                scanned_folder_kind: FolderKind::Music,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &[],
        )
        .unwrap();

        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id: book_folder.id,
                uri: "/books/marceline_chronicles.m4b".into(),
                file_name: "marceline_chronicles.m4b".into(),
                media_type: MediaType::Audiobook,
                title: "Marceline Vampire Queen Chronicles".into(),
                artist: "Olivia Olson".into(),
                album_artist: "Olivia Olson".into(),
                album: "Ooo Tales".into(),
                track_no: None,
                disc_no: None,
                duration_ms: 7_200_000,
                art_hash: None,
                mtime: 3,
                size_bytes: 99_999,
                lrc_uri: None,
                series: None,
                series_index: None,
                subtitle: None,
                parent_dir: None,
                scanned_folder_kind: FolderKind::Audiobook,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &[],
        )
        .unwrap();

        db.rebuild_search_index().unwrap();

        let res = db.search_grouped("Marce").unwrap();
        assert!(res.top_result.is_some());
        assert!(!res.songs.is_empty());
        assert!(!res.artists.is_empty());
        assert!(!res.audiobooks.is_empty());
        assert!(
            res.elapsed_ms < 15.0,
            "Expected FTS5 search < 15ms, got {}ms",
            res.elapsed_ms
        );
    }

    #[test]
    fn audio_settings_and_custom_eq_presets_round_trip() {
        let db = Database::open_in_memory().unwrap();
        let settings = PersistedAudioSettings {
            eq: EqConfig {
                enabled: true,
                preamp_db: -2.5,
                bands_db: [5.0, 4.0, 2.0, 0.0, -1.0, 0.0, 1.5, 2.5, 3.0, 4.0],
            },
            active_eq_preset: Some("Car Night".into()),
            crossfade_ms: 6000,
            music_speed: 1.0,
        };
        db.save_audio_settings(&settings).unwrap();
        let loaded = db.load_audio_settings().unwrap().unwrap();
        assert!(loaded.eq.enabled);
        assert_eq!(loaded.crossfade_ms, 6000);
        assert_eq!(loaded.active_eq_preset.as_deref(), Some("Car Night"));
        assert!((loaded.eq.bands_db[0] - 5.0).abs() < 0.001);

        // Built-in name protection + custom preset CRUD
        assert!(db.save_eq_preset("Bass Boost", 0.0, [0.0; 10]).is_err());
        let presets = db
            .save_eq_preset("Car Night", -2.5, settings.eq.bands_db)
            .unwrap();
        assert!(presets.iter().any(|p| p.name == "Car Night" && !p.is_builtin));
        assert!(presets.iter().any(|p| p.name == "Bass Boost" && p.is_builtin));

        let after_del = db.delete_eq_preset("Car Night").unwrap();
        assert!(!after_del.iter().any(|p| p.name == "Car Night"));
    }

    #[test]
    fn list_recently_played_returns_ordered_played_tracks_only() {
        let db = Database::open_in_memory().unwrap();
        let folder = db
            .upsert_folder("/music", "Music", FolderKind::Music)
            .unwrap();

        let id1 = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/music/one.mp3".into(),
                    file_name: "one.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Track One".into(),
                    artist: "Artist".into(),
                    album_artist: "Artist".into(),
                    album: "Album".into(),
                    track_no: Some(1),
                    disc_no: Some(1),
                    duration_ms: 180_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let id2 = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/music/two.mp3".into(),
                    file_name: "two.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Track Two".into(),
                    artist: "Artist".into(),
                    album_artist: "Artist".into(),
                    album: "Album".into(),
                    track_no: Some(2),
                    disc_no: Some(1),
                    duration_ms: 190_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let _id3_unplayed = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/music/three.mp3".into(),
                    file_name: "three.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Track Three".into(),
                    artist: "Artist".into(),
                    album_artist: "Artist".into(),
                    album: "Album".into(),
                    track_no: Some(3),
                    disc_no: Some(1),
                    duration_ms: 200_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();

        {
            let conn = db.conn.lock().unwrap();
            conn.execute("UPDATE tracks SET last_played_at = 100 WHERE id = ?1", params![id1])
                .unwrap();
            conn.execute("UPDATE tracks SET last_played_at = 250 WHERE id = ?1", params![id2])
                .unwrap();
        }

        let recent = db.list_recently_played(10).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, id2);
        assert_eq!(recent[1].id, id1);
    }

    #[test]
    fn folder_custom_art_persists_across_upsert_and_resets() {
        let db = Database::open_in_memory().unwrap();
        let f = db.upsert_folder("/music/chill", "Chill", FolderKind::Music).unwrap();
        assert!(f.custom_art_hash.is_none());

        let with_art = db
            .set_folder_custom_art(f.id, Some("abc123customhash"))
            .unwrap();
        assert_eq!(with_art.custom_art_hash.as_deref(), Some("abc123customhash"));

        // Rescanning / re-upserting the folder keeps custom_art_hash intact
        let after_upsert = db
            .upsert_folder("/music/chill", "Chill", FolderKind::Music)
            .unwrap();
        assert_eq!(
            after_upsert.custom_art_hash.as_deref(),
            Some("abc123customhash")
        );

        let cleared = db.set_folder_custom_art(f.id, None).unwrap();
        assert!(cleared.custom_art_hash.is_none());
    }

    #[test]
    fn importer_settings_and_spotify_imports_round_trip_and_cascade() {
        let db = Database::open_in_memory().unwrap();
        let defaults = db.get_importer_settings().unwrap();
        assert_eq!(defaults.audio_format, "mp3");
        assert!(defaults.download_root.is_empty());

        let cid = "0123456789abcdef0123456789abcdef";
        let sec = "fedcba9876543210fedcba9876543210";
        let saved = db
            .save_importer_settings(&ImporterSettings {
                download_root: " C:/Music/Imports ".into(),
                audio_format: "FLAC".into(),
                spotify_client_id: format!(" {cid} "),
                spotify_client_secret: format!(" {sec} "),
            })
            .unwrap();
        assert_eq!(saved.download_root, "C:/Music/Imports");
        assert_eq!(saved.audio_format, "flac");
        assert_eq!(saved.spotify_client_id, cid);
        assert_eq!(saved.spotify_client_secret, sec);

        // On Windows, raw SQLite row must store DPAPI-encrypted secret, never plaintext.
        #[cfg(target_os = "windows")]
        {
            let raw_secret: String = db
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT spotify_client_secret FROM importer_settings WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(raw_secret.starts_with("dpapi:"));
            assert!(!raw_secret.contains(sec));
            assert_eq!(db.get_importer_settings().unwrap().spotify_client_secret, sec);

            // Legacy plaintext row remains readable and gets re-encrypted in place.
            db.conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE importer_settings SET spotify_client_secret = ?1 WHERE id = 1",
                    params![sec],
                )
                .unwrap();
            assert_eq!(db.get_importer_settings().unwrap().spotify_client_secret, sec);
            let migrated_secret: String = db
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT spotify_client_secret FROM importer_settings WHERE id = 1",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(migrated_secret.starts_with("dpapi:"));
        }

        // Reject invalid / argument-injection / partial credentials.
        assert!(db
            .save_importer_settings(&ImporterSettings {
                spotify_client_id: "--exec=evil000000".into(),
                spotify_client_secret: sec.into(),
                ..Default::default()
            })
            .is_err());
        assert!(db
            .save_importer_settings(&ImporterSettings {
                spotify_client_id: cid.into(),
                spotify_client_secret: String::new(),
                ..Default::default()
            })
            .is_err());

        assert!(db
            .save_importer_settings(&ImporterSettings {
                audio_format: "wav".into(),
                ..Default::default()
            })
            .is_err());

        let folder = db
            .upsert_folder("C:/Music/Imports/Road Trip", "Road Trip", FolderKind::Music)
            .unwrap();
        let rec = db
            .upsert_spotify_import(
                folder.id,
                "playlist:37i9dQZF1DXcBWIGoYBM5M",
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
                "playlist",
                "Road Trip",
                Some("https://i.scdn.co/image/test"),
                12,
                0,
            )
            .unwrap();
        assert_eq!(rec.folder_id, folder.id);
        assert_eq!(rec.last_added_count, 12);

        // Re-sync updates counts and keeps same record
        let updated = db
            .upsert_spotify_import(
                folder.id,
                "playlist:37i9dQZF1DXcBWIGoYBM5M",
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
                "playlist",
                "Road Trip 2026",
                None,
                3,
                12,
            )
            .unwrap();
        assert_eq!(updated.id, rec.id);
        assert_eq!(updated.last_added_count, 3);
        assert_eq!(updated.last_skipped_count, 12);
        assert_eq!(
            updated.thumbnail_url.as_deref(),
            Some("https://i.scdn.co/image/test")
        );
        assert!(db
            .find_spotify_import_by_folder(folder.id)
            .unwrap()
            .is_some());

        // clear_importer_data wipes importer tables while leaving folders intact
        db.clear_importer_data().unwrap();
        assert!(db.list_spotify_imports().unwrap().is_empty());
        assert_eq!(db.get_importer_settings().unwrap().audio_format, "mp3");
        assert!(db.get_folder(folder.id).unwrap().is_some());

        // Re-insert and verify folder cascade still removes spotify_imports row
        db.upsert_spotify_import(
            folder.id,
            "playlist:37i9dQZF1DXcBWIGoYBM5M",
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
            "playlist",
            "Road Trip 2026",
            None,
            1,
            0,
        )
        .unwrap();
        db.remove_folder(folder.id).unwrap();
        assert!(db.list_spotify_imports().unwrap().is_empty());
    }

    #[test]
    fn update_queue_position_only_updates_position() {
        let db = Database::open_in_memory().unwrap();
        let track = AudioTrackItem {
            uri: "/music/test.mp3".into(),
            file_name: "test.mp3".into(),
            media_type: MediaType::Music,
            title: "Test".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 180_000,
            size_bytes: 1024,
        };
        let state = PersistedQueueState {
            current_track: Some(track.clone()),
            current_position_ms: 1_000,
            shuffle_enabled: true,
            repeat_mode: "all".into(),
            context_label: "Playlist".into(),
            history: vec![],
            user_queue: vec![track.clone()],
            context_queue: vec![track],
            original_order: vec![],
        };
        db.save_queue_state(&state).unwrap();
        db.update_queue_position(42_500).unwrap();

        let loaded = db.load_queue_state().unwrap().unwrap();
        assert_eq!(loaded.current_position_ms, 42_500);
        assert!(loaded.shuffle_enabled);
        assert_eq!(loaded.repeat_mode, "all");
        assert_eq!(loaded.context_label, "Playlist");
        assert_eq!(loaded.user_queue.len(), 1);
        assert_eq!(loaded.context_queue.len(), 1);
    }

    #[test]
    fn schema_migration_v0_to_v2_allows_multiple_singles_per_folder() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "
            CREATE TABLE folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                uri_or_path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN ('music', 'audiobook')),
                last_scanned_at INTEGER
            );
            CREATE TABLE spotify_imports (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder_id INTEGER NOT NULL UNIQUE REFERENCES folders(id) ON DELETE CASCADE,
                canonical_key TEXT NOT NULL UNIQUE,
                spotify_url TEXT NOT NULL,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                thumbnail_url TEXT,
                last_synced_at INTEGER,
                last_added_count INTEGER NOT NULL DEFAULT 0,
                last_skipped_count INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL
            );
            INSERT INTO folders (id, uri_or_path, name, kind) VALUES (1, '/singles', 'Spotify Singles', 'music');
            INSERT INTO spotify_imports (folder_id, canonical_key, spotify_url, kind, title, created_at)
                VALUES (1, 'track:aaa', 'https://open.spotify.com/track/aaa', 'track', 'Song A', 100);
            ",
        )
        .unwrap();

        schema::initialize_schema(&conn).unwrap();
        let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(ver, 4);

        let db = Database {
            conn: Mutex::new(conn),
        };
        let folder = db.get_folder(1).unwrap().unwrap();
        assert_eq!(folder.custom_art_hash, None);
        db.upsert_spotify_import(
            1,
            "track:bbb",
            "https://open.spotify.com/track/bbb",
            "track",
            "Song B",
            None,
            1,
            0,
        )
        .unwrap();
        assert_eq!(db.list_spotify_imports().unwrap().len(), 2);
    }

    #[test]
    fn search_grouped_does_not_starve_artists_albums_or_audiobooks() {
        let db = Database::open_in_memory().unwrap();
        let music_dir = db
            .upsert_folder("/music", "Music", FolderKind::Music)
            .unwrap();
        let book_dir = db
            .upsert_folder("/books", "Books", FolderKind::Audiobook)
            .unwrap();

        for i in 0..80 {
            db.upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: music_dir.id,
                    uri: format!("/music/starlight_{i}.mp3"),
                    file_name: format!("starlight_{i}.mp3"),
                    media_type: MediaType::Music,
                    title: format!("Starlight Track {i}"),
                    artist: "Starlight Band".into(),
                    album_artist: "Starlight Band".into(),
                    album: "Starlight Album".into(),
                    track_no: Some(i as u32),
                    disc_no: None,
                    duration_ms: 180_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        }
        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id: book_dir.id,
                uri: "/books/starlight_chronicles.m4b".into(),
                file_name: "starlight_chronicles.m4b".into(),
                media_type: MediaType::Audiobook,
                title: "Starlight Chronicles".into(),
                artist: "Starlight Author".into(),
                album_artist: "Starlight Author".into(),
                album: "Starlight Chronicles".into(),
                track_no: None,
                disc_no: None,
                duration_ms: 3600_000,
                art_hash: None,
                mtime: 1,
                size_bytes: 5000,
                lrc_uri: None,
                series: None,
                series_index: None,
                subtitle: None,
                parent_dir: None,
                scanned_folder_kind: FolderKind::Audiobook,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &[],
        )
        .unwrap();
        db.rebuild_search_index().unwrap();

        let res = db.search_grouped("starlight").unwrap();
        assert!(!res.songs.is_empty());
        assert!(!res.artists.is_empty(), "Artist was starved by songs");
        assert!(!res.albums.is_empty(), "Album was starved by songs");
        assert!(!res.audiobooks.is_empty(), "Audiobook was starved by songs");
        assert!(res.top_result.is_some());
    }

    #[test]
    fn schema_migration_v2_to_v3_creates_favorites_and_user_playlists() {
        let conn = Connection::open_in_memory().unwrap();
        schema::initialize_schema(&conn).unwrap();
        conn.pragma_update(None, "user_version", 2i64).unwrap();
        conn.execute_batch(
            "DROP TABLE IF EXISTS user_playlist_tracks;
             DROP TABLE IF EXISTS user_playlists;
             DROP TABLE IF EXISTS favorites;",
        )
        .unwrap();

        schema::initialize_schema(&conn).unwrap();
        let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(ver, 4);

        let table_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('favorites', 'user_playlists', 'user_playlist_tracks')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 3);
    }

    #[test]
    fn favorites_toggle_list_and_cascade() {
        let db = Database::open_in_memory().unwrap();
        let folder = db.upsert_folder("/fav", "Fav", FolderKind::Music).unwrap();
        let t1 = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/fav/1.mp3".into(),
                    file_name: "1.mp3".into(),
                    media_type: MediaType::Music,
                    title: "One".into(),
                    artist: "A".into(),
                    album_artist: "A".into(),
                    album: "Alb".into(),
                    track_no: Some(1),
                    disc_no: None,
                    duration_ms: 100_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 100,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();

        assert!(db.toggle_favorite(t1).unwrap());
        assert_eq!(db.list_favorite_track_ids().unwrap(), vec![t1]);
        assert_eq!(db.list_favorite_tracks().unwrap().len(), 1);
        assert!(!db.toggle_favorite(t1).unwrap());
        assert!(db.list_favorite_track_ids().unwrap().is_empty());

        assert!(db.toggle_favorite(t1).unwrap());
        db.remove_folder(folder.id).unwrap();
        assert!(db.list_favorite_track_ids().unwrap().is_empty());
    }

    #[test]
    fn user_playlists_crud_reorder_and_cascade() {
        let db = Database::open_in_memory().unwrap();
        let folder = db.upsert_folder("/pl", "Music", FolderKind::Music).unwrap();
        let mut ids = Vec::new();
        for i in 1..=3 {
            ids.push(
                db.upsert_track_with_chapters(
                    &NewTrackInput {
                        folder_id: folder.id,
                        uri: format!("/pl/{i}.mp3"),
                        file_name: format!("{i}.mp3"),
                        media_type: MediaType::Music,
                        title: format!("Song {i}"),
                        artist: "Artist".into(),
                        album_artist: "Artist".into(),
                        album: "Album".into(),
                        track_no: Some(i),
                        disc_no: None,
                        duration_ms: 60_000 * i as u64,
                        art_hash: Some(format!("hash{i}")),
                        mtime: 1,
                        size_bytes: 100,
                        lrc_uri: None,
                        series: None,
                        series_index: None,
                        subtitle: None,
                        parent_dir: None,
                        scanned_folder_kind: FolderKind::Music,
                        metadata_version: CURRENT_METADATA_VERSION,
                    },
                    &[],
                )
                .unwrap(),
            );
        }

        assert!(db.create_user_playlist("   ", "").is_err());
        let pl = db.create_user_playlist("Night Drive", "Late night").unwrap();
        assert_eq!(pl.name, "Night Drive");
        assert!(db.add_track_to_playlist(pl.id, ids[0]).unwrap());
        assert!(!db.add_track_to_playlist(pl.id, ids[0]).unwrap()); // idempotent
        assert!(db.add_track_to_playlist(pl.id, ids[1]).unwrap());
        assert!(db.add_track_to_playlist(pl.id, ids[2]).unwrap());

        db.reorder_playlist_track(pl.id, 2, 0).unwrap();
        let tracks = db.get_user_playlist_tracks(pl.id).unwrap();
        assert_eq!(
            tracks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![ids[2], ids[0], ids[1]]
        );

        let renamed = db.rename_user_playlist(pl.id, "Midnight Drive").unwrap();
        assert_eq!(renamed.name, "Midnight Drive");
        assert_eq!(renamed.track_count, 3);
        assert_eq!(renamed.total_duration_ms, 360_000);
        assert_eq!(renamed.art_hashes.len(), 3);

        let with_art = db
            .set_user_playlist_custom_art(pl.id, Some("custom123"))
            .unwrap();
        assert_eq!(with_art.custom_art_hash.as_deref(), Some("custom123"));

        db.remove_track_from_playlist(pl.id, ids[0]).unwrap();
        assert_eq!(
            db.get_user_playlist_tracks(pl.id)
                .unwrap()
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>(),
            vec![ids[2], ids[1]]
        );

        db.delete_user_playlist(pl.id).unwrap();
        assert!(db.list_user_playlists().unwrap().is_empty());
        assert!(db.get_user_playlist_tracks(pl.id).unwrap().is_empty());
    }

    #[test]
    fn schema_v3_migrates_to_v4_preserving_progress_and_bookmarks() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            CREATE TABLE folders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                uri_or_path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN ('music', 'audiobook')),
                last_scanned_at INTEGER,
                custom_art_hash TEXT
            );
            CREATE TABLE tracks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
                uri TEXT NOT NULL UNIQUE,
                file_name TEXT NOT NULL,
                media_type TEXT NOT NULL CHECK (media_type IN ('music', 'audiobook')),
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album_artist TEXT NOT NULL,
                album TEXT NOT NULL,
                track_no INTEGER,
                disc_no INTEGER,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                art_hash TEXT,
                mtime INTEGER NOT NULL DEFAULT 0,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                lrc_uri TEXT,
                last_played_at INTEGER
            );
            CREATE TABLE audiobook_progress (
                track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
                position_ms INTEGER NOT NULL DEFAULT 0,
                chapter_index INTEGER NOT NULL DEFAULT 0,
                playback_speed REAL NOT NULL DEFAULT 1.0,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE bookmarks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
                position_ms INTEGER NOT NULL,
                note TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            INSERT INTO folders (id, uri_or_path, name, kind) VALUES (1, '/books', 'Audiobooks', 'audiobook');
            INSERT INTO tracks (id, folder_id, uri, file_name, media_type, title, artist, album_artist, album, duration_ms, mtime, size_bytes)
                VALUES (42, 1, '/books/dune.m4b', 'dune.m4b', 'audiobook', 'Dune', 'Frank Herbert', 'Frank Herbert', 'Dune', 3600000, 100, 5000);
            INSERT INTO audiobook_progress (track_id, position_ms, chapter_index, playback_speed, updated_at)
                VALUES (42, 123456, 2, 1.5, 999);
            INSERT INTO bookmarks (id, track_id, position_ms, note, created_at)
                VALUES (7, 42, 654321, 'Fear is the mind-killer', 1000);
            PRAGMA user_version = 3;
            ",
        )
        .unwrap();

        schema::initialize_schema(&conn).unwrap();
        let ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(ver, 4);

        let cols: HashSet<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(tracks)").unwrap();
            stmt.query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<rusqlite::Result<HashSet<_>>>()
                .unwrap()
        };
        for required in [
            "series",
            "series_index",
            "subtitle",
            "parent_dir",
            "media_type_override",
            "metadata_version",
            "scanned_folder_kind",
        ] {
            assert!(cols.contains(required), "Missing migrated column: {required}");
        }

        let db = Database {
            conn: Mutex::new(conn),
        };
        let before = db.get_track(42).unwrap().unwrap();
        assert_eq!(before.metadata_version, 0);
        assert!(before.series.is_none());
        assert!(before.series_index.is_none());
        assert!(before.subtitle.is_none());
        assert!(before.parent_dir.is_none());
        assert!(before.media_type_override.is_none());

        let upserted_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: 1,
                    uri: "/books/dune.m4b".into(),
                    file_name: "dune.m4b".into(),
                    media_type: MediaType::Audiobook,
                    title: "Dune".into(),
                    artist: "Frank Herbert".into(),
                    album_artist: "Frank Herbert".into(),
                    album: "Dune".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 3600_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 5000,
                    lrc_uri: None,
                    series: Some("Dune Chronicles".into()),
                    series_index: Some(1.0),
                    subtitle: Some("Book 1".into()),
                    parent_dir: Some("/books".into()),
                    scanned_folder_kind: FolderKind::Audiobook,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        assert_eq!(upserted_id, 42);

        let progress = db.get_audiobook_progress(42).unwrap().unwrap();
        assert_eq!(progress.position_ms, 123_456);
        assert_eq!(progress.chapter_index, 2);
        assert!((progress.playback_speed - 1.5).abs() < 0.001);

        let bookmarks = db.list_bookmarks(42).unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].id, 7);
        assert_eq!(bookmarks[0].note, "Fear is the mind-killer");
    }

    #[test]
    fn set_track_media_type_sets_override_surviving_reclassify_and_upsert() {
        let db = Database::open_in_memory().unwrap();
        let folder = db
            .upsert_folder("/mix", "Mix", FolderKind::Music)
            .unwrap();
        let id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/mix/story.mp3".into(),
                    file_name: "story.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Story".into(),
                    artist: "Narrator".into(),
                    album_artist: "Narrator".into(),
                    album: "Tales".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 300_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 2048,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("/mix".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();

        let updated = db.set_track_media_type(id, MediaType::Audiobook).unwrap();
        assert_eq!(updated.media_type, MediaType::Audiobook);
        assert_eq!(updated.media_type_override, Some(MediaType::Audiobook));

        db.reclassify_folder_tracks(folder.id, FolderKind::Music)
            .unwrap();
        let after_reclassify = db.get_track(id).unwrap().unwrap();
        assert_eq!(after_reclassify.media_type, MediaType::Audiobook);
        assert_eq!(
            after_reclassify.media_type_override,
            Some(MediaType::Audiobook)
        );

        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id: folder.id,
                uri: "/mix/story.mp3".into(),
                file_name: "story.mp3".into(),
                media_type: MediaType::Music,
                title: "Story".into(),
                artist: "Narrator".into(),
                album_artist: "Narrator".into(),
                album: "Tales".into(),
                track_no: None,
                disc_no: None,
                duration_ms: 300_000,
                art_hash: None,
                mtime: 2,
                size_bytes: 2048,
                lrc_uri: None,
                series: None,
                series_index: None,
                subtitle: None,
                parent_dir: Some("/mix".into()),
                scanned_folder_kind: FolderKind::Music,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &[],
        )
        .unwrap();
        let after_upsert = db.get_track(id).unwrap().unwrap();
        assert_eq!(after_upsert.media_type, MediaType::Audiobook);
        assert_eq!(
            after_upsert.media_type_override,
            Some(MediaType::Audiobook)
        );
    }

    #[test]
    fn set_folder_kind_reclassifies_unpinned_and_resets_metadata_version() {
        let db = Database::open_in_memory().unwrap();
        let folder = db
            .upsert_folder("/mixed", "Mixed", FolderKind::Music)
            .unwrap();
        let unpinned_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/mixed/a.mp3".into(),
                    file_name: "a.mp3".into(),
                    media_type: MediaType::Music,
                    title: "A".into(),
                    artist: "Artist".into(),
                    album_artist: "Artist".into(),
                    album: "Album".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 180_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("/mixed".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let pinned_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/mixed/b.mp3".into(),
                    file_name: "b.mp3".into(),
                    media_type: MediaType::Music,
                    title: "B".into(),
                    artist: "Artist".into(),
                    album_artist: "Artist".into(),
                    album: "Album".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 180_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("/mixed".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        db.set_track_media_type(pinned_id, MediaType::Music)
            .unwrap();

        db.set_folder_kind(folder.id, FolderKind::Audiobook)
            .unwrap();

        let fps = db.get_folder_file_fingerprints(folder.id).unwrap();
        let unpinned_fp = fps.get("/mixed/a.mp3").unwrap();
        let pinned_fp = fps.get("/mixed/b.mp3").unwrap();
        assert_eq!(unpinned_fp.5, 0);
        assert!(unpinned_fp.4.is_none());
        assert_eq!(pinned_fp.4, Some(MediaType::Music));
        assert_eq!(pinned_fp.5, CURRENT_METADATA_VERSION);

        assert_eq!(
            db.get_track(unpinned_id).unwrap().unwrap().media_type,
            MediaType::Audiobook
        );
        assert_eq!(
            db.get_track(pinned_id).unwrap().unwrap().media_type,
            MediaType::Music
        );
    }

    #[test]
    fn fts5_search_matches_audiobooks_by_series_and_subtitle() {
        let db = Database::open_in_memory().unwrap();
        let folder = db
            .upsert_folder("/books", "Books", FolderKind::Audiobook)
            .unwrap();
        let id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/books/dcc7.m4b".into(),
                    file_name: "dcc7.m4b".into(),
                    media_type: MediaType::Audiobook,
                    title: "This Inevitable Ruin".into(),
                    artist: "Matt Dinniman".into(),
                    album_artist: "Matt Dinniman".into(),
                    album: "This Inevitable Ruin".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 90_000_000,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 500_000,
                    lrc_uri: None,
                    series: Some("Dungeon Crawler Carl".into()),
                    series_index: Some(7.0),
                    subtitle: Some("Book 7".into()),
                    parent_dir: Some("/books/DCC".into()),
                    scanned_folder_kind: FolderKind::Audiobook,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        db.rebuild_search_index().unwrap();

        let res = db.search_grouped("Dungeon Crawler").unwrap();
        assert_eq!(res.audiobooks.len(), 1);
        assert_eq!(res.audiobooks[0].id, id);
        assert_eq!(res.audiobooks[0].title, "This Inevitable Ruin");

        let by_sub = db.search_grouped("Book 7").unwrap();
        assert_eq!(by_sub.audiobooks.len(), 1);
        assert_eq!(by_sub.audiobooks[0].id, id);
    }

    #[test]
    fn deduplicate_overlapping_tracks_removes_mediastore_duplicates_and_migrates_state() {
        let db = Database::open_in_memory().unwrap();
        let saf_folder = db
            .upsert_folder(
                "content://com.android.externalstorage.documents/tree/primary%3AMusic%2FChill",
                "Chill",
                FolderKind::Music,
            )
            .unwrap();
        let ms_folder = db
            .upsert_folder("mediastore://audio", "Android MediaStore", FolderKind::Music)
            .unwrap();

        let saf_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: saf_folder.id,
                    uri: "content://com.android.externalstorage.documents/tree/primary%3AMusic%2FChill/document/primary%3AMusic%2FChill%2F1985.mp3".into(),
                    file_name: "1985.mp3".into(),
                    media_type: MediaType::Music,
                    title: "1985".into(),
                    artist: "Bowling For Soup".into(),
                    album_artist: "Bowling For Soup".into(),
                    album: "A Hangover You Don't Deserve".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 193_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 4_500_000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Chill".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let ms_dup_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: ms_folder.id,
                    uri: "content://media/external/audio/media/901".into(),
                    file_name: "1985.mp3".into(),
                    media_type: MediaType::Music,
                    title: "1985".into(),
                    artist: "Bowling For Soup".into(),
                    album_artist: "Bowling For Soup".into(),
                    album: "A Hangover You Don't Deserve".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 193_500,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 4_500_000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Chill".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let ms_unique_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: ms_folder.id,
                    uri: "content://media/external/audio/media/187".into(),
                    file_name: "187.mp3".into(),
                    media_type: MediaType::Music,
                    title: "187".into(),
                    artist: "Unknown Artist".into(),
                    album_artist: "Unknown Artist".into(),
                    album: "Unknown Album".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 120_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 2_000_000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Downloads".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();

        // Attach state onto the MediaStore duplicate (and older progress on SAF).
        db.toggle_favorite(ms_dup_id).unwrap();
        let pl = db.create_user_playlist("Road Trip", "").unwrap();
        db.add_track_to_playlist(pl.id, ms_dup_id).unwrap();
        db.save_audiobook_progress(saf_id, 10_000, 0, 1.0).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO audiobook_progress (track_id, position_ms, chapter_index, playback_speed, updated_at)
                 VALUES (?1, 55_000, 1, 1.25, 9999999999)",
                params![ms_dup_id],
            )
            .unwrap();
        }
        db.add_bookmark(ms_dup_id, 42_000, "Best part").unwrap();

        let removed = db.deduplicate_overlapping_tracks().unwrap();
        assert_eq!(removed, 1);
        assert!(db.get_track(saf_id).unwrap().is_some());
        assert!(db.get_track(ms_dup_id).unwrap().is_none());
        assert!(db.get_track(ms_unique_id).unwrap().is_some());

        // Verify state migrated losslessly onto SAF row.
        assert!(db.list_favorite_track_ids().unwrap().contains(&saf_id));
        let pl_tracks = db.get_user_playlist_tracks(pl.id).unwrap();
        assert_eq!(pl_tracks.len(), 1);
        assert_eq!(pl_tracks[0].id, saf_id);
        let prog = db.get_audiobook_progress(saf_id).unwrap().unwrap();
        assert_eq!(prog.position_ms, 55_000);
        assert_eq!(prog.chapter_index, 1);
        let bms = db.list_bookmarks(saf_id).unwrap();
        assert_eq!(bms.len(), 1);
        assert_eq!(bms[0].note, "Best part");
    }

    #[test]
    fn deduplicate_overlapping_tracks_removes_overlapping_saf_parent_tree_duplicates() {
        let db = Database::open_in_memory().unwrap();
        let parent_folder = db
            .upsert_folder(
                "content://com.android.externalstorage.documents/tree/primary%3AMusic",
                "Music",
                FolderKind::Music,
            )
            .unwrap();
        let child_folder = db
            .upsert_folder(
                "content://com.android.externalstorage.documents/tree/primary%3AMusic%2FEverything%20Burrito",
                "Everything Burrito",
                FolderKind::Music,
            )
            .unwrap();
        let gym_folder = db
            .upsert_folder(
                "content://com.android.externalstorage.documents/tree/primary%3AMusic%2FGym",
                "Gym",
                FolderKind::Music,
            )
            .unwrap();

        let parent_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: parent_folder.id,
                    uri: "content://com.android.externalstorage.documents/tree/primary%3AMusic/document/primary%3AMusic%2FEverything%20Burrito%2FWatsky.mp3".into(),
                    file_name: "Watsky.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Watsky".into(),
                    artist: "Watsky".into(),
                    album_artist: "Watsky".into(),
                    album: "Complaint".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 210_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 5_000_000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Everything Burrito".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let child_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: child_folder.id,
                    uri: "content://com.android.externalstorage.documents/tree/primary%3AMusic%2FEverything%20Burrito/document/primary%3AMusic%2FEverything%20Burrito%2FWatsky.mp3".into(),
                    file_name: "Watsky.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Watsky".into(),
                    artist: "Watsky".into(),
                    album_artist: "Watsky".into(),
                    album: "Complaint".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 210_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 5_000_000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Everything Burrito".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        let distinct_copy_id = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: gym_folder.id,
                    uri: "content://com.android.externalstorage.documents/tree/primary%3AMusic%2FGym/document/primary%3AMusic%2FGym%2FWatsky.mp3".into(),
                    file_name: "Watsky.mp3".into(),
                    media_type: MediaType::Music,
                    title: "Watsky".into(),
                    artist: "Watsky".into(),
                    album_artist: "Watsky".into(),
                    album: "Complaint".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 210_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 5_000_000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Gym".into()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();

        let removed = db.deduplicate_overlapping_tracks().unwrap();
        assert_eq!(removed, 1);
        assert!(db.get_track(parent_id).unwrap().is_none());
        assert!(db.get_track(child_id).unwrap().is_some());
        assert!(db.get_track(distinct_copy_id).unwrap().is_some());
    }

    #[test]
    fn deduplicate_migrates_override_last_played_and_compacts_playlist_positions() {
        let db = Database::open_in_memory().unwrap();
        let saf_folder = db
            .upsert_folder(
                "content://com.android.externalstorage.documents/tree/primary%3AMusic",
                "Music",
                FolderKind::Music,
            )
            .unwrap();
        let ms_folder = db
            .upsert_folder("mediastore://audio", "Android MediaStore", FolderKind::Music)
            .unwrap();

        let make_track = |folder_id: i64, uri: &str, file_name: &str, title: &str| NewTrackInput {
            folder_id,
            uri: uri.to_string(),
            file_name: file_name.to_string(),
            media_type: MediaType::Music,
            title: title.to_string(),
            artist: "Test Artist".to_string(),
            album_artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            track_no: None,
            disc_no: None,
            duration_ms: 200_000,
            art_hash: None,
            mtime: 100,
            size_bytes: 4_000_000,
            lrc_uri: None,
            series: None,
            series_index: None,
            subtitle: None,
            parent_dir: Some("Music".to_string()),
            scanned_folder_kind: FolderKind::Music,
            metadata_version: CURRENT_METADATA_VERSION,
        };

        let saf_id = db
            .upsert_track_with_chapters(
                &make_track(saf_folder.id, "saf://song-a.mp3", "song-a.mp3", "Song A"),
                &[],
            )
            .unwrap();
        let other_id = db
            .upsert_track_with_chapters(
                &make_track(saf_folder.id, "saf://song-b.mp3", "song-b.mp3", "Song B"),
                &[],
            )
            .unwrap();
        let ms_id = db
            .upsert_track_with_chapters(
                &make_track(ms_folder.id, "content://media/1", "song-a.mp3", "Song A"),
                &[],
            )
            .unwrap();

        // Override media type and set a newer last_played_at only on the duplicate MediaStore row.
        db.set_track_media_type(ms_id, MediaType::Audiobook).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "UPDATE tracks SET last_played_at = 1000 WHERE id = ?1",
                params![saf_id],
            )
            .unwrap();
            conn.execute(
                "UPDATE tracks SET last_played_at = 5000 WHERE id = ?1",
                params![ms_id],
            )
            .unwrap();
        }

        // Put both ms_id (pos 0), saf_id (pos 1), and other_id (pos 2) into a playlist.
        let pl = db.create_user_playlist("Mix", "").unwrap();
        db.add_track_to_playlist(pl.id, ms_id).unwrap();
        db.add_track_to_playlist(pl.id, saf_id).unwrap();
        db.add_track_to_playlist(pl.id, other_id).unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "UPDATE user_playlists SET updated_at = 1 WHERE id = ?1",
                params![pl.id],
            )
            .unwrap();
        }

        let removed = db.deduplicate_overlapping_tracks().unwrap();
        assert_eq!(removed, 1);

        let kept = db.get_track(saf_id).unwrap().unwrap();
        assert_eq!(kept.media_type_override, Some(MediaType::Audiobook));
        assert_eq!(kept.media_type, MediaType::Audiobook);
        let last_played: Option<i64> = {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT last_played_at FROM tracks WHERE id = ?1",
                params![saf_id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(last_played, Some(5000));

        // Playlist positions must be dense 0..N-1 after cascade deletion of ms_id.
        let positions: Vec<(i64, i64)> = {
            let conn = db.conn.lock().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT track_id, position FROM user_playlist_tracks
                     WHERE playlist_id = ?1 ORDER BY position ASC",
                )
                .unwrap();
            stmt.query_map(params![pl.id], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(positions, vec![(saf_id, 0), (other_id, 1)]);

        let pl_updated_at: i64 = {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT updated_at FROM user_playlists WHERE id = ?1",
                params![pl.id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(pl_updated_at > 1);
    }

    #[test]
    fn deduplicate_missing_parent_dir_avoids_false_positive_and_matches_exact_track() {
        let db = Database::open_in_memory().unwrap();
        let saf_folder = db
            .upsert_folder(
                "content://com.android.externalstorage.documents/tree/primary%3AMusic",
                "Music",
                FolderKind::Music,
            )
            .unwrap();
        let ms_folder = db
            .upsert_folder("mediastore://audio", "Android MediaStore", FolderKind::Music)
            .unwrap();

        let make_track = |folder_id: i64,
                          uri: &str,
                          file_name: &str,
                          title: &str,
                          artist: &str,
                          duration_ms: u64,
                          parent_dir: Option<&str>| NewTrackInput {
            folder_id,
            uri: uri.to_string(),
            file_name: file_name.to_string(),
            media_type: MediaType::Music,
            title: title.to_string(),
            artist: artist.to_string(),
            album_artist: artist.to_string(),
            album: "Album".to_string(),
            track_no: None,
            disc_no: None,
            duration_ms,
            art_hash: None,
            mtime: 100,
            size_bytes: 3_000_000,
            lrc_uri: None,
            series: None,
            series_index: None,
            subtitle: None,
            parent_dir: parent_dir.map(|s| s.to_string()),
            scanned_folder_kind: FolderKind::Music,
            metadata_version: CURRENT_METADATA_VERSION,
        };

        // Different titles/durations with generic filename `01.mp3` and missing parent_dir -> MUST NOT merge.
        let saf_distinct = db
            .upsert_track_with_chapters(
                &make_track(
                    saf_folder.id,
                    "saf://album1/01.mp3",
                    "01.mp3",
                    "Opening Song",
                    "Artist A",
                    180_000,
                    None,
                ),
                &[],
            )
            .unwrap();
        let ms_distinct = db
            .upsert_track_with_chapters(
                &make_track(
                    ms_folder.id,
                    "content://media/10",
                    "01.mp3",
                    "Different Song",
                    "Artist B",
                    240_000,
                    None,
                ),
                &[],
            )
            .unwrap();

        // Same title, artist, positive matching duration, missing parent_dir -> SHOULD merge.
        let saf_same = db
            .upsert_track_with_chapters(
                &make_track(
                    saf_folder.id,
                    "saf://album2/02.mp3",
                    "02.mp3",
                    "Shared Track",
                    "Shared Artist",
                    210_000,
                    None,
                ),
                &[],
            )
            .unwrap();
        let ms_same = db
            .upsert_track_with_chapters(
                &make_track(
                    ms_folder.id,
                    "content://media/20",
                    "02.mp3",
                    "Shared Track",
                    "Shared Artist",
                    210_500,
                    None,
                ),
                &[],
            )
            .unwrap();

        let removed = db.deduplicate_overlapping_tracks().unwrap();
        assert_eq!(removed, 1);
        assert!(db.get_track(saf_distinct).unwrap().is_some());
        assert!(db.get_track(ms_distinct).unwrap().is_some());
        assert!(db.get_track(saf_same).unwrap().is_some());
        assert!(db.get_track(ms_same).unwrap().is_none());
    }
}
