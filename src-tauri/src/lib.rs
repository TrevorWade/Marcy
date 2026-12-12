pub mod audio;

use std::sync::Arc;

use serde::Serialize;
#[cfg(target_os = "android")]
use tauri::RunEvent;
use tauri::{AppHandle, Manager, State, Wry};

use audio::{
    AudioTrackItem, EqConfig, PermissionStatus, PersistedFolder, PlaybackSnapshot, PlayerController,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub os: String,
    pub arch: String,
}

#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "Marcy".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

#[tauri::command]
async fn check_storage_permissions(app: AppHandle<Wry>) -> Result<PermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        return audio::android::check_permissions(&app);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(audio::desktop::check_permissions())
    }
}

#[tauri::command]
async fn request_storage_permissions(app: AppHandle<Wry>) -> Result<PermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        return audio::android::request_permissions(&app);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(audio::desktop::check_permissions())
    }
}

#[tauri::command]
async fn pick_folder(app: AppHandle<Wry>) -> Result<Option<PersistedFolder>, String> {
    #[cfg(target_os = "android")]
    {
        return audio::android::pick_folder(&app);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(audio::desktop::pick_folder())
    }
}

#[tauri::command]
async fn list_folder_audio(
    app: AppHandle<Wry>,
    tree_uri: String,
) -> Result<Vec<AudioTrackItem>, String> {
    #[cfg(target_os = "android")]
    {
        return audio::android::list_folder_audio(&app, tree_uri);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        audio::desktop::list_folder_audio(&tree_uri)
    }
}

#[tauri::command]
async fn scan_mediastore_audio(app: AppHandle<Wry>) -> Result<Vec<AudioTrackItem>, String> {
    #[cfg(target_os = "android")]
    {
        return audio::android::scan_mediastore_audio(&app);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("MediaStore scan is only available on Android".to_string())
    }
}

#[tauri::command]
async fn play_track_at(
    controller: State<'_, Arc<PlayerController<Wry>>>,
    tracks: Vec<AudioTrackItem>,
    index: usize,
    start_pos_ms: Option<u64>,
) -> Result<PlaybackSnapshot, String> {
    controller.set_tracks_and_play(tracks, index, start_pos_ms.unwrap_or(0))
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
) -> Result<PlaybackSnapshot, String> {
    controller.set_eq(config)
}

#[tauri::command]
fn get_playback_state(
    controller: State<'_, Arc<PlayerController<Wry>>>,
) -> PlaybackSnapshot {
    controller.get_snapshot()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_marcy_audio::init())
        .setup(|app| {
            #[cfg(desktop)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.center();
                let _ = window.show();
                let _ = window.set_focus();
            }

            let app_handle = app.handle().clone();

            #[cfg(target_os = "android")]
            let backend: Arc<dyn audio::AudioBackend> = {
                let engine = Arc::new(audio::android::AndroidAudioEngine::new(app_handle.clone()));
                if let Err(e) = engine.bind_events() {
                    eprintln!("[Marcy] Warning: failed to bind Android audio events: {e}");
                }
                engine
            };

            #[cfg(not(target_os = "android"))]
            let backend: Arc<dyn audio::AudioBackend> =
                Arc::new(audio::desktop::DesktopAudioEngine::new(app_handle.clone()));

            let controller = Arc::new(PlayerController::new(backend, Some(app_handle)));
            app.manage(controller);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            check_storage_permissions,
            request_storage_permissions,
            pick_folder,
            list_folder_audio,
            scan_mediastore_audio,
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
            get_playback_state,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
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
        #[cfg(not(target_os = "android"))]
        let _ = (app_handle, event);
    });
}
