//! Cross-platform audio library scanner, metadata extractor, and incremental DB indexer.
//!
//! ## Role in Marcy
//! - Invoked by Tauri scan commands and post-import hooks (e.g. [`crate::importer`]
//!   after spotDL finishes) via [`scan_folder`].
//! - Desktop scans walk the filesystem with `WalkDir` (max depth 8); Android scans
//!   either query SAF tree folders via `marcy_audio().list_folder_entries()` or
//!   bulk-import `MediaStore` via [`import_mediastore_music`].
//! - Emits `marcy://scan-progress` (throttled to ~200 ms, plus first/last item) and
//!   `marcy://library-updated` (every 20 updated tracks and once at completion).
//!
//! ## Incremental scan invariants
//! - A file is skipped unchanged **only** when all five fingerprint fields match the
//!   DB row: `(mtime_ms, size_bytes, lrc_uri, scanned_folder_kind, metadata_version)`
//!   (MediaStore skips the `lrc_uri` check). Changing a folder's [`FolderKind`] or
//!   bumping `CURRENT_METADATA_VERSION` therefore forces reclassification and re-parsing
//!   instead of silently skipping unchanged files.
//! - After scanning, `delete_missing_folder_tracks` prunes DB rows absent from
//!   `active_uris`, sibling audiobook series names are reconciled per `parent_dir`, and
//!   `rebuild_search_index` refreshes FTS5.

pub mod art;
pub mod metadata;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use tauri::{Emitter, Runtime};
use walkdir::WalkDir;

use crate::audio::MediaType;
use crate::db::{
    classify_media_type, Database, FolderKind, NewChapterInput, NewTrackInput, ScanProgressEvent,
    ScanSummary, CURRENT_METADATA_VERSION,
};

pub use art::ArtCache;
use metadata::{
    clean_audiobook_metadata, is_m4b_file, reconcile_folder_series, resolve_audiobook_media_type,
    strip_audio_extensions, AudioSignals,
};

/// Audio file extensions indexed during desktop directory walks (lowercased).
/// `.opus` is intentionally excluded on desktop because `symphonia` 0.5 has no Opus decoder enabled.
const SUPPORTED_EXTS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "m4b", "mp4", "aac"];

/// Derives a fallback display title from a filename, collapsing double `.m4b.mp4`
/// audiobook extensions (e.g. `"Dune.m4b.mp4"` -> `"Dune"`).
fn clean_fallback_title(file_name: &str) -> String {
    strip_audio_extensions(file_name).to_string()
}

/// Returns a trimmed parent-directory key for sibling audiobook grouping, or `None` when
/// missing or whitespace-only so unrelated unscoped files never collide in a shared `""` bucket.
fn normalized_parent_dir_key(parent_dir: Option<&str>) -> Option<&str> {
    parent_dir.map(str::trim).filter(|s| !s.is_empty())
}

