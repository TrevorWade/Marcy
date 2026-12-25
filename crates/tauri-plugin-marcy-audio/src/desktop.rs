//! Desktop stub implementation for `tauri-plugin-marcy-audio`.
//!
//! Android playback, SAF storage, and MediaStore scanning live in the Kotlin plugin behind
//! `src/mobile.rs`. On desktop targets this module exists solely to satisfy the plugin's
//! cross-platform [`crate::MarcyAudioExt`] and [`crate::init`] interface.

use serde::de::DeserializeOwned;
use tauri::{plugin::PluginApi, AppHandle, Runtime};

/// Initializes the desktop stub handle by cloning the [`AppHandle`].
pub fn init<R: Runtime, C: DeserializeOwned>(
    app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> crate::Result<MarcyAudio<R>> {
    Ok(MarcyAudio(app.clone()))
}

/// Desktop placeholder handle holding only the Tauri [`AppHandle`].
pub struct MarcyAudio<R: Runtime>(AppHandle<R>);

impl<R: Runtime> MarcyAudio<R> {
    /// Returns the underlying Tauri [`AppHandle`].
    pub fn app(&self) -> &AppHandle<R> {
        &self.0
    }
}
