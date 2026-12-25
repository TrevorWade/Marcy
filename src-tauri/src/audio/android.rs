//! Android [`AudioBackend`] implementation and storage/permission bridge.
//!
//! Compiled only under `#[cfg(target_os = "android")]`. Unlike [`super::desktop`] — which runs
//! `symphonia` decoding, `cpal` output, WSOLA time-stretching, biquad EQ, and dual-deck
//! crossfading directly in Rust — this module delegates all playback, DSP, audio focus,
//! foreground-service management, and MediaSession/Bluetooth controls to the native Kotlin
//! plugin (`tauri_plugin_marcy_audio`).
//!
//! Cross-layer callers/consumers:
//! - [`super::PlayerController`] calls [`AudioBackend`] methods on `AndroidAudioEngine`.
//! - Native Kotlin callbacks enter via `register_event_listener` and are marshaled onto the
//!   dedicated `"marcy-android-events"` thread before reaching `PlayerController`.
//! - Tauri IPC permission/scanning commands call the module-level helper functions here.
//!
//! Invariant: tracks are identified by SAF or MediaStore `content://` URIs rather than raw
//! filesystem paths.

use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_marcy_audio::{
    AudioFileEntry, EqRequest, LoadTrackRequest, MarcyAudioExt, NativeAudioEvent,
};

use super::{
    AudioBackend, AudioEvent, AudioTrackItem, EqConfig, MediaType, PermissionStatus,
    PersistedFolder, PlaybackStatus, PlayerController, RemoteCommand,
};