fn parse_series_index_str(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Handle fraction-like tags such as "3/7" by taking the leading part.
    let head = trimmed.split('/').next().unwrap_or(trimmed).trim();
    head.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

fn is_lofty_series_key(key: &ItemKey) -> bool {
    matches!(key, ItemKey::Unknown(name) if {
        let upper = name.to_ascii_uppercase();
        upper == "SERIES" || upper == "TXXX:SERIES" || upper == "ALBUM_SORT_SERIES"
    })
}

fn is_lofty_series_part_key(key: &ItemKey) -> bool {
    matches!(key, ItemKey::Unknown(name) if {
        let upper = name.to_ascii_uppercase();
        upper == "SERIES-PART"
            || upper == "SERIES_PART"
            || upper == "TXXX:SERIES-PART"
    })
}

/// Metadata and chapter markers extracted from a single audio file stream.
pub struct ParsedAudioMeta {
    pub media_type: MediaType,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    /// Track duration in milliseconds (`0` if container properties are missing/corrupt).
    pub duration_ms: u64,
    /// Content-addressed key stored in [`ArtCache`] (see [`crate::scanner::art`]).
    pub art_hash: Option<String>,
    pub chapters: Vec<NewChapterInput>,
    pub genre: Option<String>,
    pub mp4_media_type_is_audiobook: bool,
    pub tag_series: Option<String>,
    pub tag_series_index: Option<f64>,
}

/// Probes tags, cover art, duration, and MP4 chapters from any seekable reader.
///
/// Design notes:
/// - Probes by magic bytes first via `lofty::probe::Probe::guess_file_type()`,
///   falling back to extension lookup (`FileType::from_ext`) after rewinding.
/// - Prefers `PictureType::CoverFront`, otherwise takes the first embedded picture
///   and persists it through `art_cache.store_artwork()`.
/// - For `m4b`/`m4a`/`mp4` files, performs a second pass with `mp4ameta` to fill
///   missing duration/basic tags and extract chapters (`chapter_track` preferred
///   over `chapter_list`).
/// - Defaults `album_artist` to `artist` when empty so album grouping stays stable.
pub fn parse_audio_stream<R: Read + Seek>(
    mut reader: R,
    file_name: &str,
    folder_kind: FolderKind,
    art_cache: &ArtCache,
) -> ParsedAudioMeta {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let fallback_title = clean_fallback_title(file_name);
    let media_type = classify_media_type(file_name, folder_kind);

    let mut title = fallback_title.clone();
    let mut artist = "Unknown Artist".to_string();
    let mut album_artist = String::new();
    let mut album = "Unknown Album".to_string();
    let mut track_no: Option<u32> = None;
    let mut disc_no: Option<u32> = None;
    let mut duration_ms: u64 = 0;
    let mut art_hash: Option<String> = None;
    let mut genre: Option<String> = None;
    let mut mp4_media_type_is_audiobook = false;
    let mut tag_series: Option<String> = None;
    let mut tag_series_index: Option<f64> = None;

    let _ = reader.seek(SeekFrom::Start(0));
    let probed = match Probe::new(&mut reader).guess_file_type() {
        Ok(p) if p.file_type().is_some() => Some(p),
        _ => FileType::from_ext(&ext).map(|ft| {
            let _ = reader.seek(SeekFrom::Start(0));
            Probe::with_file_type(reader.by_ref(), ft)
        }),
    };

    if let Some(probe) = probed {
        if let Ok(tagged) = probe.options(ParseOptions::new()).read() {
            duration_ms = tagged.properties().duration().as_millis() as u64;
            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                if let Some(t) = tag.title().filter(|s| !s.trim().is_empty()) {
                    title = t.trim().to_string();
                }
                if let Some(a) = tag.artist().filter(|s| !s.trim().is_empty()) {
                    artist = a.trim().to_string();
                }
                if let Some(aa) = tag
                    .get_string(&ItemKey::AlbumArtist)
                    .filter(|s| !s.trim().is_empty())
                {
                    album_artist = aa.trim().to_string();
                }
                if let Some(al) = tag.album().filter(|s| !s.trim().is_empty()) {
                    album = al.trim().to_string();
                }
                track_no = tag.track();
                disc_no = tag.disk();
                genre = tag
                    .genre()
                    .map(|g| g.into_owned())
                    .or_else(|| tag.get_string(&ItemKey::Genre).map(str::to_string))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                tag_series_index = tag
                    .items()
                    .find_map(|item| {
                        is_lofty_series_part_key(item.key())
                            .then(|| item.value().text())
                            .flatten()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .and_then(parse_series_index_str)
                    })
                    .or_else(|| {
                        tag.get_string(&ItemKey::MovementNumber)
                            .and_then(parse_series_index_str)
                    });

                tag_series = tag
                    .items()
                    .find_map(|item| {
                        is_lofty_series_key(item.key())
                            .then(|| item.value().text())
                            .flatten()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| tag.get_string(&ItemKey::Movement))
                    .or_else(|| {
                        tag_series_index
                            .is_some()
                            .then(|| tag.get_string(&ItemKey::ContentGroup))
                            .flatten()
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());

                let pic = tag
                    .pictures()
                    .iter()
                    .find(|p| p.pic_type() == PictureType::CoverFront)
                    .or_else(|| tag.pictures().first());
                if let Some(picture) = pic {
                    art_hash = art_cache.store_artwork(picture.data());
                }
            }
        }
    }

    let mut chapters = Vec::new();
    if ext == "m4b" || ext == "m4a" || ext == "mp4" {
        let _ = reader.seek(SeekFrom::Start(0));
        if let Ok(mp4_tag) = mp4ameta::Tag::read_from(&mut reader) {
            if duration_ms == 0 {
                let d = mp4_tag.duration();
                if !d.is_zero() {
                    duration_ms = d.as_millis() as u64;
                }
            }
            if let Some(t) = mp4_tag.title().filter(|s| !s.trim().is_empty()) {
                if title == file_name || title == fallback_title {
                    title = t.trim().to_string();
                }
            }
            if artist == "Unknown Artist" {
                if let Some(a) = mp4_tag.artist().filter(|s| !s.trim().is_empty()) {
                    artist = a.trim().to_string();
                }
            }
            if album == "Unknown Album" {
                if let Some(al) = mp4_tag.album().filter(|s| !s.trim().is_empty()) {
                    album = al.trim().to_string();
                }
            }
            if matches!(mp4_tag.media_type(), Some(mp4ameta::MediaType::AudioBook)) {
                mp4_media_type_is_audiobook = true;
            }
            if genre.is_none() {
                genre = mp4_tag
                    .genre()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
            }
            if tag_series_index.is_none() {
                let part_id = mp4ameta::FreeformIdent::new_static(
                    mp4ameta::ident::APPLE_ITUNES_MEAN,
                    "SERIES-PART",
                );
                let part_id_lower = mp4ameta::FreeformIdent::new_static(
                    mp4ameta::ident::APPLE_ITUNES_MEAN,
                    "series-part",
                );
                tag_series_index = mp4_tag
                    .strings_of(&part_id)
                    .next()
                    .or_else(|| mp4_tag.strings_of(&part_id_lower).next())
                    .and_then(parse_series_index_str)
                    .or_else(|| mp4_tag.movement_index().filter(|&n| n > 0).map(f64::from));
            }
            if tag_series.is_none() {
                let series_id =
                    mp4ameta::FreeformIdent::new_static(mp4ameta::ident::APPLE_ITUNES_MEAN, "SERIES");
                let series_id_lower =
                    mp4ameta::FreeformIdent::new_static(mp4ameta::ident::APPLE_ITUNES_MEAN, "series");
                tag_series = mp4_tag
                    .strings_of(&series_id)
                    .next()
                    .or_else(|| mp4_tag.strings_of(&series_id_lower).next())
                    .or_else(|| mp4_tag.movement())
                    .or_else(|| tag_series_index.is_some().then(|| mp4_tag.grouping()).flatten())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
            }

            let mut raw_chapters: Vec<(u64, String)> = mp4_tag
                .chapter_track()
                .iter()
                .map(|c| (c.start.as_millis() as u64, c.title.trim().to_string()))
                .collect();

            if raw_chapters.is_empty() {
                raw_chapters = mp4_tag
                    .chapter_list()
                    .iter()
                    .map(|c| (c.start.as_millis() as u64, c.title.trim().to_string()))
                    .collect();
            }

            chapters = build_chapter_records(raw_chapters, duration_ms);
        }
    }

    if album_artist.is_empty() {
        album_artist = artist.clone();
    }

    ParsedAudioMeta {
        media_type,
        title,
        artist,
        album_artist,
        album,
        track_no,
        disc_no,
        duration_ms,
        art_hash,
        chapters,
        genre,
        mp4_media_type_is_audiobook,
        tag_series,
        tag_series_index,
    }
}

/// Applies multi-signal audiobook detection and (for audiobooks) title rescue, series
/// extraction, and tagline splitting.
struct ResolvedTrackMeta {
    media_type: MediaType,
    title: String,
    subtitle: Option<String>,
    series: Option<String>,
    series_index: Option<f64>,
}

fn resolve_track_metadata(
    parsed: &ParsedAudioMeta,
    folder_kind: FolderKind,
    file_name: &str,
    parent_dir: Option<&str>,
    is_mediastore_audiobook: bool,
    sibling_audiobook_count: usize,
) -> ResolvedTrackMeta {
    let media_type = resolve_audiobook_media_type(&AudioSignals {
        folder_kind,
        file_name: file_name.to_string(),
        parent_dir: parent_dir.map(|s| s.to_string()),
        sibling_has_audiobook: sibling_audiobook_count > 0,
        is_mediastore_audiobook,
        mp4_media_type_is_audiobook: parsed.mp4_media_type_is_audiobook,
        genre: parsed.genre.clone(),
        chapter_count: parsed.chapters.len(),
        duration_ms: parsed.duration_ms,
    });

    if media_type == MediaType::Audiobook {
        let cleaned = clean_audiobook_metadata(
            &parsed.title,
            &parsed.album,
            &parsed.artist,
            &parsed.album_artist,
            file_name,
            parent_dir,
            &parsed.chapters,
            parsed.tag_series.as_deref(),
            parsed.tag_series_index,
            parsed.track_no,
            sibling_audiobook_count,
        );
        ResolvedTrackMeta {
            media_type,
            title: cleaned.title,
            subtitle: cleaned.subtitle,
            series: cleaned.series,
            series_index: cleaned.series_index,
        }
    } else {
        ResolvedTrackMeta {
            media_type,
            title: parsed.title.clone(),
            subtitle: None,
            series: None,
            series_index: None,
        }
    }
}

/// Reconciles sibling audiobook series names across all audiobooks persisted in `folder_id`,
/// updating only rows whose `series` value actually changes while preserving `tracks.id` and
/// existing chapters.
fn reconcile_persisted_folder_series(
    db: &Database,
    folder_id: i64,
    folder_kind: FolderKind,
) -> Result<(), String> {
    let tracks: Vec<_> = db
        .list_tracks(Some(MediaType::Audiobook))?
        .into_iter()
        .filter(|t| t.folder_id == folder_id)
        .collect();
    if tracks.len() < 2 {
        return Ok(());
    }

    let original_series: Vec<Option<String>> = tracks.iter().map(|t| t.series.clone()).collect();
    let mut inputs: Vec<NewTrackInput> = tracks
        .iter()
        .map(|t| NewTrackInput {
            folder_id: t.folder_id,
            uri: t.uri.clone(),
            file_name: t.file_name.clone(),
            media_type: t.media_type,
            title: t.title.clone(),
            artist: t.artist.clone(),
            album_artist: t.album_artist.clone(),
            album: t.album.clone(),
            track_no: t.track_no,
            disc_no: t.disc_no,
            duration_ms: t.duration_ms,
            art_hash: t.art_hash.clone(),
            mtime: t.mtime,
            size_bytes: t.size_bytes,
            lrc_uri: t.lrc_uri.clone(),
            series: t.series.clone(),
            series_index: t.series_index,
            subtitle: t.subtitle.clone(),
            parent_dir: t.parent_dir.clone(),
            scanned_folder_kind: folder_kind,
            metadata_version: t.metadata_version,
        })
        .collect();

    reconcile_folder_series(&mut inputs);

    for ((track, prev_series), updated) in tracks
        .iter()
        .zip(original_series.iter())
        .zip(inputs.iter())
    {
        if updated.series != *prev_series {
            let chapters: Vec<NewChapterInput> = db
                .get_chapters(track.id)?
                .into_iter()
                .map(|c| NewChapterInput {
                    index: c.index,
                    title: c.title,
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                })
                .collect();
            db.upsert_track_with_chapters(updated, &chapters)?;
        }
    }

    Ok(())
}

/// Sorts raw `(start_ms, title)` pairs chronologically and fills contiguous
/// `end_ms` bounds (next chapter's start, or `total_duration_ms` for the last).
///
/// Blank titles default to `"Chapter {:02}"` using the 0-based sorted index.
/// Uses `.max(*start_ms)` so out-of-range duration metadata never produces `end_ms < start_ms`.
pub fn build_chapter_records(
    mut raw: Vec<(u64, String)>,
    total_duration_ms: u64,
) -> Vec<NewChapterInput> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by_key(|(start, _)| *start);
    let len = raw.len();
    let mut out = Vec::with_capacity(len);
    for (idx, (start_ms, title)) in raw.iter().enumerate() {
        let end_ms = if idx + 1 < len {
            raw[idx + 1].0.max(*start_ms)
        } else {
            total_duration_ms.max(*start_ms)
        };
        let clean_title = if title.is_empty() {
            format!("Chapter {:02}", idx)
        } else {
            title.clone()
        };
        out.push(NewChapterInput {
            index: idx as u32,
            title: clean_title,
            start_ms: *start_ms,
            end_ms,
        });
    }
    out
}

/// Emits a `marcy://scan-progress` event to the webview on Android.
#[cfg(target_os = "android")]
fn emit_scan_progress<R: Runtime>(
    app: &tauri::AppHandle<R>,
    folder_id: i64,
    folder_name: &str,
    folder_kind: FolderKind,
    phase: &str,
    scanned: usize,
    total: usize,
) {
    let _ = app.emit(
        "marcy://scan-progress",
        ScanProgressEvent {
            folder_id,
            folder_name: folder_name.to_string(),
            folder_kind,
            phase: phase.to_string(),
            scanned,
            total,
        },
    );
}

/// Convenience wrapper around [`scan_desktop_directory_inner`] with no-op callbacks
/// (used by tests and headless callers).
pub fn scan_desktop_directory(
    db: &Database,
    art_cache: &ArtCache,
    folder_id: i64,
    root_path: &Path,
    folder_kind: FolderKind,
) -> Result<ScanSummary, String> {
    scan_desktop_directory_inner(
        db,
        art_cache,
        folder_id,
        "Folder",
        root_path,
        folder_kind,
        |_| {},
        || {},
    )
}

/// Walks a desktop directory (max depth 8), pairs sibling `.lrc` sidecars,
/// incrementally upserts changed/new tracks, prunes deleted rows, and rebuilds FTS5.
///
/// Fingerprint skip logic:
/// - `mtime` is converted to Unix epoch **milliseconds** (`i64`).
/// - Sidecar matching keys on `(parent_dir, lowercased_stem)`, so `.lrc` files
///   added, moved, or removed trigger a track re-index even if the audio file's
///   `mtime` and `size_bytes` are unchanged.
/// - `expected_media_type` is included so changing a folder's [`FolderKind`]
///   forces reclassification on rescan.
fn scan_desktop_directory_inner<FP, FB>(
    db: &Database,
    art_cache: &ArtCache,
    folder_id: i64,
    folder_name: &str,
    root_path: &Path,
    folder_kind: FolderKind,
    mut on_progress: FP,
    mut on_batch_updated: FB,
) -> Result<ScanSummary, String>
where
    FP: FnMut(ScanProgressEvent),
    FB: FnMut(),
{
    if !root_path.exists() {
        return Err(format!("Folder does not exist: {}", root_path.display()));
    }

    let started = Instant::now();
    on_progress(ScanProgressEvent {
        folder_id,
        folder_name: folder_name.to_string(),
        folder_kind,
        phase: "listing".to_string(),
        scanned: 0,
        total: 0,
    });

    let existing = db.get_folder_file_fingerprints(folder_id)?;
    let mut active_uris = HashSet::new();
    let mut summary = ScanSummary {
        folder_id,
        ..Default::default()
    };

    let mut lrc_by_dir_stem: HashMap<(String, String), String> = HashMap::new();
    let mut audio_entries = Vec::new();

    for entry in WalkDir::new(root_path)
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

        let dir_key = path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        if ext == "lrc" {
            lrc_by_dir_stem.insert((dir_key, stem), path.to_string_lossy().to_string());
        } else if SUPPORTED_EXTS.contains(&ext.as_str()) {
            audio_entries.push((entry, dir_key, stem));
        }
    }

    let mut sibling_audiobook_count_by_dir: HashMap<String, usize> = HashMap::new();
    for (entry, dir_key, _stem) in &audio_entries {
        let Some(scoped_dir) = normalized_parent_dir_key(Some(dir_key.as_str())) else {
            continue;
        };
        let path = entry.path();
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");
        let uri = path.to_string_lossy();
        let override_audiobook = existing
            .get(uri.as_ref())
            .is_some_and(|(_, _, _, _, ovr, _)| *ovr == Some(MediaType::Audiobook));
        if folder_kind == FolderKind::Audiobook || is_m4b_file(file_name) || override_audiobook {
            *sibling_audiobook_count_by_dir
                .entry(scoped_dir.to_string())
                .or_insert(0) += 1;
        }
    }

    let total = audio_entries.len();
    on_progress(ScanProgressEvent {
        folder_id,
        folder_name: folder_name.to_string(),
        folder_kind,
        phase: "scanning".to_string(),
        scanned: 0,
        total,
    });
    let mut last_emit = Instant::now();

    for (idx, (entry, dir_key, stem)) in audio_entries.into_iter().enumerate() {
        let path = entry.path();
        let uri = path.to_string_lossy().to_string();
        active_uris.insert(uri.clone());

        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();
        let parent_dir = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.trim().is_empty());
        let sibling_audiobook_count = normalized_parent_dir_key(Some(dir_key.as_str()))
            .and_then(|k| sibling_audiobook_count_by_dir.get(k).copied())
            .unwrap_or(0);

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[Marcy] Scanner skipped {} (metadata error): {e}", path.display());
                continue;
            }
        };
        let size_bytes = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let lrc_uri = lrc_by_dir_stem.get(&(dir_key, stem)).cloned();

        let processed = idx + 1;
        if let Some((prev_mtime, prev_size, prev_lrc_uri, prev_kind, _prev_override, prev_ver)) =
            existing.get(&uri)
        {
            if *prev_mtime == mtime
                && *prev_size == size_bytes
                && *prev_lrc_uri == lrc_uri
                && prev_kind.as_deref() == Some(folder_kind.as_str())
                && *prev_ver == CURRENT_METADATA_VERSION
            {
                summary.skipped_unchanged += 1;
                if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
                    on_progress(ScanProgressEvent {
                        folder_id,
                        folder_name: folder_name.to_string(),
                        folder_kind,
                        phase: "scanning".to_string(),
                        scanned: processed,
                        total,
                    });
                    last_emit = Instant::now();
                }
                continue;
            }
        }

        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("[Marcy] Scanner skipped {} (open error): {e}", path.display());
                continue;
            }
        };
        let parsed = parse_audio_stream(BufReader::new(file), &file_name, folder_kind, art_cache);
        let resolved = resolve_track_metadata(
            &parsed,
            folder_kind,
            &file_name,
            parent_dir.as_deref(),
            false,
            sibling_audiobook_count,
        );

        summary.chapters_extracted += parsed.chapters.len();
        summary.scanned_files += 1;

        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id,
                uri,
                file_name,
                media_type: resolved.media_type,
                title: resolved.title,
                artist: parsed.artist,
                album_artist: parsed.album_artist,
                album: parsed.album,
                track_no: parsed.track_no,
                disc_no: parsed.disc_no,
                duration_ms: parsed.duration_ms,
                art_hash: parsed.art_hash,
                mtime,
                size_bytes,
                lrc_uri,
                series: resolved.series,
                series_index: resolved.series_index,
                subtitle: resolved.subtitle,
                parent_dir,
                scanned_folder_kind: folder_kind,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &parsed.chapters,
        )?;

        if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
            on_progress(ScanProgressEvent {
                folder_id,
                folder_name: folder_name.to_string(),
                folder_kind,
                phase: "scanning".to_string(),
                scanned: processed,
                total,
            });
            last_emit = Instant::now();
        }
        if summary.scanned_files % 20 == 0 {
            on_batch_updated();
        }
    }

    on_progress(ScanProgressEvent {
        folder_id,
        folder_name: folder_name.to_string(),
        folder_kind,
        phase: "indexing".to_string(),
        scanned: total,
        total,
    });
    summary.removed_files = db.delete_missing_folder_tracks(folder_id, &active_uris)?;
    if summary.scanned_files > 0 {
        reconcile_persisted_folder_series(db, folder_id, folder_kind)?;
    }
    db.deduplicate_overlapping_tracks()?;
    db.touch_folder_scanned(folder_id)?;
    db.rebuild_search_index()?;
    on_batch_updated();
    on_progress(ScanProgressEvent {
        folder_id,
        folder_name: folder_name.to_string(),
        folder_kind,
        phase: "done".to_string(),
        scanned: total,
        total,
    });
    summary.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(summary)
}

