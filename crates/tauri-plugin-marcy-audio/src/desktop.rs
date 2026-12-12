use serde::de::DeserializeOwned;
use tauri::{plugin::PluginApi, AppHandle, Runtime};

pub fn init<R: Runtime, C: DeserializeOwned>(
    app: &AppHandle<R>,
    _api: PluginApi<R, C>,
) -> crate::Result<MarcyAudio<R>> {
    Ok(MarcyAudio(app.clone()))
}

pub struct MarcyAudio<R: Runtime>(AppHandle<R>);

impl<R: Runtime> MarcyAudio<R> {
    pub fn app(&self) -> &AppHandle<R> {
        &self.0
    }
}
