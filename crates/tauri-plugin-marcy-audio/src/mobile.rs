//! Mobile (Android) IPC client for `com.marcy.audio.MarcyAudioPlugin`.
//!
//! Cross-layer Rust-to-Kotlin `@Command` mapping (all payloads serialized camelCase via [`crate::models`]):
//! - `register_event_listener` -> `"registerListener"` (Tauri built-in) listening on `"audioEvent"`
//! - `check_storage_permissions` -> `"checkStoragePermissions"`
//! - `request_storage_permissions` -> `"requestStoragePermissions"`
//! - `pick_folder` -> `"pickFolder"`
//! - `list_folder_audio` -> `"listFolderAudio"`
//! - `list_folder_entries` -> `"listFolderEntries"`
//! - `open_file_fd` -> `"openFileFd"`
//! - `scan_mediastore_audio` -> `"scanMediaStoreAudio"`
//! - `load_and_play` -> `"loadAndPlay"`
//! - `stage_next` -> `"stageNext"`
//! - `play` -> `"play"`
//! - `pause` -> `"pause"`
//! - `seek` -> `"seek"`
//! - `set_volume` -> `"setVolume"`
//! - `set_speed` -> `"setSpeed"`
//! - `set_crossfade_ms` -> `"setCrossfadeMs"`
//! - `set_eq` -> `"setEq"`
//! - `check_battery_optimization` -> `"checkBatteryOptimization"`
//! - `open_battery_optimization_settings` -> `"openBatteryOptimizationSettings"`
//!
//! Note: Kotlin also exposes `@Command fun releaseFolder`, which is not currently wrapped here.
//!
//! Critical invariants:
//! - Registered `Channel` handles must stay alive in `self.channels` for the lifetime of the
//!   plugin; dropping a `Channel` stops native `"audioEvent"` callbacks from firing.
//! - Non-Android mobile targets compile the struct without plugin methods (`#[cfg(target_os = "android")]`).

use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;
use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

use crate::models::*;

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "com.marcy.audio";

/// Payload passed to Tauri's `"registerListener"` plugin command.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RegisterListenerPayload {
    event: String,
    handler: Channel<serde_json::Value>,
}

/// Registers the Android `MarcyAudioPlugin` class and constructs the [`MarcyAudio`] handle.
pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> crate::Result<MarcyAudio<R>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "MarcyAudioPlugin")?;

    #[cfg(not(target_os = "android"))]
    let _ = api;

    Ok(MarcyAudio {
        #[cfg(target_os = "android")]
        handle,
        channels: Mutex::new(Vec::new()),
    })
}

/// Mobile plugin handle wrapping Tauri's [`PluginHandle`] and retained event [`Channel`]s.
pub struct MarcyAudio<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    _phantom: std::marker::PhantomData<R>,
    // Retains registered IPC Channels so Tauri keeps delivering native events.
    channels: Mutex<Vec<Channel<serde_json::Value>>>,
}

impl<R: Runtime> MarcyAudio<R> {
    /// Subscribes `on_event` to `"audioEvent"` emissions from `MarcyAudioBridge`.
    ///
    /// Invalid JSON payloads are logged to stderr and ignored rather than aborting the channel.
    /// The created [`Channel`] is pushed into `self.channels` (recovering from mutex poisoning).
    #[cfg(target_os = "android")]
    pub fn register_event_listener<F>(&self, on_event: F) -> crate::Result<()>
    where
        F: Fn(NativeAudioEvent) + Send + Sync + 'static,
    {
        let cb = Arc::new(on_event);
        let channel = Channel::new(move |body: InvokeResponseBody| {
            if let InvokeResponseBody::Json(raw) = body {
                match serde_json::from_str::<NativeAudioEvent>(&raw) {
                    Ok(evt) => cb(evt),
                    Err(err) => eprintln!("[Marcy] Failed to parse native audio event: {err}"),
                }
            }
            Ok(())
        });

        let payload = RegisterListenerPayload {
            event: "audioEvent".to_string(),
            handler: channel.clone(),
        };

        self.handle
            .run_mobile_plugin::<serde_json::Value>("registerListener", payload)?;
        self.channels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(channel);
        Ok(())
    }

    /// Queries current audio/notification permission grants and persisted SAF folder URIs.
    /// Maps to Kotlin `@Command checkStoragePermissions`.
    #[cfg(target_os = "android")]
    pub fn check_storage_permissions(&self) -> crate::Result<PermissionStatusResponse> {
        Ok(self
            .handle
            .run_mobile_plugin("checkStoragePermissions", serde_json::json!({}))?)
    }

    /// Prompts the user for missing audio/notification permissions and returns updated status.
    /// Maps to Kotlin `@Command requestStoragePermissions`.
    #[cfg(target_os = "android")]
    pub fn request_storage_permissions(&self) -> crate::Result<PermissionStatusResponse> {
        Ok(self
            .handle
            .run_mobile_plugin("requestStoragePermissions", serde_json::json!({}))?)
    }

    /// Opens the system SAF document-tree picker and persists read permission if chosen.
    /// Returns `Ok(None)` when cancelled. Maps to Kotlin `@Command pickFolder`.
    #[cfg(target_os = "android")]
    pub fn pick_folder(&self) -> crate::Result<Option<PersistedFolder>> {
        Ok(self
            .handle
            .run_mobile_plugin("pickFolder", serde_json::json!({}))?)
    }