/// Scans a registered library folder by ID, dispatching to the desktop filesystem
/// walker or Android SAF / `MediaStore` importer based on platform and URI scheme.
pub fn scan_folder<R: Runtime>(
    app: &tauri::AppHandle<R>,
    db: &Database,
    art_cache: &ArtCache,
    folder_id: i64,
) -> Result<ScanSummary, String> {
    let folder = db
        .get_folder(folder_id)?
        .ok_or_else(|| format!("Folder {folder_id} not found"))?;

    #[cfg(not(target_os = "android"))]
    {
        scan_desktop_directory_inner(
            db,
            art_cache,
            folder.id,
            &folder.name,
            Path::new(&folder.uri_or_path),
            folder.kind,
            |evt| {
                let _ = app.emit("marcy://scan-progress", evt);
            },
            || {
                let _ = app.emit("marcy://library-updated", ());
            },
        )
    }

    #[cfg(target_os = "android")]
    {
        if folder.uri_or_path == "mediastore://audio" {
            return import_mediastore_music(app, db, art_cache);
        }
        scan_android_saf_folder(
            app,
            db,
            art_cache,
            folder.id,
            &folder.name,
            &folder.uri_or_path,
            folder.kind,
        )
    }
}

/// Android Storage Access Framework (SAF) folder scanner.
///
/// Lists entries via Kotlin `marcy_audio().list_folder_entries()`, skips unchanged
/// `(mtime_ms, size_bytes, expected_media_type, lrc_uri)` fingerprints, and opens
/// changed files via raw POSIX fd wrapped in [`File::from_raw_fd`] (ownership is
/// transferred to `File`, which closes the fd on drop). Falls back to filename-only
/// metadata when a SAF fd cannot be opened.
#[cfg(target_os = "android")]
fn scan_android_saf_folder<R: Runtime>(
    app: &tauri::AppHandle<R>,
    db: &Database,
    art_cache: &ArtCache,
    folder_id: i64,
    folder_name: &str,
    tree_uri: &str,
    folder_kind: FolderKind,
) -> Result<ScanSummary, String> {
    use std::os::unix::io::FromRawFd;
    use tauri_plugin_marcy_audio::MarcyAudioExt;

    let started = Instant::now();
    emit_scan_progress(app, folder_id, folder_name, folder_kind, "listing", 0, 0);

    let entries = app
        .marcy_audio()
        .list_folder_entries(tree_uri.to_string())
        .map_err(|e| e.to_string())?;
    let total = entries.len();
    emit_scan_progress(app, folder_id, folder_name, folder_kind, "scanning", 0, total);

    db.deduplicate_overlapping_tracks()?;
    let existing = db.get_folder_file_fingerprints(folder_id)?;
    let saf_owners = db.list_saf_doc_owners()?;
    let mut sibling_audiobook_count_by_dir: HashMap<String, usize> = HashMap::new();
    for entry in &entries {
        let Some(dir_key) = normalized_parent_dir_key(entry.parent_dir.as_deref()) else {
            continue;
        };
        let override_audiobook = existing
            .get(&entry.uri)
            .is_some_and(|(_, _, _, _, ovr, _)| *ovr == Some(MediaType::Audiobook));
        if folder_kind == FolderKind::Audiobook
            || is_m4b_file(&entry.file_name)
            || override_audiobook
        {
            *sibling_audiobook_count_by_dir
                .entry(dir_key.to_string())
                .or_insert(0) += 1;
        }
    }

    let mut active_uris = HashSet::new();
    let mut summary = ScanSummary {
        folder_id,
        ..Default::default()
    };
    let mut last_emit = Instant::now();

    for (idx, entry) in entries.into_iter().enumerate() {
        let processed = idx + 1;
        let owned_by_more_specific = crate::db::extract_saf_authority_and_doc_id(&entry.uri)
            .and_then(|(auth, doc_id)| saf_owners.get(&(auth.to_string(), doc_id.to_string())))
            .is_some_and(|&(owner_folder_id, owner_uri_len)| {
                owner_folder_id != folder_id && owner_uri_len > tree_uri.len()
            });
        if owned_by_more_specific {
            if existing.contains_key(&entry.uri) {
                active_uris.insert(entry.uri.clone());
            }
            summary.skipped_unchanged += 1;
            if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
                emit_scan_progress(
                    app,
                    folder_id,
                    folder_name,
                    folder_kind,
                    "scanning",
                    processed,
                    total,
                );
                last_emit = Instant::now();
            }
            continue;
        }
        active_uris.insert(entry.uri.clone());
        let sibling_audiobook_count = normalized_parent_dir_key(entry.parent_dir.as_deref())
            .and_then(|dir_key| sibling_audiobook_count_by_dir.get(dir_key).copied())
            .unwrap_or(0);

        if let Some((prev_mtime, prev_size, prev_lrc_uri, prev_kind, _prev_override, prev_ver)) =
            existing.get(&entry.uri)
        {
            if *prev_mtime == entry.last_modified_ms
                && *prev_size == entry.size_bytes
                && *prev_lrc_uri == entry.lrc_uri
                && prev_kind.as_deref() == Some(folder_kind.as_str())
                && *prev_ver == CURRENT_METADATA_VERSION
            {
                summary.skipped_unchanged += 1;
                if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
                    emit_scan_progress(
                        app,
                        folder_id,
                        folder_name,
                        folder_kind,
                        "scanning",
                        processed,
                        total,
                    );
                    last_emit = Instant::now();
                }
                continue;
            }
        }

        let parsed = match app.marcy_audio().open_file_fd(entry.uri.clone()) {
            Ok(fd) if fd >= 0 => {
                let file = unsafe { File::from_raw_fd(fd) };
                parse_audio_stream(BufReader::new(file), &entry.file_name, folder_kind, art_cache)
            }
            _ => fallback_meta(&entry.file_name, folder_kind),
        };
        let resolved = resolve_track_metadata(
            &parsed,
            folder_kind,
            &entry.file_name,
            entry.parent_dir.as_deref(),
            false,
            sibling_audiobook_count,
        );

        summary.chapters_extracted += parsed.chapters.len();
        summary.scanned_files += 1;

        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id,
                uri: entry.uri,
                file_name: entry.file_name,
                media_type: resolved.media_type,
                title: resolved.title,
                artist: parsed.artist,
                album_artist: parsed.album_artist,
                album: parsed.album,
                track_no: parsed.track_no,
                disc_no: parsed.disc_no,
                duration_ms: parsed.duration_ms,
                art_hash: parsed.art_hash,
                mtime: entry.last_modified_ms,
                size_bytes: entry.size_bytes,
                lrc_uri: entry.lrc_uri,
                series: resolved.series,
                series_index: resolved.series_index,
                subtitle: resolved.subtitle,
                parent_dir: entry.parent_dir,
                scanned_folder_kind: folder_kind,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &parsed.chapters,
        )?;

        if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
            emit_scan_progress(
                app,
                folder_id,
                folder_name,
                folder_kind,
                "scanning",
                processed,
                total,
            );
            last_emit = Instant::now();
        }
        if summary.scanned_files % 20 == 0 {
            let _ = app.emit("marcy://library-updated", ());
        }
    }

    emit_scan_progress(app, folder_id, folder_name, folder_kind, "indexing", total, total);
    db.deduplicate_overlapping_tracks()?;
    summary.removed_files = db.delete_missing_folder_tracks(folder_id, &active_uris)?;
    if summary.scanned_files > 0 {
        reconcile_persisted_folder_series(db, folder_id, folder_kind)?;
    }
    db.touch_folder_scanned(folder_id)?;
    db.rebuild_search_index()?;
    let _ = app.emit("marcy://library-updated", ());
    emit_scan_progress(app, folder_id, folder_name, folder_kind, "done", total, total);
    summary.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(summary)
}

