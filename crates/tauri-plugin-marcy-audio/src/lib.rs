//! Tauri plugin `"marcy-audio"` bridging Rust app commands to native Android audio playback,
//! MediaStore/SAF library access, detached FD opening, permissions, and battery-optimization checks.
//!
//! Architecture & cross-layer wiring:
//! - On mobile (`#[cfg(mobile)]`), [`mobile`] registers `com.marcy.audio.MarcyAudioPlugin`
//!   (Kotlin) and forwards typed requests/events defined in [`models`].
//! - On desktop (`#[cfg(desktop)]`), [`desktop`] supplies a lightweight stub holding only
//!   [`tauri::AppHandle`].
//! - Callers access the plugin via [`MarcyAudioExt::marcy_audio`] after registering [`init`]
//!   with Tauri's builder.

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

pub use models::*;

#[cfg(desktop)]
mod desktop;
#[cfg(mobile)]
mod mobile;

mod models;

#[cfg(desktop)]
use desktop::MarcyAudio;
#[cfg(mobile)]
use mobile::MarcyAudio;

/// Error type returned by `tauri-plugin-marcy-audio` operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Filesystem or descriptor I/O failure.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Error returned from the native Android plugin bridge (`PluginHandle::run_mobile_plugin`).
    #[cfg(mobile)]
    #[error(transparent)]
    PluginInvoke(#[from] tauri::plugin::mobile::PluginInvokeError),
}

/// Convenience result alias using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Extension trait providing ergonomic access to the managed [`MarcyAudio`] plugin state
/// on any Tauri [`Manager`] (`App`, `AppHandle`, `Window`, `WebviewWindow`).
pub trait MarcyAudioExt<R: Runtime> {
    /// Returns a reference to the platform-specific [`MarcyAudio`] handle.
    fn marcy_audio(&self) -> &MarcyAudio<R>;
}

impl<R: Runtime, T: Manager<R>> MarcyAudioExt<R> for T {
    fn marcy_audio(&self) -> &MarcyAudio<R> {
        self.state::<MarcyAudio<R>>().inner()
    }
}

/// Initializes and registers the `"marcy-audio"` Tauri plugin, managing [`MarcyAudio`]
/// in app state for the lifetime of the runtime.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("marcy-audio")
        .setup(|app, api| {
            #[cfg(mobile)]
            let marcy_audio = mobile::init(app, api)?;
            #[cfg(desktop)]
            let marcy_audio = desktop::init(app, api)?;
            app.manage(marcy_audio);
            Ok(())
        })
        .build()
}
