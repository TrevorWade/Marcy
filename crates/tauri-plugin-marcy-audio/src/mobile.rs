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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RegisterListenerPayload {
    event: String,
    handler: Channel<serde_json::Value>,
}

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

pub struct MarcyAudio<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    _phantom: std::marker::PhantomData<R>,
    channels: Mutex<Vec<Channel<serde_json::Value>>>,
}

impl<R: Runtime> MarcyAudio<R> {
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

    #[cfg(target_os = "android")]
    pub fn check_storage_permissions(&self) -> crate::Result<PermissionStatusResponse> {
        Ok(self
            .handle
            .run_mobile_plugin("checkStoragePermissions", serde_json::json!({}))?)
    }

    #[cfg(target_os = "android")]
    pub fn request_storage_permissions(&self) -> crate::Result<PermissionStatusResponse> {
        Ok(self
            .handle
            .run_mobile_plugin("requestStoragePermissions", serde_json::json!({}))?)
    }

    #[cfg(target_os = "android")]
    pub fn pick_folder(&self) -> crate::Result<Option<PersistedFolder>> {
        Ok(self
            .handle
            .run_mobile_plugin("pickFolder", serde_json::json!({}))?)
    }

    #[cfg(target_os = "android")]
    pub fn list_folder_audio(&self, tree_uri: String) -> crate::Result<Vec<AudioFileEntry>> {
        let resp: FolderAudioListResponse = self
            .handle
            .run_mobile_plugin("listFolderAudio", FolderListRequest { tree_uri })?;
        Ok(resp.files)
    }

    #[cfg(target_os = "android")]
    pub fn list_folder_entries(&self, tree_uri: String) -> crate::Result<Vec<RawFileEntry>> {
        let resp: RawFileListResponse = self
            .handle
            .run_mobile_plugin("listFolderEntries", FolderListRequest { tree_uri })?;
        Ok(resp.files)
    }

    #[cfg(target_os = "android")]
    pub fn open_file_fd(&self, uri: String) -> crate::Result<i32> {
        let resp: OpenFdResponse = self
            .handle
            .run_mobile_plugin("openFileFd", OpenFdRequest { uri })?;
        Ok(resp.fd)
    }

    #[cfg(target_os = "android")]
    pub fn scan_mediastore_audio(&self) -> crate::Result<Vec<AudioFileEntry>> {
        let resp: FolderAudioListResponse = self
            .handle
            .run_mobile_plugin("scanMediaStoreAudio", serde_json::json!({}))?;
        Ok(resp.files)
    }

    #[cfg(target_os = "android")]
    pub fn load_and_play(&self, req: LoadTrackRequest) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("loadAndPlay", req)?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn stage_next(&self, req: Option<LoadTrackRequest>) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("stageNext", StageNextRequest { track: req })?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn play(&self) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("play", serde_json::json!({}))?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn pause(&self) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("pause", serde_json::json!({}))?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn seek(&self, position_ms: u64) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("seek", SeekRequest { position_ms })?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn set_volume(&self, volume: f32) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setVolume", VolumeRequest { volume })?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn set_speed(&self, speed: f32) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setSpeed", SpeedRequest { speed })?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn set_crossfade_ms(&self, duration_ms: u32) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setCrossfadeMs", CrossfadeRequest { duration_ms })?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn set_eq(&self, req: EqRequest) -> crate::Result<()> {
        self.handle
            .run_mobile_plugin::<serde_json::Value>("setEq", req)?;
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn check_battery_optimization(&self) -> crate::Result<BatteryOptimizationStatus> {
        self.handle
            .run_mobile_plugin("checkBatteryOptimization", serde_json::json!({}))
            .map_err(Into::into)
    }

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