/// Imports all audio items from Android `MediaStore` into the virtual
/// `"mediastore://audio"` folder (`FolderKind::Music`).
///
/// Unlike SAF folder scans, `MediaStore` does not supply sidecar `.lrc` URIs, so
/// the incremental fingerprint check compares only `(mtime_ms, size_bytes,
/// expected_media_type)` and stores `lrc_uri: None`. Falls back to MediaStore's
/// reported title/artist/album/duration if opening the `content://` fd fails.
#[cfg(target_os = "android")]
pub fn import_mediastore_music<R: Runtime>(
    app: &tauri::AppHandle<R>,
    db: &Database,
    art_cache: &ArtCache,
) -> Result<ScanSummary, String> {
    use std::os::unix::io::FromRawFd;
    use tauri_plugin_marcy_audio::MarcyAudioExt;

    let started = Instant::now();
    let folder = db.upsert_folder("mediastore://audio", "Android MediaStore", FolderKind::Music)?;
    emit_scan_progress(app, folder.id, &folder.name, FolderKind::Music, "listing", 0, 0);

    let entries = app
        .marcy_audio()
        .scan_mediastore_audio()
        .map_err(|e| e.to_string())?;
    let total = entries.len();
    emit_scan_progress(app, folder.id, &folder.name, FolderKind::Music, "scanning", 0, total);

    db.deduplicate_overlapping_tracks()?;
    let existing = db.get_folder_file_fingerprints(folder.id)?;
    let mut non_ms_index: HashMap<(String, u64), Vec<crate::db::NonMediaStoreFileKey>> =
        HashMap::new();
    for key in db.list_non_mediastore_file_keys()? {
        if key.size_bytes > 0 {
            non_ms_index
                .entry((key.lower_file_name.clone(), key.size_bytes))
                .or_default()
                .push(key);
        }
    }
    let mut sibling_audiobook_count_by_dir: HashMap<String, usize> = HashMap::new();
    for entry in &entries {
        let Some(dir_key) = normalized_parent_dir_key(entry.parent_dir.as_deref()) else {
            continue;
        };
        let override_audiobook = existing
            .get(&entry.uri)
            .is_some_and(|(_, _, _, _, ovr, _)| *ovr == Some(MediaType::Audiobook));
        if entry.is_audiobook || is_m4b_file(&entry.file_name) || override_audiobook {
            *sibling_audiobook_count_by_dir
                .entry(dir_key.to_string())
                .or_insert(0) += 1;
        }
    }

    let mut active_uris = HashSet::new();
    let mut summary = ScanSummary {
        folder_id: folder.id,
        ..Default::default()
    };
    let mut last_emit = Instant::now();

    for (idx, entry) in entries.into_iter().enumerate() {
        let processed = idx + 1;
        if entry.size_bytes > 0 {
            let ms_name = entry.file_name.to_ascii_lowercase();
            let dup_of_non_ms = non_ms_index
                .get(&(ms_name, entry.size_bytes))
                .is_some_and(|candidates| {
                    candidates.iter().any(|c| {
                        crate::db::is_mediastore_duplicate_match(
                            entry.parent_dir.as_deref(),
                            entry.duration_ms,
                            &entry.title,
                            &entry.artist,
                            c.lower_parent_dir.as_deref(),
                            c.duration_ms,
                            &c.lower_title,
                            &c.lower_artist,
                        )
                    })
                });
            if dup_of_non_ms {
                if existing.contains_key(&entry.uri) {
                    active_uris.insert(entry.uri.clone());
                }
                summary.skipped_unchanged += 1;
                if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
                    emit_scan_progress(
                        app,
                        folder.id,
                        &folder.name,
                        FolderKind::Music,
                        "scanning",
                        processed,
                        total,
                    );
                    last_emit = Instant::now();
                }
                continue;
            }
        }
        active_uris.insert(entry.uri.clone());
        let expected_media_type = classify_media_type(&entry.file_name, FolderKind::Music);
        let sibling_audiobook_count = normalized_parent_dir_key(entry.parent_dir.as_deref())
            .and_then(|dir_key| sibling_audiobook_count_by_dir.get(dir_key).copied())
            .unwrap_or(0);

        if let Some((prev_mtime, prev_size, _prev_lrc_uri, prev_kind, _prev_override, prev_ver)) =
            existing.get(&entry.uri)
        {
            if *prev_mtime == entry.last_modified_ms
                && *prev_size == entry.size_bytes
                && prev_kind.as_deref() == Some(FolderKind::Music.as_str())
                && *prev_ver == CURRENT_METADATA_VERSION
            {
                summary.skipped_unchanged += 1;
                if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
                    emit_scan_progress(
                        app,
                        folder.id,
                        &folder.name,
                        FolderKind::Music,
                        "scanning",
                        processed,
                        total,
                    );
                    last_emit = Instant::now();
                }
                continue;
            }
        }

        let mut parsed = match app.marcy_audio().open_file_fd(entry.uri.clone()) {
            Ok(fd) if fd >= 0 => {
                let file = unsafe { File::from_raw_fd(fd) };
                parse_audio_stream(BufReader::new(file), &entry.file_name, FolderKind::Music, art_cache)
            }
            _ => ParsedAudioMeta {
                media_type: expected_media_type,
                title: entry.title.clone(),
                artist: entry.artist.clone(),
                album_artist: entry.artist.clone(),
                album: entry.album.clone(),
                track_no: None,
                disc_no: None,
                duration_ms: entry.duration_ms,
                art_hash: None,
                chapters: Vec::new(),
                genre: None,
                mp4_media_type_is_audiobook: false,
                tag_series: None,
                tag_series_index: None,
            },
        };

        if parsed.duration_ms == 0 {
            parsed.duration_ms = entry.duration_ms;
        }
        let resolved = resolve_track_metadata(
            &parsed,
            FolderKind::Music,
            &entry.file_name,
            entry.parent_dir.as_deref(),
            entry.is_audiobook,
            sibling_audiobook_count,
        );

        summary.chapters_extracted += parsed.chapters.len();
        summary.scanned_files += 1;

        db.upsert_track_with_chapters(
            &NewTrackInput {
                folder_id: folder.id,
                uri: entry.uri,
                file_name: entry.file_name,
                media_type: resolved.media_type,
                title: resolved.title,
                artist: parsed.artist,
                album_artist: parsed.album_artist,
                album: parsed.album,
                track_no: parsed.track_no,
                disc_no: parsed.disc_no,
                duration_ms: parsed.duration_ms,
                art_hash: parsed.art_hash,
                mtime: entry.last_modified_ms,
                size_bytes: entry.size_bytes,
                lrc_uri: None,
                series: resolved.series,
                series_index: resolved.series_index,
                subtitle: resolved.subtitle,
                parent_dir: entry.parent_dir,
                scanned_folder_kind: FolderKind::Music,
                metadata_version: CURRENT_METADATA_VERSION,
            },
            &parsed.chapters,
        )?;

        if idx == 0 || processed == total || last_emit.elapsed() >= Duration::from_millis(200) {
            emit_scan_progress(
                app,
                folder.id,
                &folder.name,
                FolderKind::Music,
                "scanning",
                processed,
                total,
            );
            last_emit = Instant::now();
        }
        if summary.scanned_files % 20 == 0 {
            let _ = app.emit("marcy://library-updated", ());
        }
    }

    emit_scan_progress(app, folder.id, &folder.name, FolderKind::Music, "indexing", total, total);
    db.deduplicate_overlapping_tracks()?;
    summary.removed_files = db.delete_missing_folder_tracks(folder.id, &active_uris)?;
    if summary.scanned_files > 0 {
        reconcile_persisted_folder_series(db, folder.id, FolderKind::Music)?;
    }
    db.touch_folder_scanned(folder.id)?;
    db.rebuild_search_index()?;
    let _ = app.emit("marcy://library-updated", ());
    emit_scan_progress(app, folder.id, &folder.name, FolderKind::Music, "done", total, total);
    summary.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(summary)
}