    /// Scans a persisted SAF tree with Kotlin-side `MediaMetadataRetriever` tag extraction.
    /// Maps to Kotlin `@Command listFolderAudio`.
    #[cfg(target_os = "android")]
    pub fn list_folder_audio(&self, tree_uri: String) -> crate::Result<Vec<AudioFileEntry>> {
        let resp: FolderAudioListResponse = self
            .handle
            .run_mobile_plugin("listFolderAudio", FolderListRequest { tree_uri })?;
        Ok(resp.files)
    }

    /// Lists raw audio entries and sibling `.lrc` URIs under a SAF tree (fast cursor path).
    /// Maps to Kotlin `@Command listFolderEntries`.
    #[cfg(target_os = "android")]
    pub fn list_folder_entries(&self, tree_uri: String) -> crate::Result<Vec<RawFileEntry>> {
        let resp: RawFileListResponse = self
            .handle
            .run_mobile_plugin("listFolderEntries", FolderListRequest { tree_uri })?;
        Ok(resp.files)
    }

    /// Opens a read-only detached POSIX file descriptor for a `content://` URI.
    ///
    /// Ownership of the returned `fd` transfers to the caller (must be closed or wrapped in
    /// `OwnedFd`/`File`). Kotlin rejects non-`content://` schemes. Maps to `openFileFd`.
    #[cfg(target_os = "android")]
    pub fn open_file_fd(&self, uri: String) -> crate::Result<i32> {
        let resp: OpenFdResponse = self
            .handle
            .run_mobile_plugin("openFileFd", OpenFdRequest { uri })?;
        Ok(resp.fd)
    }

    /// Scans Android `MediaStore.Audio.Media` (requires audio read permission).
    /// Maps to Kotlin `@Command scanMediaStoreAudio`.
    #[cfg(target_os = "android")]
    pub fn scan_mediastore_audio(&self) -> crate::Result<Vec<AudioFileEntry>> {
        let resp: FolderAudioListResponse = self
            .handle
            .run_mobile_plugin("scanMediaStoreAudio", serde_json::json!({}))?;
        Ok(resp.files)
    }

    /// Loads and starts playing a track on the foreground `MarcyMediaSessionService`.
    /// Durations and start offset in `req` are in milliseconds. Maps to `loadAndPlay`.
    #[cfg(target_os = "android")]
    pub fn load_and_play(&self, req: LoadTrackRequest) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("loadAndPlay", req)?;
        Ok(())
    }

    /// Stages (or clears when `None`) the next track for crossfade pre-preparation.
    /// Maps to Kotlin `@Command stageNext`.
    #[cfg(target_os = "android")]
    pub fn stage_next(&self, req: Option<LoadTrackRequest>) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("stageNext", StageNextRequest { track: req })?;
        Ok(())
    }

    /// Resumes active playback. Maps to Kotlin `@Command play`.
    #[cfg(target_os = "android")]
    pub fn play(&self) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("play", serde_json::json!({}))?;
        Ok(())
    }

    /// Pauses active playback and abandons audio focus. Maps to Kotlin `@Command pause`.
    #[cfg(target_os = "android")]
    pub fn pause(&self) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("pause", serde_json::json!({}))?;
        Ok(())
    }

    /// Seeks active playback to `position_ms` (milliseconds). Maps to Kotlin `@Command seek`.
    #[cfg(target_os = "android")]
    pub fn seek(&self, position_ms: u64) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("seek", SeekRequest { position_ms })?;
        Ok(())
    }

    /// Sets linear master volume (Kotlin clamps to `[0.0, 1.0]`). Maps to `setVolume`.
    #[cfg(target_os = "android")]
    pub fn set_volume(&self, volume: f32) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setVolume", VolumeRequest { volume })?;
        Ok(())
    }

    /// Sets playback speed multiplier (Kotlin clamps to `[0.5, 3.0]`). Maps to `setSpeed`.
    #[cfg(target_os = "android")]
    pub fn set_speed(&self, speed: f32) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setSpeed", SpeedRequest { speed })?;
        Ok(())
    }

    /// Sets requested crossfade duration in milliseconds (Kotlin clamps to `[0, 12000]`).
    /// Maps to Kotlin `@Command setCrossfadeMs`.
    #[cfg(target_os = "android")]
    pub fn set_crossfade_ms(&self, duration_ms: u32) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setCrossfadeMs", CrossfadeRequest { duration_ms })?;
        Ok(())
    }

    /// Updates the 10-band EQ (`preamp_db` and `bands_db` in dB). Maps to `setEq`.
    #[cfg(target_os = "android")]
    pub fn set_eq(&self, req: EqRequest) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setEq", req)?;
        Ok(())
    }

    /// Returns whether Android Doze battery optimization is disabled for this app.
    /// Maps to Kotlin `@Command checkBatteryOptimization`.
    #[cfg(target_os = "android")]
    pub fn check_battery_optimization(&self) -> crate::Result<BatteryOptimizationStatus> {
        self.handle
            .run_mobile_plugin("checkBatteryOptimization", serde_json::json!({}))
            .map_err(Into::into)
    }

    /// Opens Android battery-optimization settings (with app-details fallback).
    /// Maps to Kotlin `@Command openBatteryOptimizationSettings`.
    #[cfg(target_os = "android")]
    pub fn open_battery_optimization_settings(&self) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>(
                "openBatteryOptimizationSettings",
                serde_json::json!({}),
            )?;
        Ok(())
    }
}
