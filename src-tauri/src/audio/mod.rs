pub mod types;

#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(target_os = "android"))]
pub mod desktop;

use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Runtime};

pub use types::*;

pub trait AudioBackend: Send + Sync {
    fn load_and_play(&self, track: AudioTrackItem, start_pos_ms: u64) -> Result<(), String>;
    fn stage_next(&self, track: Option<AudioTrackItem>) -> Result<(), String>;
    fn play(&self) -> Result<(), String>;
    fn pause(&self) -> Result<(), String>;
    fn seek(&self, pos_ms: u64) -> Result<(), String>;
    fn set_volume(&self, gain: f32) -> Result<(), String>;
    fn set_speed(&self, rate: f32) -> Result<(), String>;
    fn set_crossfade_ms(&self, duration_ms: u32) -> Result<(), String>;
    fn set_eq(&self, config: EqConfig) -> Result<(), String>;
}

struct ControllerState {
    tracks: Vec<AudioTrackItem>,
    requested_crossfade_ms: u32,
    snapshot: PlaybackSnapshot,
}

impl Default for ControllerState {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            requested_crossfade_ms: 0,
            snapshot: PlaybackSnapshot::default(),
        }
    }
}

pub struct PlayerController<R: Runtime> {
    backend: Arc<dyn AudioBackend>,
    state: Mutex<ControllerState>,
    app: Option<AppHandle<R>>,
}

impl<R: Runtime> PlayerController<R> {
    pub fn new(backend: Arc<dyn AudioBackend>, app: Option<AppHandle<R>>) -> Self {
        Self {
            backend,
            state: Mutex::new(ControllerState::default()),
            app,
        }
    }