/// Builds minimal filename-derived metadata when an Android SAF document fd cannot
/// be opened for tag probing.
#[cfg(target_os = "android")]
fn fallback_meta(file_name: &str, folder_kind: FolderKind) -> ParsedAudioMeta {
    let title = clean_fallback_title(file_name);
    ParsedAudioMeta {
        media_type: classify_media_type(file_name, folder_kind),
        title,
        artist: "Unknown Artist".to_string(),
        album_artist: "Unknown Artist".to_string(),
        album: "Unknown Album".to_string(),
        track_no: None,
        disc_no: None,
        duration_ms: 0,
        art_hash: None,
        chapters: Vec::new(),
        genre: None,
        mp4_media_type_is_audiobook: false,
        tag_series: None,
        tag_series_index: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    fn write_minimal_wav(path: &Path, duration_samples: u32) {
        let mut f = File::create(path).unwrap();
        let data_size = duration_samples * 2;
        let riff_size = 36 + data_size;
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
        f.write_all(&44100u32.to_le_bytes()).unwrap();
        f.write_all(&88200u32.to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_size.to_le_bytes()).unwrap();
        let zeros = vec![0u8; data_size as usize];
        f.write_all(&zeros).unwrap();
    }

    #[test]
    fn incremental_scan_skips_unchanged_and_removes_deleted() {
        let dir = tempdir().unwrap();
        let music_dir = dir.path().join("music");
        let art_dir = dir.path().join("art");
        std::fs::create_dir_all(&music_dir).unwrap();

        let song1 = music_dir.join("vampire_queen.wav");
        let song2 = music_dir.join("nightosphere.wav");
        let lrc1 = music_dir.join("vampire_queen.lrc");
        write_minimal_wav(&song1, 44100);
        write_minimal_wav(&song2, 44100);
        std::fs::write(&lrc1, "[00:00.00]Everything stays\n").unwrap();

        let db = Database::open_in_memory().unwrap();
        let art_cache = ArtCache::new(art_dir).unwrap();
        let folder = db
            .upsert_folder(&music_dir.to_string_lossy(), "Music", FolderKind::Music)
            .unwrap();

        let first = scan_desktop_directory(&db, &art_cache, folder.id, &music_dir, FolderKind::Music)
            .unwrap();
        assert_eq!(first.scanned_files, 2);
        assert_eq!(first.skipped_unchanged, 0);
        assert_eq!(first.removed_files, 0);

        let tracks = db.list_tracks(Some(MediaType::Music)).unwrap();
        assert_eq!(tracks.len(), 2);
        let vq = tracks.iter().find(|t| t.file_name == "vampire_queen.wav").unwrap();
        assert!(vq.lrc_uri.is_some());

        // Rescan with no edits -> skips both
        let second =
            scan_desktop_directory(&db, &art_cache, folder.id, &music_dir, FolderKind::Music)
                .unwrap();
        assert_eq!(second.scanned_files, 0);
        assert_eq!(second.skipped_unchanged, 2);

        // Delete song2 -> removes missing row
        std::fs::remove_file(&song2).unwrap();
        let third =
            scan_desktop_directory(&db, &art_cache, folder.id, &music_dir, FolderKind::Music)
                .unwrap();
        assert_eq!(third.removed_files, 1);
        assert_eq!(db.list_tracks(Some(MediaType::Music)).unwrap().len(), 1);
    }

    #[test]
    fn chapter_end_timestamps_and_sorting() {
        let chapters = build_chapter_records(
            vec![
                (120_000, "Chapter Two".to_string()),
                (0, "Prologue".to_string()),
                (300_000, "".to_string()),
            ],
            600_000,
        );
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[0].title, "Prologue");
        assert_eq!(chapters[0].start_ms, 0);
        assert_eq!(chapters[0].end_ms, 120_000);
        assert_eq!(chapters[1].title, "Chapter Two");
        assert_eq!(chapters[1].end_ms, 300_000);
        assert_eq!(chapters[2].title, "Chapter 02");
        assert_eq!(chapters[2].end_ms, 600_000);
    }

    #[test]
    fn scans_m4b_mp4_audiobook_with_clean_title() {
        let dir = tempdir().unwrap();
        let book_dir = dir.path().join("books");
        let art_dir = dir.path().join("art");
        std::fs::create_dir_all(&book_dir).unwrap();

        let book_path = book_dir.join("Dune.m4b.mp4");
        std::fs::write(&book_path, b"not-a-valid-mp4-container").unwrap();

        let db = Database::open_in_memory().unwrap();
        let art_cache = ArtCache::new(art_dir).unwrap();
        let folder = db
            .upsert_folder(&book_dir.to_string_lossy(), "Audiobooks", FolderKind::Audiobook)
            .unwrap();

        let summary =
            scan_desktop_directory(&db, &art_cache, folder.id, &book_dir, FolderKind::Audiobook)
                .unwrap();
        assert_eq!(summary.scanned_files, 1);

        let books = db.list_tracks(Some(MediaType::Audiobook)).unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].title, "Dune");
        assert_eq!(books[0].media_type, MediaType::Audiobook);
    }

    #[test]
    fn reclassifies_unchanged_tracks_when_folder_kind_changes() {
        let dir = tempdir().unwrap();
        let folder_dir = dir.path().join("Chill");
        let art_dir = dir.path().join("art");
        std::fs::create_dir_all(&folder_dir).unwrap();

        let song_path = folder_dir.join("Marcy Song.wav");
        let m4b_path = folder_dir.join("Bonus Book.m4b.mp4");
        write_minimal_wav(&song_path, 44100);
        std::fs::write(&m4b_path, b"not-a-valid-mp4-container").unwrap();

        let db = Database::open_in_memory().unwrap();
        let art_cache = ArtCache::new(art_dir).unwrap();

        // Initially added under Audiobook -> both indexed as audiobook
        let folder = db
            .upsert_folder(&folder_dir.to_string_lossy(), "Chill", FolderKind::Audiobook)
            .unwrap();
        scan_desktop_directory(&db, &art_cache, folder.id, &folder_dir, FolderKind::Audiobook)
            .unwrap();
        assert_eq!(db.list_tracks(Some(MediaType::Audiobook)).unwrap().len(), 2);
        assert!(db.list_tracks(Some(MediaType::Music)).unwrap().is_empty());

        // Switching folder kind to Music immediately reclassifies songs & keeps .m4b.mp4 as Audiobook
        let updated_folder = db.set_folder_kind(folder.id, FolderKind::Music).unwrap();
        assert_eq!(updated_folder.kind, FolderKind::Music);
        let music = db.list_tracks(Some(MediaType::Music)).unwrap();
        let books = db.list_tracks(Some(MediaType::Audiobook)).unwrap();
        assert_eq!(music.len(), 1);
        assert_eq!(music[0].file_name, "Marcy Song.wav");
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].file_name, "Bonus Book.m4b.mp4");

        // FTS5 index reflects updated classification too
        let search = db.search_grouped("Marcy").unwrap();
        assert_eq!(search.songs.len(), 1);
        assert!(search.audiobooks.is_empty());

        // Re-adding via upsert_folder back to Audiobook + rescan with unchanged mtime/size updates back
        let reverted = db
            .upsert_folder(&folder_dir.to_string_lossy(), "Chill", FolderKind::Audiobook)
            .unwrap();
        assert_eq!(reverted.kind, FolderKind::Audiobook);
        let fp = db.get_folder_file_fingerprints(folder.id).unwrap();
        assert_eq!(fp.len(), 2);
        assert!(fp.values().all(|(_, _, _, _, ovr, _)| ovr.is_none()));
        assert_eq!(db.list_tracks(Some(MediaType::Audiobook)).unwrap().len(), 2);

        // Switching folder kind via scan_desktop_directory also forces rescan when scanned_folder_kind differs
        scan_desktop_directory(&db, &art_cache, folder.id, &folder_dir, FolderKind::Music)
            .unwrap();
        assert_eq!(db.list_tracks(Some(MediaType::Music)).unwrap().len(), 1);
    }

    #[test]
    fn incremental_scan_skips_multi_signal_audiobook_in_music_folder_without_reparse_loop() {
        let dir = tempdir().unwrap();
        let music_dir = dir.path().join("MixedMusic");
        let art_dir = dir.path().join("art");
        std::fs::create_dir_all(&music_dir).unwrap();

        let book1 = music_dir.join("1 Book One.m4b");
        // Write a valid WAV with header claiming >= 45 minutes? Instead keep file small:
        // write a 1-second wav and a sibling .m4b; better yet, verify header duration
        // with a sparse/small FLAC or verify via 45-min sample rate? No, WAV at 100 Hz sample rate!
        // 100 Hz * 2 bytes/sample * 2700 s = 540 KB, or 10 Hz * 2700 s = 54 KB!
        std::fs::write(&book1, b"not-a-valid-mp4-container").unwrap();
        let long_wav = music_dir.join("2 Book Two.wav");
        {
            let mut f = File::create(&long_wav).unwrap();
            let sample_rate: u32 = 10;
            let duration_secs: u32 = 2701; // 45m 01s >= 2_700_000 ms
            let samples = sample_rate * duration_secs;
            let data_size = samples * 2;
            let riff_size = 36 + data_size;
            f.write_all(b"RIFF").unwrap();
            f.write_all(&riff_size.to_le_bytes()).unwrap();
            f.write_all(b"WAVE").unwrap();
            f.write_all(b"fmt ").unwrap();
            f.write_all(&16u32.to_le_bytes()).unwrap();
            f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
            f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
            f.write_all(&sample_rate.to_le_bytes()).unwrap();
            f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
            f.write_all(&2u16.to_le_bytes()).unwrap();
            f.write_all(&16u16.to_le_bytes()).unwrap();
            f.write_all(b"data").unwrap();
            f.write_all(&data_size.to_le_bytes()).unwrap();
            f.write_all(&vec![0u8; data_size as usize]).unwrap();
        }

        let db = Database::open_in_memory().unwrap();
        let art_cache = ArtCache::new(art_dir).unwrap();
        let folder = db
            .upsert_folder(&music_dir.to_string_lossy(), "MixedMusic", FolderKind::Music)
            .unwrap();

        let first =
            scan_desktop_directory(&db, &art_cache, folder.id, &music_dir, FolderKind::Music)
                .unwrap();
        assert_eq!(first.scanned_files, 2);
        assert_eq!(first.skipped_unchanged, 0);

        let books = db.list_tracks(Some(MediaType::Audiobook)).unwrap();
        assert_eq!(
            books.len(),
            2,
            "expected both .m4b and long sibling .wav to classify as Audiobook"
        );

        let second =
            scan_desktop_directory(&db, &art_cache, folder.id, &music_dir, FolderKind::Music)
                .unwrap();
        assert_eq!(second.scanned_files, 0);
        assert_eq!(second.skipped_unchanged, 2);
    }

    #[test]
    fn normalized_parent_dir_key_excludes_missing_and_blank_dirs() {
        assert_eq!(normalized_parent_dir_key(None), None);
        assert_eq!(normalized_parent_dir_key(Some("")), None);
        assert_eq!(normalized_parent_dir_key(Some("   \t  ")), None);
        assert_eq!(
            normalized_parent_dir_key(Some("  Dungeon Crawler Carl  ")),
            Some("Dungeon Crawler Carl")
        );
    }

    #[test]
    fn reconcile_persisted_folder_series_backfills_without_changing_row_ids() {
        let db = Database::open_in_memory().unwrap();
        let folder = db
            .upsert_folder("/music", "Music", FolderKind::Music)
            .unwrap();

        let id1 = db
            .upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: "/music/DCC/book1.m4a".to_string(),
                    file_name: "book1.m4a".to_string(),
                    media_type: MediaType::Audiobook,
                    title: "Dungeon Crawler Carl".to_string(),
                    artist: "Matt Dinniman".to_string(),
                    album_artist: "Matt Dinniman".to_string(),
                    album: "Unknown Album".to_string(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 36_000_000,
                    art_hash: None,
                    mtime: 100,
                    size_bytes: 1000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Dungeon Crawler Carl A LitRPGG...".to_string()),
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
                    uri: "/music/DCC/book2.m4a".to_string(),
                    file_name: "book2.m4a".to_string(),
                    media_type: MediaType::Audiobook,
                    title: "Carl's Doomsday Scenario".to_string(),
                    artist: "Matt Dinniman".to_string(),
                    album_artist: "Matt Dinniman".to_string(),
                    album: "Unknown Album".to_string(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: 36_000_000,
                    art_hash: None,
                    mtime: 200,
                    size_bytes: 2000,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: Some("Dungeon Crawler Carl A LitRPGG...".to_string()),
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();

        reconcile_persisted_folder_series(&db, folder.id, FolderKind::Music).unwrap();

        let b1 = db.get_track(id1).unwrap().unwrap();
        let b2 = db.get_track(id2).unwrap().unwrap();
        assert_eq!(b1.id, id1);
        assert_eq!(b2.id, id2);
        assert_eq!(b1.series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(b2.series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(b1.metadata_version, CURRENT_METADATA_VERSION);
        assert_eq!(b2.metadata_version, CURRENT_METADATA_VERSION);
    }

    #[test]
    fn content_group_requires_series_index_in_id3_tag() {
        use lofty::config::WriteOptions;
        use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, TextInformationFrame};
        use lofty::tag::TagExt;
        use lofty::TextEncoding;
        use std::borrow::Cow;

        let dir = tempdir().unwrap();
        let art_cache = ArtCache::new(dir.path().join("art")).unwrap();

        // Two valid MPEG-1 Layer III frames (128 kbps, 44.1 kHz, 417 bytes each).
        let mut frame = vec![0u8; 417];
        frame[0] = 0xFF;
        frame[1] = 0xFB;
        frame[2] = 0x90;
        frame[3] = 0x00;
        let mut minimal_mp3 = Vec::with_capacity(frame.len() * 2);
        minimal_mp3.extend_from_slice(&frame);
        minimal_mp3.extend_from_slice(&frame);

        let mp3_no_idx = dir.path().join("standalone.mp3");
        std::fs::write(&mp3_no_idx, &minimal_mp3).unwrap();
        let mut id3_only_group = Id3v2Tag::default();
        id3_only_group.set_title("Standalone Book".to_string());
        id3_only_group.insert(Frame::Text(TextInformationFrame::new(
            FrameId::Valid(Cow::Borrowed("TIT1")),
            TextEncoding::UTF8,
            "Publisher Edition".to_string(),
        )));
        id3_only_group
            .save_to_path(&mp3_no_idx, WriteOptions::default())
            .unwrap();
        let meta_no_idx = parse_audio_stream(
            BufReader::new(File::open(&mp3_no_idx).unwrap()),
            "standalone.mp3",
            FolderKind::Audiobook,
            &art_cache,
        );
        assert_eq!(meta_no_idx.title, "Standalone Book");
        assert_eq!(meta_no_idx.tag_series_index, None);
        assert_eq!(meta_no_idx.tag_series, None);

        let mp3_with_idx = dir.path().join("book3.mp3");
        std::fs::write(&mp3_with_idx, &minimal_mp3).unwrap();
        let mut id3_with_idx = Id3v2Tag::default();
        id3_with_idx.set_title("Book Three".to_string());
        id3_with_idx.insert(Frame::Text(TextInformationFrame::new(
            FrameId::Valid(Cow::Borrowed("TIT1")),
            TextEncoding::UTF8,
            "Epic Saga".to_string(),
        )));
        id3_with_idx.insert_user_text("SERIES-PART".to_string(), "3".to_string());
        id3_with_idx
            .save_to_path(&mp3_with_idx, WriteOptions::default())
            .unwrap();
        let meta_with_idx = parse_audio_stream(
            BufReader::new(File::open(&mp3_with_idx).unwrap()),
            "book3.mp3",
            FolderKind::Audiobook,
            &art_cache,
        );
        assert_eq!(meta_with_idx.title, "Book Three");
        assert_eq!(meta_with_idx.tag_series_index, Some(3.0));
        assert_eq!(meta_with_idx.tag_series.as_deref(), Some("Epic Saga"));
    }
}
