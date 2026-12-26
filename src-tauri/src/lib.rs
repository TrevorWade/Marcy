//! Core Tauri library crate for Marcy (`marcy_lib`), shared by desktop (`src/main.rs`) and
//! Android (`#[cfg_attr(mobile, tauri::mobile_entry_point)]`).
//!
//! Responsibilities:
//! - Wires together the subsystems: `audio` (desktop & Android playback engines + DSP), `db`
//!   (SQLite library/queue/settings store), `importer` (desktop Spotify importer), `lyrics`,
//!   `queue`, and `scanner` (metadata, chapters, and cover `ArtCache`).
//! - Registers the asynchronous `marcy-art://` custom URI protocol to serve cached JPEG cover
//!   art with path-traversal validation delegated to `ArtCache::resolve_path`.
//! - Manages four shared `Arc` state singletons in `setup()`: `Database`, `ArtCache`,
//!   `SpotifyImporter`, and `PlayerController<Wry>`.
//! - Exposes all frontend IPC commands via `tauri::generate_handler!` and emits
//!   `marcy://library-updated` after mutating folder/library state.
//!
//! Cross-platform invariants:
//! - Android-only IPC commands (SAF permissions/battery optimization, MediaStore scans) run
//!   inside `spawn_blocking` to keep the async runtime responsive, while `engine.bind_events()`
//!   runs synchronously in `setup()` and spawns its own `"marcy-android-events"` thread.
//! - Desktop-only features (window show/center/focus, Spotify importer) are guarded by
//!   `#[cfg(desktop)]` or handled gracefully on non-Android/non-Windows platforms.

pub mod audio;
pub mod db;
pub mod importer;
pub mod lyrics;
pub mod queue;
pub mod scanner;

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, Wry};

use audio::{
    AudioTrackItem, EqConfig, EqPreset, MediaType, PermissionStatus, PersistedFolder,
    PlaybackSnapshot, PlayerController, RepeatMode,
};
use db::{
    AlbumSummary, ArtistSummary, AudiobookProgress, BookmarkRecord, ChapterRecord, Database,
    FolderKind, FolderRecord, GroupedSearchResults, ImporterSettings, RecentAudiobook, ScanSummary,
    SpotifyImportRecord, TrackRecord, UserPlaylistSummary,
};
use importer::{ImporterStatus, SpotifyImporter, SpotifyUrlPreview, UninstallImporterResult};
use queue::QueueSnapshot;
use scanner::ArtCache;

/// Basic application and host-platform metadata returned by `get_app_info`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub os: String,
    pub arch: String,
}

/// Returns Marcy's package version and target OS/architecture strings.
#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "Marcy".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

/// Checks audio/storage runtime permissions (Android invokes native plugin; desktop always grants).
#[tauri::command]
async fn check_storage_permissions(app: AppHandle<Wry>) -> Result<PermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || {
            audio::android::check_permissions(&app)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(audio::desktop::check_permissions())
    }
}

/// Requests audio/storage runtime permissions on Android; returns granted status on desktop.
#[tauri::command]
async fn request_storage_permissions(app: AppHandle<Wry>) -> Result<PermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || {
            audio::android::request_permissions(&app)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(audio::desktop::check_permissions())
    }
}

/// Returns whether Marcy is exempt from Android battery optimization (`true` on desktop).
#[tauri::command]
async fn check_battery_optimization(app: AppHandle<Wry>) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || {
            audio::android::check_battery_optimization(&app)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(true)
    }
}

/// Opens the Android system battery optimization settings screen (no-op on desktop).
#[tauri::command]
async fn open_battery_optimization_settings(app: AppHandle<Wry>) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || {
            audio::android::open_battery_optimization_settings(&app)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(())
    }
}

/// Opens the platform folder picker (SAF tree URI on Android, native directory dialog on desktop).
#[tauri::command]
async fn pick_folder(app: AppHandle<Wry>) -> Result<Option<PersistedFolder>, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || audio::android::pick_folder(&app))
            .await
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(audio::desktop::pick_folder())
    }
}

