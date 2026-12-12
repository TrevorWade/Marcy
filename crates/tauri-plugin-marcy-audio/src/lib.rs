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

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[cfg(mobile)]
    #[error(transparent)]
    PluginInvoke(#[from] tauri::plugin::mobile::PluginInvokeError),
}

pub type Result<T> = std::result::Result<T, Error>;

pub trait MarcyAudioExt<R: Runtime> {
    fn marcy_audio(&self) -> &MarcyAudio<R>;
}

impl<R: Runtime, T: Manager<R>> MarcyAudioExt<R> for T {
    fn marcy_audio(&self) -> &MarcyAudio<R> {
        self.state::<MarcyAudio<R>>().inner()
    }
}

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