    pub fn set_tracks_and_play(
        &self,
        tracks: Vec<AudioTrackItem>,
        index: usize,
        start_pos_ms: u64,
    ) -> Result<PlaybackSnapshot, String> {
        let track = tracks
            .get(index)
            .cloned()
            .ok_or_else(|| format!("Track index {index} out of bounds"))?;
        let next_track = tracks.get(index + 1).cloned();

        let (effective_crossfade, snap) = {
            let mut guard = self.state.lock().unwrap();
            let eff_cf = effective_crossfade_for(&track, next_track.as_ref(), guard.requested_crossfade_ms);
            guard.tracks = tracks;
            guard.snapshot.current_track = Some(track.clone());
            guard.snapshot.current_index = Some(index);
            guard.snapshot.queue_len = guard.tracks.len();
            guard.snapshot.position_ms = start_pos_ms;
            guard.snapshot.duration_ms = track.duration_ms;
            guard.snapshot.status = PlaybackStatus::Buffering;
            guard.snapshot.crossfade_ms = eff_cf;
            (eff_cf, guard.snapshot.clone())
        };

        self.backend.set_crossfade_ms(effective_crossfade)?;
        self.backend.load_and_play(track, start_pos_ms)?;
        let _ = self.backend.stage_next(next_track);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn play(&self) -> Result<PlaybackSnapshot, String> {
        self.backend.play()?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.status = PlaybackStatus::Playing;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn pause(&self) -> Result<PlaybackSnapshot, String> {
        self.backend.pause()?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.status = PlaybackStatus::Paused;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn toggle_play_pause(&self) -> Result<PlaybackSnapshot, String> {
        let status = self.state.lock().unwrap().snapshot.status;
        if status == PlaybackStatus::Playing {
            self.pause()
        } else {
            self.play()
        }
    }

    pub fn next(&self) -> Result<PlaybackSnapshot, String> {
        let (next_idx, track, next_after, eff_cf) = {
            let guard = self.state.lock().unwrap();
            if guard.tracks.is_empty() {
                return Ok(guard.snapshot.clone());
            }
            let next_idx = match guard.snapshot.current_index {
                Some(i) if i + 1 < guard.tracks.len() => i + 1,
                _ => 0,
            };
            let track = guard.tracks[next_idx].clone();
            let next_after = guard.tracks.get(next_idx + 1).cloned();
            let eff_cf =
                effective_crossfade_for(&track, next_after.as_ref(), guard.requested_crossfade_ms);
            (next_idx, track, next_after, eff_cf)
        };

        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.current_track = Some(track.clone());
            guard.snapshot.current_index = Some(next_idx);
            guard.snapshot.position_ms = 0;
            guard.snapshot.duration_ms = track.duration_ms;
            guard.snapshot.status = PlaybackStatus::Buffering;
            guard.snapshot.crossfade_ms = eff_cf;
            guard.snapshot.clone()
        };

        self.backend.set_crossfade_ms(eff_cf)?;
        self.backend.load_and_play(track, 0)?;
        let _ = self.backend.stage_next(next_after);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn previous(&self) -> Result<PlaybackSnapshot, String> {
        let (should_restart, prev_idx, track, next_after, eff_cf) = {
            let guard = self.state.lock().unwrap();
            if guard.tracks.is_empty() {
                return Ok(guard.snapshot.clone());
            }
            let cur_idx = guard.snapshot.current_index.unwrap_or(0);
            if guard.snapshot.position_ms > 3_000 {
                (true, cur_idx, guard.tracks[cur_idx].clone(), None, guard.snapshot.crossfade_ms)
            } else {
                let prev_idx = if cur_idx == 0 {
                    guard.tracks.len() - 1
                } else {
                    cur_idx - 1
                };
                let track = guard.tracks[prev_idx].clone();
                let next_after = guard.tracks.get(prev_idx + 1).cloned();
                let eff_cf =
                    effective_crossfade_for(&track, next_after.as_ref(), guard.requested_crossfade_ms);
                (false, prev_idx, track, next_after, eff_cf)
            }
        };

        if should_restart {
            return self.seek(0);
        }

        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.current_track = Some(track.clone());
            guard.snapshot.current_index = Some(prev_idx);
            guard.snapshot.position_ms = 0;
            guard.snapshot.duration_ms = track.duration_ms;
            guard.snapshot.status = PlaybackStatus::Buffering;
            guard.snapshot.crossfade_ms = eff_cf;
            guard.snapshot.clone()
        };

        self.backend.set_crossfade_ms(eff_cf)?;
        self.backend.load_and_play(track, 0)?;
        let _ = self.backend.stage_next(next_after);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn seek(&self, pos_ms: u64) -> Result<PlaybackSnapshot, String> {
        self.backend.seek(pos_ms)?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.position_ms = pos_ms;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn set_volume(&self, gain: f32) -> Result<PlaybackSnapshot, String> {
        let clamped = gain.clamp(0.0, 1.0);
        self.backend.set_volume(clamped)?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.volume = clamped;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn set_speed(&self, rate: f32) -> Result<PlaybackSnapshot, String> {
        let clamped = rate.clamp(0.5, 3.0);
        self.backend.set_speed(clamped)?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.speed = clamped;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn set_crossfade_ms(&self, duration_ms: u32) -> Result<PlaybackSnapshot, String> {
        let clamped = duration_ms.min(12_000);
        let (eff, snap) = {
            let mut guard = self.state.lock().unwrap();
            guard.requested_crossfade_ms = clamped;
            let eff = match (&guard.snapshot.current_track, guard.snapshot.current_index) {
                (Some(cur), Some(idx)) => {
                    let next = guard.tracks.get(idx + 1);
                    effective_crossfade_for(cur, next, clamped)
                }
                _ => clamped,
            };
            guard.snapshot.crossfade_ms = eff;
            (eff, guard.snapshot.clone())
        };
        self.backend.set_crossfade_ms(eff)?;
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn set_eq(&self, config: EqConfig) -> Result<PlaybackSnapshot, String> {
        self.backend.set_eq(config.clone())?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.eq = config;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn get_snapshot(&self) -> PlaybackSnapshot {
        self.state.lock().unwrap().snapshot.clone()
    }

    pub fn handle_backend_event(&self, event: AudioEvent) {
        self.emit_event(&event);
        match event {
            AudioEvent::PlaybackStateChanged {
                status,
                position_ms,
                duration_ms,
            } => {
                let snap = {
                    let mut guard = self.state.lock().unwrap();
                    guard.snapshot.status = status;
                    guard.snapshot.position_ms = position_ms;
                    if duration_ms > 0 {
                        guard.snapshot.duration_ms = duration_ms;
                    }
                    guard.snapshot.clone()
                };
                self.emit_snapshot(&snap);
            }
            AudioEvent::PositionTick {
                position_ms,
                duration_ms,
            } => {
                let snap = {
                    let mut guard = self.state.lock().unwrap();
                    guard.snapshot.position_ms = position_ms;
                    if duration_ms > 0 {
                        guard.snapshot.duration_ms = duration_ms;
                    }
                    guard.snapshot.clone()
                };
                self.emit_snapshot(&snap);
            }
            AudioEvent::TrackCompleted => {
                let has_next = {
                    let guard = self.state.lock().unwrap();
                    matches!(guard.snapshot.current_index, Some(i) if i + 1 < guard.tracks.len())
                };
                if has_next {
                    let _ = self.next();
                } else {
                    let snap = {
                        let mut guard = self.state.lock().unwrap();
                        guard.snapshot.status = PlaybackStatus::Stopped;
                        guard.snapshot.position_ms = 0;
                        guard.snapshot.clone()
                    };
                    self.emit_snapshot(&snap);
                }
            }
            AudioEvent::RemoteCommand { command } => {
                let _ = match command {
                    RemoteCommand::Play => self.play(),
                    RemoteCommand::Pause => self.pause(),
                    RemoteCommand::Toggle => self.toggle_play_pause(),
                    RemoteCommand::Next => self.next(),
                    RemoteCommand::Previous => self.previous(),
                    RemoteCommand::Seek(ms) => self.seek(ms),
                };
            }
            AudioEvent::Error { .. } => {}
        }
    }

    fn emit_snapshot(&self, snap: &PlaybackSnapshot) {
        if let Some(app) = &self.app {
            let _ = app.emit("marcy://playback-state", snap);
        }
    }

    fn emit_event(&self, event: &AudioEvent) {
        if let Some(app) = &self.app {
            let _ = app.emit("marcy://audio-event", event);
        }
    }
}

pub fn effective_crossfade_for(
    current: &AudioTrackItem,
    next: Option<&AudioTrackItem>,
    requested_ms: u32,
) -> u32 {
    if current.media_type == MediaType::Audiobook {
        return 0;
    }
    if let Some(n) = next {
        if n.media_type == MediaType::Audiobook {
            return 0;
        }
    }
    requested_ms.min(12_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::Wry;

    #[derive(Default)]
    struct MockBackend {
        calls: Mutex<Vec<String>>,
    }

    impl AudioBackend for MockBackend {
        fn load_and_play(&self, track: AudioTrackItem, start_pos_ms: u64) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("load:{}:{}", track.title, start_pos_ms));
            Ok(())
        }
        fn stage_next(&self, track: Option<AudioTrackItem>) -> Result<(), String> {
            let name = track.map(|t| t.title).unwrap_or_else(|| "none".to_string());
            self.calls.lock().unwrap().push(format!("stage:{name}"));
            Ok(())
        }
        fn play(&self) -> Result<(), String> {
            self.calls.lock().unwrap().push("play".into());
            Ok(())
        }
        fn pause(&self) -> Result<(), String> {
            self.calls.lock().unwrap().push("pause".into());
            Ok(())
        }
        fn seek(&self, pos_ms: u64) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("seek:{pos_ms}"));
            Ok(())
        }
        fn set_volume(&self, gain: f32) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("vol:{gain}"));
            Ok(())
        }
        fn set_speed(&self, rate: f32) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("speed:{rate}"));
            Ok(())
        }
        fn set_crossfade_ms(&self, duration_ms: u32) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("cf:{duration_ms}"));
            Ok(())
        }
        fn set_eq(&self, _config: EqConfig) -> Result<(), String> {
            self.calls.lock().unwrap().push("eq".into());
            Ok(())
        }
    }

    fn sample_track(title: &str, media_type: MediaType) -> AudioTrackItem {
        AudioTrackItem {
            uri: format!("file:///{title}.mp3"),
            file_name: format!("{title}.mp3"),
            title: title.to_string(),
            artist: "Marceline".to_string(),
            album: "Nightosphere".to_string(),
            duration_ms: 180_000,
            media_type,
            size_bytes: 1024,
        }
    }

    #[test]
    fn remote_commands_and_completion_advance_tracks() {
        let mock = Arc::new(MockBackend::default());
        let controller: PlayerController<Wry> = PlayerController::new(mock.clone(), None);
        let tracks = vec![
            sample_track("Track 1", MediaType::Music),
            sample_track("Track 2", MediaType::Music),
            sample_track("Track 3", MediaType::Music),
        ];

        let snap = controller.set_tracks_and_play(tracks, 0, 0).unwrap();
        assert_eq!(snap.current_index, Some(0));

        controller.handle_backend_event(AudioEvent::RemoteCommand {
            command: RemoteCommand::Next,
        });
        assert_eq!(controller.get_snapshot().current_index, Some(1));

        controller.handle_backend_event(AudioEvent::TrackCompleted);
        assert_eq!(controller.get_snapshot().current_index, Some(2));

        controller.handle_backend_event(AudioEvent::RemoteCommand {
            command: RemoteCommand::Previous,
        });
        assert_eq!(controller.get_snapshot().current_index, Some(1));
    }

    #[test]
    fn crossfade_is_forced_to_zero_for_audiobooks() {
        let mock = Arc::new(MockBackend::default());
        let controller: PlayerController<Wry> = PlayerController::new(mock, None);
        controller.set_crossfade_ms(5000).unwrap();

        let book = sample_track("Chaptered Book", MediaType::Audiobook);
        let snap = controller.set_tracks_and_play(vec![book], 0, 0).unwrap();
        assert_eq!(snap.crossfade_ms, 0);
    }
}