/// Lists playable audio files inside `tree_uri` without indexing them into SQLite.
#[tauri::command]
async fn list_folder_audio(
    app: AppHandle<Wry>,
    tree_uri: String,
) -> Result<Vec<AudioTrackItem>, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || {
            audio::android::list_folder_audio(&app, tree_uri)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        audio::desktop::list_folder_audio(&tree_uri)
    }
}

/// Queries Android's MediaStore for audio files; returns an error on non-Android platforms.
#[tauri::command]
async fn scan_mediastore_audio(app: AppHandle<Wry>) -> Result<Vec<AudioTrackItem>, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(move || {
            audio::android::scan_mediastore_audio(&app)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("MediaStore scan is only available on Android".to_string())
    }
}

/// Upserts a watched folder, runs a blocking library scan, and emits `marcy://library-updated`
/// both immediately after folder creation and after scan completion.
#[tauri::command]
async fn add_and_scan_folder(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
    uri_or_path: String,
    name: String,
    kind: FolderKind,
) -> Result<ScanSummary, String> {
    let folder = db.upsert_folder(&uri_or_path, &name, kind)?;
    let _ = app.emit("marcy://library-updated", ());
    let app_clone = app.clone();
    let db_clone = db.inner().clone();
    let art_clone = art_cache.inner().clone();
    let summary = tauri::async_runtime::spawn_blocking(move || {
        scanner::scan_folder(&app_clone, &db_clone, &art_clone, folder.id)
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("marcy://library-updated", ());
    Ok(summary)
}

/// Updates a folder's `FolderKind`, reclassifies its tracks, and emits `marcy://library-updated`.
#[tauri::command]
async fn set_folder_kind(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    folder_id: i64,
    kind: FolderKind,
) -> Result<FolderRecord, String> {
    let updated = db.set_folder_kind(folder_id, kind)?;
    let _ = app.emit("marcy://library-updated", ());
    Ok(updated)
}

/// Manually overrides a track's classification (`music` or `audiobook`), pinning
/// `media_type_override` so rescans and folder reclassifications preserve the choice.
#[tauri::command]
async fn set_track_media_type(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    track_id: i64,
    media_type: MediaType,
) -> Result<TrackRecord, String> {
    let updated = db.set_track_media_type(track_id, media_type)?;
    let _ = app.emit("marcy://library-updated", ());
    Ok(updated)
}

/// Stores custom cover art bytes in `ArtCache` (or clears when `None`/empty), updates
/// `folders.custom_art_hash`, and emits `marcy://library-updated`.
#[tauri::command]
async fn set_folder_custom_art(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
    folder_id: i64,
    image_bytes: Option<Vec<u8>>,
) -> Result<FolderRecord, String> {
    let hash_opt = match image_bytes {
        Some(bytes) if !bytes.is_empty() => {
            let art_clone = art_cache.inner().clone();
            let hash = tauri::async_runtime::spawn_blocking(move || art_clone.store_artwork(&bytes))
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Unsupported or unreadable image format".to_string())?;
            Some(hash)
        }
        _ => None,
    };
    let updated = db.set_folder_custom_art(folder_id, hash_opt.as_deref())?;
    let _ = app.emit("marcy://library-updated", ());
    Ok(updated)
}

/// Rescans a single folder by `folder_id` on a blocking thread.
#[tauri::command]
async fn scan_folder_cmd(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
    folder_id: i64,
) -> Result<ScanSummary, String> {
    let app_clone = app.clone();
    let db_clone = db.inner().clone();
    let art_clone = art_cache.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        scanner::scan_folder(&app_clone, &db_clone, &art_clone, folder_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Rescans all registered folders sequentially on a blocking thread, then emits `marcy://library-updated`.
#[tauri::command]
async fn scan_all_folders(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
) -> Result<Vec<ScanSummary>, String> {
    let folders = db.list_folders()?;
    let app_clone = app.clone();
    let db_clone = db.inner().clone();
    let art_clone = art_cache.inner().clone();
    let summaries = tauri::async_runtime::spawn_blocking(move || {
        let mut summaries = Vec::with_capacity(folders.len());
        for f in folders {
            summaries.push(scanner::scan_folder(
                &app_clone,
                &db_clone,
                &art_clone,
                f.id,
            )?);
        }
        Ok::<Vec<ScanSummary>, String>(summaries)
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = app.emit("marcy://library-updated", ());
    Ok(summaries)
}

/// Imports Android MediaStore music entries into SQLite and emits `marcy://library-updated`.
/// Returns an error on non-Android platforms.
#[tauri::command]
async fn import_mediastore_to_library(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
) -> Result<ScanSummary, String> {
    #[cfg(target_os = "android")]
    {
        let app_clone = app.clone();
        let db_clone = db.inner().clone();
        let art_clone = art_cache.inner().clone();
        let summary = tauri::async_runtime::spawn_blocking(move || {
            scanner::import_mediastore_music(&app_clone, &db_clone, &art_clone)
        })
        .await
        .map_err(|e| e.to_string())??;
        let _ = app.emit("marcy://library-updated", ());
        return Ok(summary);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, db, art_cache);
        Err("MediaStore import is only available on Android".to_string())
    }
}

#[tauri::command]
async fn list_folders(db: State<'_, Arc<Database>>) -> Result<Vec<FolderRecord>, String> {
    db.list_folders()
}

/// Removes a watched folder (cascading its tracks/imports in SQLite) and emits `marcy://library-updated`.
#[tauri::command]
async fn remove_folder(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    folder_id: i64,
) -> Result<(), String> {
    db.remove_folder(folder_id)?;
    let _ = app.emit("marcy://library-updated", ());
    Ok(())
}

#[tauri::command]
async fn get_library_tracks(
    db: State<'_, Arc<Database>>,
    media_type: Option<MediaType>,
) -> Result<Vec<TrackRecord>, String> {
    db.list_tracks(media_type)
}

#[tauri::command]
async fn get_library_artists(db: State<'_, Arc<Database>>) -> Result<Vec<ArtistSummary>, String> {
    db.list_artists()
}

#[tauri::command]
async fn get_library_albums(db: State<'_, Arc<Database>>) -> Result<Vec<AlbumSummary>, String> {
    db.list_albums()
}

#[tauri::command]
fn list_recently_played(
    db: State<'_, Arc<Database>>,
    limit: Option<usize>,
) -> Result<Vec<TrackRecord>, String> {
    db.list_recently_played(limit.unwrap_or(16))
}

#[tauri::command]
async fn get_track_chapters(
    db: State<'_, Arc<Database>>,
    track_id: i64,
) -> Result<Vec<ChapterRecord>, String> {
    db.get_chapters(track_id)
}

/// Runs a grouped anti-starvation FTS5 prefix search across songs, audiobooks, artists, and albums.
#[tauri::command]
async fn search_library(
    db: State<'_, Arc<Database>>,
    query: String,
) -> Result<GroupedSearchResults, String> {
    db.search_grouped(&query)
}

#[tauri::command]
async fn get_audiobook_progress(
    db: State<'_, Arc<Database>>,
    track_id: i64,
) -> Result<Option<AudiobookProgress>, String> {
    db.get_audiobook_progress(track_id)
}

#[tauri::command]
async fn save_audiobook_progress(
    db: State<'_, Arc<Database>>,
    track_id: i64,
    position_ms: u64,
    chapter_index: u32,
    playback_speed: f32,
) -> Result<AudiobookProgress, String> {
    db.save_audiobook_progress(track_id, position_ms, chapter_index, playback_speed)
}

#[tauri::command]
async fn list_recent_audiobooks(
    db: State<'_, Arc<Database>>,
    limit: Option<usize>,
) -> Result<Vec<RecentAudiobook>, String> {
    Ok(db.list_recent_audiobooks(limit.unwrap_or(10))?)
}

#[tauri::command]
async fn add_bookmark(
    db: State<'_, Arc<Database>>,
    track_id: i64,
    position_ms: u64,
    note: String,
) -> Result<BookmarkRecord, String> {
    db.add_bookmark(track_id, position_ms, &note)
}

#[tauri::command]
async fn list_bookmarks(
    db: State<'_, Arc<Database>>,
    track_id: i64,
) -> Result<Vec<BookmarkRecord>, String> {
    db.list_bookmarks(track_id)
}

#[tauri::command]
async fn delete_bookmark(db: State<'_, Arc<Database>>, bookmark_id: i64) -> Result<(), String> {
    db.delete_bookmark(bookmark_id)
}

#[tauri::command]
fn toggle_favorite(db: State<'_, Arc<Database>>, track_id: i64) -> Result<bool, String> {
    db.toggle_favorite(track_id)
}

#[tauri::command]
fn list_favorite_track_ids(db: State<'_, Arc<Database>>) -> Result<Vec<i64>, String> {
    db.list_favorite_track_ids()
}

#[tauri::command]
fn list_favorite_tracks(db: State<'_, Arc<Database>>) -> Result<Vec<TrackRecord>, String> {
    db.list_favorite_tracks()
}

#[tauri::command]
fn create_user_playlist(
    db: State<'_, Arc<Database>>,
    name: String,
    description: Option<String>,
) -> Result<UserPlaylistSummary, String> {
    db.create_user_playlist(&name, description.as_deref().unwrap_or(""))
}

#[tauri::command]
fn rename_user_playlist(
    db: State<'_, Arc<Database>>,
    playlist_id: i64,
    name: String,
) -> Result<UserPlaylistSummary, String> {
    db.rename_user_playlist(playlist_id, &name)
}

#[tauri::command]
fn delete_user_playlist(db: State<'_, Arc<Database>>, playlist_id: i64) -> Result<(), String> {
    db.delete_user_playlist(playlist_id)
}

/// Saves custom cover art in `ArtCache` (or clears when `None`/empty) for a user playlist.
#[tauri::command]
async fn set_user_playlist_custom_art(
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
    playlist_id: i64,
    image_bytes: Option<Vec<u8>>,
) -> Result<UserPlaylistSummary, String> {
    let hash_opt = match image_bytes {
        Some(bytes) if !bytes.is_empty() => {
            let art_clone = art_cache.inner().clone();
            let hash = tauri::async_runtime::spawn_blocking(move || art_clone.store_artwork(&bytes))
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Unsupported or unreadable image format".to_string())?;
            Some(hash)
        }
        _ => None,
    };
    db.set_user_playlist_custom_art(playlist_id, hash_opt.as_deref())
}

#[tauri::command]
fn list_user_playlists(db: State<'_, Arc<Database>>) -> Result<Vec<UserPlaylistSummary>, String> {
    db.list_user_playlists()
}

#[tauri::command]
fn get_user_playlist_tracks(
    db: State<'_, Arc<Database>>,
    playlist_id: i64,
) -> Result<Vec<TrackRecord>, String> {
    db.get_user_playlist_tracks(playlist_id)
}

#[tauri::command]
fn add_track_to_playlist(
    db: State<'_, Arc<Database>>,
    playlist_id: i64,
    track_id: i64,
) -> Result<bool, String> {
    db.add_track_to_playlist(playlist_id, track_id)
}

#[tauri::command]
fn remove_track_from_playlist(
    db: State<'_, Arc<Database>>,
    playlist_id: i64,
    track_id: i64,
) -> Result<(), String> {
    db.remove_track_from_playlist(playlist_id, track_id)
}

#[tauri::command]
fn reorder_playlist_track(
    db: State<'_, Arc<Database>>,
    playlist_id: i64,
    from_index: usize,
    to_index: usize,
) -> Result<(), String> {
    db.reorder_playlist_track(playlist_id, from_index, to_index)
}

#[tauri::command]
async fn play_track_at(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    tracks: Vec<AudioTrackItem>,
    index: usize,
    start_pos_ms: Option<u64>,
) -> Result<PlaybackSnapshot, String> {
    controller.set_tracks_and_play(tracks, index, start_pos_ms)
}

#[tauri::command]
async fn player_play(
    controller: State<'_, Arc<PlayerController<Wry>>>,
) -> Result<PlaybackSnapshot, String> {
    controller.play()
}

#[tauri::command]
async fn player_pause(
    controller: State<'_, Arc<PlayerController<Wry>>>,
) -> Result<PlaybackSnapshot, String> {
    controller.pause()
}

#[tauri::command]
async fn player_next(
    controller: State<'_, Arc<PlayerController<Wry>>>,
) -> Result<PlaybackSnapshot, String> {
    controller.next()
}

#[tauri::command]
async fn player_previous(
    controller: State<'_, Arc<PlayerController<Wry>>>,
) -> Result<PlaybackSnapshot, String> {
    controller.previous()
}

#[tauri::command]
async fn player_seek(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    position_ms: u64,
) -> Result<PlaybackSnapshot, String> {
    controller.seek(position_ms)
}

#[tauri::command]
async fn player_set_volume(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    volume: f32,
) -> Result<PlaybackSnapshot, String> {
    controller.set_volume(volume)
}

#[tauri::command]
async fn player_set_speed(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    speed: f32,
) -> Result<PlaybackSnapshot, String> {
    controller.set_speed(speed)
}

#[tauri::command]
async fn player_set_crossfade(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    duration_ms: u32,
) -> Result<PlaybackSnapshot, String> {
    controller.set_crossfade_ms(duration_ms)
}

#[tauri::command]
async fn player_set_eq(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    config: EqConfig,
    preset_name: Option<String>,
) -> Result<PlaybackSnapshot, String> {
    controller.set_eq_with_preset(config, preset_name)
}

#[tauri::command]
fn list_eq_presets(db: State<'_, Arc<Database>>) -> Result<Vec<EqPreset>, String> {
    db.list_eq_presets()
}

#[tauri::command]
fn save_eq_preset(
    db: State<'_, Arc<Database>>,
    name: String,
    preamp_db: f32,
    bands_db: [f32; 10],
) -> Result<Vec<EqPreset>, String> {
    db.save_eq_preset(&name, preamp_db, bands_db)
}

#[tauri::command]
fn delete_eq_preset(
    db: State<'_, Arc<Database>>,
    name: String,
) -> Result<Vec<EqPreset>, String> {
    db.delete_eq_preset(&name)
}

/// Resolves synced/plain lyrics via local LRC files, SQLite cache, or remote fetch.
#[tauri::command]
async fn get_track_lyrics(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    track_uri: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    media_type: MediaType,
    force_refresh: Option<bool>,
) -> Result<lyrics::LyricsResult, String> {
    lyrics::resolve_lyrics(
        &app,
        db.inner(),
        track_uri,
        title,
        artist,
        album,
        duration_ms,
        media_type,
        force_refresh.unwrap_or(false),
    )
    .await
}

#[tauri::command]
fn clear_track_lyrics_cache(
    db: State<'_, Arc<Database>>,
    track_uri: String,
) -> Result<(), String> {
    db.delete_cached_lyrics(&track_uri)
}

#[tauri::command]
fn get_playback_state(controller: State<'_, Arc<PlayerController<Wry>>>) -> PlaybackSnapshot {
    controller.get_snapshot()
}

#[tauri::command]
async fn queue_play_context(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    tracks: Vec<AudioTrackItem>,
    index: usize,
    shuffle: bool,
    context_label: String,
    start_pos_ms: Option<u64>,
) -> Result<PlaybackSnapshot, String> {
    controller.play_context(tracks, index, shuffle, context_label, start_pos_ms)
}

#[tauri::command]
async fn queue_shuffle_all(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    tracks: Vec<AudioTrackItem>,
    context_label: String,
) -> Result<PlaybackSnapshot, String> {
    controller.shuffle_all(tracks, context_label)
}

#[tauri::command]
fn queue_get_state(controller: State<'_, Arc<PlayerController<Wry>>>) -> QueueSnapshot {
    controller.get_queue_snapshot()
}

#[tauri::command]
fn queue_add_next(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    track: AudioTrackItem,
) -> Result<QueueSnapshot, String> {
    controller.enqueue_next(track)
}

#[tauri::command]
fn queue_add_end(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    track: AudioTrackItem,
) -> Result<QueueSnapshot, String> {
    controller.enqueue_end(track)
}

#[tauri::command]
fn queue_reorder(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    from_idx: usize,
    to_idx: usize,
) -> Result<QueueSnapshot, String> {
    controller.reorder_up_next(from_idx, to_idx)
}

#[tauri::command]
fn queue_remove(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    index: usize,
) -> Result<QueueSnapshot, String> {
    controller.remove_up_next(index)
}

#[tauri::command]
fn queue_promote_to_user_queue(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    index: usize,
) -> Result<QueueSnapshot, String> {
    controller.promote_to_user_queue(index)
}

#[tauri::command]
fn queue_clear_user_queue(controller: State<'_, Arc<PlayerController<Wry>>>) -> QueueSnapshot {
    controller.clear_user_queue()
}

#[tauri::command]
async fn queue_jump_to(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    index: usize,
) -> Result<PlaybackSnapshot, String> {
    controller.jump_to_up_next(index)
}

#[tauri::command]
fn queue_set_shuffle(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    enabled: bool,
) -> QueueSnapshot {
    controller.set_shuffle(enabled)
}

#[tauri::command]
fn queue_set_repeat(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    mode: RepeatMode,
) -> QueueSnapshot {
    controller.set_repeat(mode)
}

#[tauri::command]
async fn check_importer_status(app: AppHandle<Wry>) -> Result<ImporterStatus, String> {
    tauri::async_runtime::spawn_blocking(move || importer::check_importer_status(&app))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn install_importer_tools(
    app: AppHandle<Wry>,
    importer: State<'_, Arc<SpotifyImporter>>,
) -> Result<ImporterStatus, String> {
    importer::install_importer_tools(app, importer.inner().clone()).await
}

#[tauri::command]
async fn uninstall_importer_tools(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    importer: State<'_, Arc<SpotifyImporter>>,
) -> Result<UninstallImporterResult, String> {
    importer::uninstall_importer_tools(app, db.inner().clone(), importer.inner().clone()).await
}

#[tauri::command]
fn get_importer_settings(db: State<'_, Arc<Database>>) -> Result<ImporterSettings, String> {
    db.get_importer_settings()
}

#[tauri::command]
fn save_importer_settings(
    db: State<'_, Arc<Database>>,
    settings: ImporterSettings,
) -> Result<ImporterSettings, String> {
    db.save_importer_settings(&settings)
}

#[tauri::command]
fn list_spotify_imports(db: State<'_, Arc<Database>>) -> Result<Vec<SpotifyImportRecord>, String> {
    importer::list_imports(&db)
}

#[tauri::command]
async fn preview_spotify_url(
    db: State<'_, Arc<Database>>,
    url: String,
) -> Result<SpotifyUrlPreview, String> {
    importer::preview_spotify_url(db.inner(), &url).await
}

#[tauri::command]
async fn start_spotify_import(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
    importer: State<'_, Arc<SpotifyImporter>>,
    url: String,
) -> Result<u64, String> {
    importer::start_spotify_import(
        app,
        db.inner().clone(),
        art_cache.inner().clone(),
        importer.inner().clone(),
        url,
        None,
    )
    .await
}

/// Triggers a rescan/re-import for a folder previously linked in `spotify_imports`.
/// Returns an error if `folder_id` has no associated Spotify import record.
#[tauri::command]
async fn resync_spotify_folder(
    app: AppHandle<Wry>,
    db: State<'_, Arc<Database>>,
    art_cache: State<'_, Arc<ArtCache>>,
    importer: State<'_, Arc<SpotifyImporter>>,
    folder_id: i64,
) -> Result<u64, String> {
    let rec = db
        .find_spotify_import_by_folder(folder_id)?
        .ok_or_else(|| "This playlist is not linked to a Spotify URL.".to_string())?;
    importer::start_spotify_import(
        app,
        db.inner().clone(),
        art_cache.inner().clone(),
        importer.inner().clone(),
        rec.spotify_url,
        Some(folder_id),
    )
    .await
}

#[tauri::command]
fn cancel_spotify_import(importer: State<'_, Arc<SpotifyImporter>>) -> Result<bool, String> {
    importer::cancel_spotify_import(&importer)
}

#[tauri::command]
async fn read_clipboard_text() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(importer::read_clipboard_text)
        .await
        .map_err(|e| e.to_string())?
}

/// Builds and runs the Tauri application, registering plugins, the `marcy-art://` protocol,
/// managed backend state, IPC commands, and platform lifecycle hooks.
///
/// Android builds invoke this via `#[cfg_attr(mobile, tauri::mobile_entry_point)]`.
/// Desktop builds invoke it from `src/main.rs`.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_marcy_audio::init())
        // Async custom protocol serving cached cover JPEGs (`marcy-art://<hash>[.jpg]`, where
        // `ArtCache::store_artwork` writes 32-hex truncated SHA-256 keys).
        // Security boundary: `ArtCache::resolve_path` enforces non-empty ASCII hex hashes
        // (max 64 chars, optional trailing `.jpg`) joined directly under the cache root,
        // rejecting path-traversal segments (`..`, slashes, etc.) with HTTP 404.
        .register_asynchronous_uri_scheme_protocol("marcy-art", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let raw_path = request.uri().path().trim_start_matches('/').to_string();
            tauri::async_runtime::spawn_blocking(move || {
                let bytes = app
                    .try_state::<Arc<ArtCache>>()
                    .and_then(|cache| cache.resolve_path(&raw_path))
                    .and_then(|file_path| std::fs::read(file_path).ok());

                let resp = match bytes {
                    // Content-addressed by hash, so clients can cache responses immutably.
                    Some(body) => tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", "image/jpeg")
                        .header("Cache-Control", "public, max-age=31536000, immutable")
                        .body(body),
                    None => tauri::http::Response::builder()
                        .status(404)
                        .body(Vec::new()),
                };

                let response = resp.unwrap_or_else(|_| {
                    let mut fallback = tauri::http::Response::new(Vec::new());
                    *fallback.status_mut() = tauri::http::StatusCode::INTERNAL_SERVER_ERROR;
                    fallback
                });
                responder.respond(response);
            });
        })
        .setup(|app| {
            // Ensure the desktop window is restored, centered, and focused even if relaunched minimized.
            #[cfg(desktop)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.center();
                let _ = window.show();
                let _ = window.set_focus();
            }

            let app_handle = app.handle().clone();

            // Persistent library/queue/settings DB goes in `app_data_dir`; regenerable cover
            // JPEGs go in `app_cache_dir` so OS cache eviction never destroys user data.
            let data_dir = app
                .path()
                .app_data_dir()
                .map_err(|e| format!("Failed to resolve app_data_dir: {e}"))?;
            let cache_dir = app
                .path()
                .app_cache_dir()
                .map_err(|e| format!("Failed to resolve app_cache_dir: {e}"))?;

            let db = Arc::new(Database::open(&data_dir.join("marcy.db"))?);
            let art_cache = Arc::new(ArtCache::new(cache_dir.join("art"))?);

            app.manage(db.clone());
            app.manage(art_cache);
            app.manage(Arc::new(SpotifyImporter::new()));

            #[cfg(target_os = "android")]
            let backend: Arc<dyn audio::AudioBackend> = {
                let engine = Arc::new(audio::android::AndroidAudioEngine::new(app_handle.clone()));
                // Keep startup resilient if native event listener binding fails; log for diagnostics.
                if let Err(e) = engine.bind_events() {
                    eprintln!("[Marcy] Warning: failed to bind Android audio events: {e}");
                }
                engine
            };

            #[cfg(not(target_os = "android"))]
            let backend: Arc<dyn audio::AudioBackend> =
                Arc::new(audio::desktop::DesktopAudioEngine::new(app_handle.clone()));

            // Wire `Database` into `PlayerController` so persisted queue/EQ/crossfade/speed
            // settings hydrate at startup and auto-save on state transitions.
            let controller =
                Arc::new(PlayerController::new(backend, Some(app_handle)).with_db(db));
            app.manage(controller);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // App info & Android permissions
            get_app_info,
            check_storage_permissions,
            request_storage_permissions,
            check_battery_optimization,
            open_battery_optimization_settings,
            // Folder picking, library indexing & search
            pick_folder,
            list_folder_audio,
            scan_mediastore_audio,
            add_and_scan_folder,
            set_folder_kind,
            set_track_media_type,
            set_folder_custom_art,
            scan_folder_cmd,
            scan_all_folders,
            import_mediastore_to_library,
            list_folders,
            remove_folder,
            get_library_tracks,
            get_library_artists,
            get_library_albums,
            list_recently_played,
            get_track_chapters,
            search_library,
            // Audiobook progress & bookmarks
            get_audiobook_progress,
            save_audiobook_progress,
            list_recent_audiobooks,
            add_bookmark,
            list_bookmarks,
            delete_bookmark,
            // Favorites ("Liked Songs") & editable user playlists
            toggle_favorite,
            list_favorite_track_ids,
            list_favorite_tracks,
            create_user_playlist,
            rename_user_playlist,
            delete_user_playlist,
            set_user_playlist_custom_art,
            list_user_playlists,
            get_user_playlist_tracks,
            add_track_to_playlist,
            remove_track_from_playlist,
            reorder_playlist_track,
            // Playback transport, DSP/EQ presets & lyrics
            play_track_at,
            player_play,
            player_pause,
            player_next,
            player_previous,
            player_seek,
            player_set_volume,
            player_set_speed,
            player_set_crossfade,
            player_set_eq,
            list_eq_presets,
            save_eq_preset,
            delete_eq_preset,
            get_track_lyrics,
            clear_track_lyrics_cache,
            get_playback_state,
            // Queue management
            queue_play_context,
            queue_shuffle_all,
            queue_get_state,
            queue_add_next,
            queue_add_end,
            queue_reorder,
            queue_remove,
            queue_promote_to_user_queue,
            queue_clear_user_queue,
            queue_jump_to,
            queue_set_shuffle,
            queue_set_repeat,
            // Desktop Spotify importer & clipboard helper
            check_importer_status,
            install_importer_tools,
            uninstall_importer_tools,
            get_importer_settings,
            save_importer_settings,
            list_spotify_imports,
            preview_spotify_url,
            start_spotify_import,
            resync_spotify_folder,
            cancel_spotify_import,
            read_clipboard_text,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        // Terminate any active Spotify importer subprocesses cleanly on shutdown.
        if let RunEvent::Exit = event {
            if let Some(imp) = app_handle.try_state::<Arc<importer::SpotifyImporter>>() {
                let _ = importer::cancel_spotify_import(&imp);
            }
        }
        // On Android, recreate the WebView window bound to the requested Activity ID after
        // process/activity re-entry (e.g., tapping the media notification).
        #[cfg(target_os = "android")]
        if let RunEvent::ActivityRequested { activity_id, .. } = event {
            let _ = tauri::WebviewWindowBuilder::new(
                app_handle,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .activity_id(activity_id)
            .build();
        }
    });
}