/// Thin [`AudioBackend`] adapter that forwards commands to `tauri_plugin_marcy_audio`.
pub struct AndroidAudioEngine<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> AndroidAudioEngine<R> {
    /// Creates a new Android audio backend bound to `app`.
    ///
    /// Call [`Self::bind_events`] during app setup so native plugin callbacks reach the
    /// managed `Arc<PlayerController<R>>` state.
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }

    /// Subscribes to native Kotlin audio events and forwards them to `PlayerController`.
    ///
    /// Spawns a dedicated FIFO thread (`"marcy-android-events"`) to decouple event handling
    /// from the Android Main/UI thread. Returns an error if thread creation or plugin
    /// listener registration fails.
    pub fn bind_events(&self) -> Result<(), String> {
        let app_handle = self.app.clone();
        let (tx, rx) = std::sync::mpsc::channel::<AudioEvent>();

        // Native Kotlin plugin triggers callbacks synchronously on Android's Main/UI thread.
        // Dispatching onto a dedicated FIFO worker thread prevents self-deadlock when
        // PlayerController calls back into run_mobile_plugin (e.g. during crossfade transitions,
        // track completion, or Bluetooth remote commands).
        std::thread::Builder::new()
            .name("marcy-android-events".to_string())
            .spawn(move || {
                while let Ok(mapped) = rx.recv() {
                    // Use try_state so events arriving before Tauri manages the controller are ignored.
                    if let Some(controller) = app_handle.try_state::<Arc<PlayerController<R>>>() {
                        controller.handle_backend_event(mapped);
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn Android audio event thread: {e}"))?;

        self.app
            .marcy_audio()
            .register_event_listener(move |evt: NativeAudioEvent| {
                if let Some(mapped) = map_native_event(evt) {
                    let _ = tx.send(mapped);
                }
            })
            .map_err(|e| e.to_string())
    }
}

impl<R: Runtime> AudioBackend for AndroidAudioEngine<R> {
    /// Loads `track` (`content://` URI) in the native plugin and starts at `start_pos_ms` ms.
    fn load_and_play(&self, track: AudioTrackItem, start_pos_ms: u64) -> Result<(), String> {
        self.app
            .marcy_audio()
            .load_and_play(to_load_request(track, start_pos_ms))
            .map_err(|e| e.to_string())
    }

    /// Stages (or clears) the upcoming track for native crossfading/gapless transition.
    fn stage_next(&self, track: Option<AudioTrackItem>) -> Result<(), String> {
        self.app
            .marcy_audio()
            .stage_next(track.map(|t| to_load_request(t, 0)))
            .map_err(|e| e.to_string())
    }

    fn play(&self) -> Result<(), String> {
        self.app.marcy_audio().play().map_err(|e| e.to_string())
    }

    fn pause(&self) -> Result<(), String> {
        self.app.marcy_audio().pause().map_err(|e| e.to_string())
    }

    /// Seeks the native player to `pos_ms` milliseconds.
    fn seek(&self, pos_ms: u64) -> Result<(), String> {
        self.app.marcy_audio().seek(pos_ms).map_err(|e| e.to_string())
    }

    /// Sets linear output gain (`0.0..=1.0`).
    fn set_volume(&self, gain: f32) -> Result<(), String> {
        self.app
            .marcy_audio()
            .set_volume(gain)
            .map_err(|e| e.to_string())
    }

    /// Sets playback speed multiplier (`0.5..=3.0`).
    fn set_speed(&self, rate: f32) -> Result<(), String> {
        self.app
            .marcy_audio()
            .set_speed(rate)
            .map_err(|e| e.to_string())
    }

    /// Sets effective crossfade duration in milliseconds (`0` disables crossfade).
    fn set_crossfade_ms(&self, duration_ms: u32) -> Result<(), String> {
        self.app
            .marcy_audio()
            .set_crossfade_ms(duration_ms)
            .map_err(|e| e.to_string())
    }

    /// Forwards 10-band EQ config (`preamp_db` and `bands_db` in dB) to the native plugin.
    fn set_eq(&self, config: EqConfig) -> Result<(), String> {
        self.app
            .marcy_audio()
            .set_eq(EqRequest {
                enabled: config.enabled,
                preamp_db: config.preamp_db,
                // Plugin DTO expects a Vec rather than a fixed-size [f32; 10] array.
                bands_db: config.bands_db.to_vec(),
            })
            .map_err(|e| e.to_string())
    }
}

/// Queries current Android audio/notification runtime permissions and persisted SAF tree URIs.
pub fn check_permissions<R: Runtime>(app: &AppHandle<R>) -> Result<PermissionStatus, String> {
    let res = app
        .marcy_audio()
        .check_storage_permissions()
        .map_err(|e| e.to_string())?;
    Ok(PermissionStatus {
        audio_granted: res.audio_granted,
        notifications_granted: res.notifications_granted,
        persisted_folders: res
            .persisted_folders
            .into_iter()
            .map(|f| PersistedFolder {
                uri: f.uri,
                name: f.name,
            })
            .collect(),
    })
}

/// Prompts the user for Android audio and notification runtime permissions.
pub fn request_permissions<R: Runtime>(app: &AppHandle<R>) -> Result<PermissionStatus, String> {
    let res = app
        .marcy_audio()
        .request_storage_permissions()
        .map_err(|e| e.to_string())?;
    Ok(PermissionStatus {
        audio_granted: res.audio_granted,
        notifications_granted: res.notifications_granted,
        persisted_folders: res
            .persisted_folders
            .into_iter()
            .map(|f| PersistedFolder {
                uri: f.uri,
                name: f.name,
            })
            .collect(),
    })
}

/// Opens the Android SAF directory picker and persists read permission for the chosen tree URI.
///
/// Returns `Ok(None)` if the user cancels the picker.
pub fn pick_folder<R: Runtime>(app: &AppHandle<R>) -> Result<Option<PersistedFolder>, String> {
    let res = app.marcy_audio().pick_folder().map_err(|e| e.to_string())?;
    Ok(res.map(|f| PersistedFolder {
        uri: f.uri,
        name: f.name,
    }))
}

/// Scans audio files inside a persisted SAF tree URI (`tree_uri`).
pub fn list_folder_audio<R: Runtime>(
    app: &AppHandle<R>,
    tree_uri: String,
) -> Result<Vec<AudioTrackItem>, String> {
    let files = app
        .marcy_audio()
        .list_folder_audio(tree_uri)
        .map_err(|e| e.to_string())?;
    Ok(files.into_iter().map(map_file_entry).collect())
}

/// Queries Android MediaStore for indexed audio files accessible to the app.
pub fn scan_mediastore_audio<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<AudioTrackItem>, String> {
    let files = app
        .marcy_audio()
        .scan_mediastore_audio()
        .map_err(|e| e.to_string())?;
    Ok(files.into_iter().map(map_file_entry).collect())
}

/// Returns `true` if the app is exempted from Android Doze/battery optimization.
pub fn check_battery_optimization<R: Runtime>(app: &AppHandle<R>) -> Result<bool, String> {
    let res = app
        .marcy_audio()
        .check_battery_optimization()
        .map_err(|e| e.to_string())?;
    Ok(res.ignoring)
}

/// Opens the system battery-optimization settings screen for the app.
pub fn open_battery_optimization_settings<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    app.marcy_audio()
        .open_battery_optimization_settings()
        .map_err(|e| e.to_string())
}

/// Converts a plugin [`AudioFileEntry`] into the shared [`AudioTrackItem`] representation.
fn map_file_entry(f: AudioFileEntry) -> AudioTrackItem {
    AudioTrackItem {
        uri: f.uri,
        file_name: f.file_name,
        title: f.title,
        artist: f.artist,
        album: f.album,
        duration_ms: f.duration_ms,
        media_type: if f.media_type == "audiobook" {
            MediaType::Audiobook
        } else {
            MediaType::Music
        },
        size_bytes: f.size_bytes,
    }
}

/// Converts an [`AudioTrackItem`] and start offset (`start_pos_ms` in ms) into a plugin request.
fn to_load_request(track: AudioTrackItem, start_pos_ms: u64) -> LoadTrackRequest {
    LoadTrackRequest {
        uri: track.uri,
        title: track.title,
        artist: track.artist,
        album: track.album,
        duration_ms: track.duration_ms,
        media_type: match track.media_type {
            MediaType::Audiobook => "audiobook".to_string(),
            MediaType::Music => "music".to_string(),
        },
        start_pos_ms,
    }
}

/// Translates a string-typed [`NativeAudioEvent`] from Kotlin into a strongly typed [`AudioEvent`].
///
/// Unknown event `kind` or `remote` command values return `None` and are silently ignored.
fn map_native_event(evt: NativeAudioEvent) -> Option<AudioEvent> {
    match evt.kind.as_str() {
        "state" => {
            let status = match evt.status.as_deref() {
                Some("playing") => PlaybackStatus::Playing,
                Some("paused") => PlaybackStatus::Paused,
                Some("buffering") => PlaybackStatus::Buffering,
                _ => PlaybackStatus::Stopped,
            };
            Some(AudioEvent::PlaybackStateChanged {
                status,
                position_ms: evt.position_ms.unwrap_or(0),
                duration_ms: evt.duration_ms.unwrap_or(0),
            })
        }
        "position" => Some(AudioEvent::PositionTick {
            position_ms: evt.position_ms.unwrap_or(0),
            duration_ms: evt.duration_ms.unwrap_or(0),
        }),
        "completed" => Some(AudioEvent::TrackCompleted),
        "transitioned" => Some(AudioEvent::TrackTransitioned {
            uri: evt.uri.unwrap_or_default(),
            position_ms: evt.position_ms.unwrap_or(0),
            duration_ms: evt.duration_ms.unwrap_or(0),
        }),
        "remote" => {
            let command = match evt.command.as_deref() {
                Some("play") => RemoteCommand::Play,
                Some("pause") => RemoteCommand::Pause,
                Some("toggle") => RemoteCommand::Toggle,
                Some("next") => RemoteCommand::Next,
                Some("previous") => RemoteCommand::Previous,
                Some("seek") => RemoteCommand::Seek(evt.seek_ms.unwrap_or(0)),
                _ => return None,
            };
            Some(AudioEvent::RemoteCommand { command })
        }
        "error" => Some(AudioEvent::Error {
            message: evt
                .message
                .unwrap_or_else(|| "Unknown Android audio error".to_string()),
        }),
        _ => None,
    }
}
