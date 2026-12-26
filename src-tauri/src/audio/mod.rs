//! Cross-platform audio orchestration layer (`PlayerController`, `AudioBackend`, and policy helpers).
//!
//! Platform backends diverge by target OS:
//! - Android (`#[cfg(target_os = "android")]`): [`android::AndroidAudioEngine`] forwards commands
//!   to `tauri_plugin_marcy_audio` (native Kotlin/Media3 playback, DSP, and MediaSession).
//! - Desktop (`#[cfg(not(target_os = "android"))]`): [`desktop::DesktopAudioEngine`] runs
//!   `symphonia` decoding, [`dsp`] WSOLA/biquad EQ, `cpal` output, and `souvlaki` SMTC/MPRIS on a
//!   dedicated Rust worker thread.
//!
//! Cross-layer callers/consumers:
//! - Tauri IPC commands invoke [`PlayerController`] methods and return snapshots.
//! - [`PlayerController`] emits `marcy://playback-state`, `marcy://queue-updated`, and
//!   `marcy://audio-event` to the webview.
//! - Backends report lifecycle, tick, native crossfade, remote-control, and error events back via
//!   [`PlayerController::handle_backend_event`].
//!
//! Key invariants:
//! - Always drop the `self.state` mutex before calling `self.backend.*`, `app.emit(...)`, or
//!   slow DB I/O to avoid deadlocks with synchronous backend callbacks.
//! - Effective crossfade is forced to `0` ms whenever the current or staged next track is
//!   [`MediaType::Audiobook`], while `requested_crossfade_ms` retains the user's preference.
//! - `music_speed` is isolated from per-audiobook `playback_speed` stored in `audiobook_progress`.

pub mod dsp;
pub mod types;

#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(target_os = "android"))]
pub mod desktop;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Runtime};

use crate::db::{Database, PersistedAudioSettings};
use crate::queue::{QueueManager, QueueSnapshot};
pub use types::*;

/// Thread-safe backend contract implemented by [`desktop::DesktopAudioEngine`],
/// [`android::AndroidAudioEngine`], and unit-test mocks.
///
/// Units:
/// - `start_pos_ms`, `pos_ms`, and `duration_ms` are in **milliseconds**.
/// - `gain` is linear amplitude in `0.0..=1.0`.
/// - `rate` is playback speed multiplier in `0.5..=3.0`.
/// - `config` gains (`preamp_db`, `bands_db`) are in **dB** (`-12.0..=12.0`).
pub trait AudioBackend: Send + Sync {
    /// Opens `track` and begins playback from `start_pos_ms` ms.
    fn load_and_play(&self, track: AudioTrackItem, start_pos_ms: u64) -> Result<(), String>;
    /// Stages (or clears with `None`) the next track for gapless/crossfade transition.
    fn stage_next(&self, track: Option<AudioTrackItem>) -> Result<(), String>;
    /// Resumes playback of the currently loaded track.
    fn play(&self) -> Result<(), String>;
    /// Pauses output without unloading the current track.
    fn pause(&self) -> Result<(), String>;
    /// Seeks the active track to `pos_ms` ms.
    fn seek(&self, pos_ms: u64) -> Result<(), String>;
    /// Sets linear output gain (`0.0..=1.0`).
    fn set_volume(&self, gain: f32) -> Result<(), String>;
    /// Sets playback rate multiplier (`0.5..=3.0`).
    fn set_speed(&self, rate: f32) -> Result<(), String>;
    /// Sets effective crossfade duration in ms (`0` disables crossfading).
    fn set_crossfade_ms(&self, duration_ms: u32) -> Result<(), String>;
    /// Applies a 10-band equalizer configuration.
    fn set_eq(&self, config: EqConfig) -> Result<(), String>;
}

/// Internal state guarded by [`PlayerController::state`].
struct ControllerState {
    queue: QueueManager,
    /// `false` after cold DB restore or queue exhaustion so [`PlayerController::play`] loads the
    /// current track via `activate_track` instead of calling plain `backend.play()`.
    backend_loaded: bool,
    /// User-configured crossfade preference in ms (`0..=12_000`), preserved even while
    /// `snapshot.crossfade_ms` is forced to `0` for audiobooks.
    requested_crossfade_ms: u32,
    /// Global playback speed multiplier for music tracks (`0.5..=3.0`), isolated from audiobooks.
    music_speed: f32,
    active_eq_preset: Option<String>,
    /// Timestamp of the last DB progress write (used for the 5-second tick throttle).
    last_progress_persist: Option<Instant>,
    snapshot: PlaybackSnapshot,
}

impl Default for ControllerState {
    fn default() -> Self {
        Self {
            queue: QueueManager::new(),
            backend_loaded: false,
            requested_crossfade_ms: 0,
            music_speed: 1.0,
            active_eq_preset: Some("Flat".to_string()),
            last_progress_persist: None,
            snapshot: PlaybackSnapshot::default(),
        }
    }
}

/// Central playback state machine shared across Tauri commands and backend event threads.
pub struct PlayerController<R: Runtime> {
    backend: Arc<dyn AudioBackend>,
    state: Mutex<ControllerState>,
    /// `None` in headless unit tests (skips Tauri event emission).
    app: Option<AppHandle<R>>,
    db: Option<Arc<Database>>,
}

impl<R: Runtime> PlayerController<R> {
    /// Creates a controller wrapping `backend` with no database attached.
    ///
    /// Call [`Self::with_db`] at startup to hydrate saved audio settings and queue state.
    pub fn new(backend: Arc<dyn AudioBackend>, app: Option<AppHandle<R>>) -> Self {
        Self {
            backend,
            state: Mutex::new(ControllerState::default()),
            app,
            db: None,
        }
    }

    /// Attaches persistence and restores saved EQ, crossfade, `music_speed`, and queue state.
    ///
    /// Restored tracks start in [`PlaybackStatus::Paused`] with `backend_loaded = false` so the
    /// next [`Self::play`] triggers a cold resume via `activate_track`. If the restored track is
    /// an audiobook, its per-book speed overrides `music_speed` and effective crossfade is `0` ms.
    pub fn with_db(mut self, db: Arc<Database>) -> Self {
        let mut init_eq: Option<EqConfig> = None;
        let mut init_cf: Option<u32> = None;
        let mut init_speed: Option<f32> = None;

        if let Ok(Some(saved_audio)) = db.load_audio_settings() {
            init_eq = Some(saved_audio.eq.clone());
            init_cf = Some(saved_audio.crossfade_ms);
            init_speed = Some(saved_audio.music_speed);
            let mut guard = self.state.lock().unwrap();
            guard.requested_crossfade_ms = saved_audio.crossfade_ms;
            guard.music_speed = saved_audio.music_speed;
            guard.active_eq_preset = saved_audio.active_eq_preset.clone();
            guard.snapshot.eq = saved_audio.eq;
            guard.snapshot.active_eq_preset = saved_audio.active_eq_preset;
            guard.snapshot.requested_crossfade_ms = saved_audio.crossfade_ms;
            guard.snapshot.crossfade_ms = saved_audio.crossfade_ms;
            guard.snapshot.speed = saved_audio.music_speed;
        }

        if let Ok(Some(saved)) = db.load_queue_state() {
            let pos = saved.current_position_ms;
            let q = QueueManager::from_persisted(saved);
            let next = q.peek_next();
            let restored_track = q.current().cloned();
            let mut book_speed: Option<f32> = None;
            if let Some(ref cur) = restored_track {
                if cur.media_type == MediaType::Audiobook {
                    if let Ok(Some(rec)) = db.get_track_by_uri(&cur.uri) {
                        if let Ok(Some(p)) = db.get_audiobook_progress(rec.id) {
                            book_speed = Some(p.playback_speed);
                        }
                    }
                }
            }
            {
                let mut guard = self.state.lock().unwrap();
                guard.queue = q;
                guard.backend_loaded = false;
                guard.snapshot.current_track = restored_track.clone();
                guard.snapshot.current_index = guard.queue.current_context_index();
                guard.snapshot.queue_len = guard.queue.total_len();
                guard.snapshot.position_ms = pos;
                guard.snapshot.duration_ms = guard
                    .snapshot
                    .current_track
                    .as_ref()
                    .map(|t| t.duration_ms)
                    .unwrap_or(0);
                guard.snapshot.status = PlaybackStatus::Paused;
                guard.snapshot.shuffle_enabled = guard.queue.shuffle_enabled();
                guard.snapshot.repeat_mode = guard.queue.repeat_mode();
                let eff_cf = match &restored_track {
                    Some(cur) => {
                        effective_crossfade_for(cur, next.as_ref(), guard.requested_crossfade_ms)
                    }
                    None => guard.requested_crossfade_ms,
                };
                guard.snapshot.crossfade_ms = eff_cf;
                init_cf = Some(eff_cf);

                let resolved_spd = match restored_track.as_ref().map(|t| t.media_type) {
                    Some(MediaType::Audiobook) => book_speed.unwrap_or(1.0),
                    _ => guard.music_speed,
                };
                guard.snapshot.speed = resolved_spd;
                init_speed = Some(resolved_spd);
            }
            let _ = self.backend.stage_next(next);
        }

        if let Some(eq) = init_eq {
            let _ = self.backend.set_eq(eq);
        }
        if let Some(cf) = init_cf {
            let _ = self.backend.set_crossfade_ms(cf);
        }
        if let Some(spd) = init_speed {
            let _ = self.backend.set_speed(spd);
        }

        self.db = Some(db);
        self
    }

    /// Replaces the queue with `tracks` (unshuffled, label `"Library"`) and plays `index`.
    ///
    /// `start_pos_ms`: optional override in ms; `None` lets audiobooks resume from saved progress.
    pub fn set_tracks_and_play(
        &self,
        tracks: Vec<AudioTrackItem>,
        index: usize,
        start_pos_ms: Option<u64>,
    ) -> Result<PlaybackSnapshot, String> {
        self.play_context(tracks, index, false, "Library".to_string(), start_pos_ms)
    }

    /// Replaces the playback context with `tracks`, optionally shuffling, and plays `index`.
    ///
    /// Persists the outgoing track's progress first. Returns an error if `index` is out of bounds
    /// or the backend fails to load the track.
    pub fn play_context(
        &self,
        tracks: Vec<AudioTrackItem>,
        index: usize,
        shuffle: bool,
        context_label: String,
        start_pos_ms: Option<u64>,
    ) -> Result<PlaybackSnapshot, String> {
        self.persist_current_progress(true);
        let track = {
            let mut guard = self.state.lock().unwrap();
            guard
                .queue
                .play_context(tracks, index, shuffle, context_label)
                .ok_or_else(|| format!("Track index {index} out of bounds"))?
        };
        self.activate_track(track, start_pos_ms)
    }

    /// Shuffles `tracks` into a new playback context and begins playing the first shuffled item.
    ///
    /// Returns an error if `tracks` is empty or the backend fails to load the selected track.
    pub fn shuffle_all(
        &self,
        tracks: Vec<AudioTrackItem>,
        context_label: String,
    ) -> Result<PlaybackSnapshot, String> {
        self.persist_current_progress(true);
        let track = {
            let mut guard = self.state.lock().unwrap();
            guard
                .queue
                .shuffle_all(tracks, context_label)
                .ok_or_else(|| "Cannot shuffle an empty track list".to_string())?
        };
        self.activate_track(track, None)
    }

    /// Transitions controller state and backend to `track` at the resolved position and speed.
    ///
    /// Snapshots `prev_state` before mutating controller state; if `set_crossfade_ms` or
    /// `load_and_play` fails, rolls back both `backend.set_speed(prev_state.2.speed)` and the
    /// in-memory snapshot/`backend_loaded`/`last_progress_persist` fields.
    /// Lock is dropped before all backend, DB, and Tauri emit calls.
    fn activate_track(
        &self,
        track: AudioTrackItem,
        explicit_start_ms: Option<u64>,
    ) -> Result<PlaybackSnapshot, String> {
        let music_speed = self.state.lock().unwrap().music_speed;
        let (resolved_start_ms, resolved_speed) =
            self.resolve_start_state(&track, explicit_start_ms, music_speed);

        let (next_track, eff_cf, snap, q_snap, prev_state) = {
            let mut guard = self.state.lock().unwrap();
            let prev_state = (
                guard.backend_loaded,
                guard.last_progress_persist,
                guard.snapshot.clone(),
            );
            let next_track = guard.queue.peek_next();
            let eff_cf =
                effective_crossfade_for(&track, next_track.as_ref(), guard.requested_crossfade_ms);
            guard.backend_loaded = true;
            guard.last_progress_persist = Some(Instant::now());
            guard.snapshot.current_track = Some(track.clone());
            guard.snapshot.current_index = guard.queue.current_context_index();
            guard.snapshot.queue_len = guard.queue.total_len();
            guard.snapshot.position_ms = resolved_start_ms;
            guard.snapshot.duration_ms = track.duration_ms;
            guard.snapshot.status = PlaybackStatus::Buffering;
            guard.snapshot.crossfade_ms = eff_cf;
            guard.snapshot.requested_crossfade_ms = guard.requested_crossfade_ms;
            guard.snapshot.shuffle_enabled = guard.queue.shuffle_enabled();
            guard.snapshot.repeat_mode = guard.queue.repeat_mode();
            guard.snapshot.speed = resolved_speed;
            (
                next_track,
                eff_cf,
                guard.snapshot.clone(),
                guard.queue.snapshot(),
                prev_state,
            )
        };

        let _ = self.backend.set_speed(resolved_speed);
        let load_res = self
            .backend
            .set_crossfade_ms(eff_cf)
            .and_then(|()| self.backend.load_and_play(track, resolved_start_ms));
        if let Err(err) = load_res {
            // Roll back backend speed and controller snapshot on load failure to stay consistent.
            let _ = self.backend.set_speed(prev_state.2.speed);
            let mut guard = self.state.lock().unwrap();
            guard.backend_loaded = prev_state.0;
            guard.last_progress_persist = prev_state.1;
            guard.snapshot = prev_state.2;
            return Err(err);
        }
        let _ = self.backend.stage_next(next_track);
        self.persist_queue_now();
        self.emit_snapshot(&snap);
        self.emit_queue(&q_snap);
        Ok(snap)
    }

    /// Resolves `(start_pos_ms, speed)` for `track`, also marking the track played in the DB.
    ///
    /// - Music uses `explicit_pos_ms.unwrap_or(0)` and global `music_speed`.
    /// - Audiobooks restore saved `playback_speed` (clamped to `0.5..=3.0`, default `1.0`) and
    ///   saved `position_ms` when `explicit_pos_ms` is `None`, `position_ms > 0`, and at least
    ///   `2_000` ms remain before `duration_ms` (or `duration_ms == 0`).
    fn resolve_start_state(
        &self,
        track: &AudioTrackItem,
        explicit_pos_ms: Option<u64>,
        music_speed: f32,
    ) -> (u64, f32) {
        let Some(db) = &self.db else {
            let speed = if track.media_type == MediaType::Audiobook {
                1.0
            } else {
                music_speed
            };
            return (explicit_pos_ms.unwrap_or(0), speed);
        };
        if let Ok(Some(record)) = db.get_track_by_uri(&track.uri) {
            let _ = db.mark_track_played(record.id);

            if track.media_type != MediaType::Audiobook {
                return (explicit_pos_ms.unwrap_or(0), music_speed);
            }

            if let Ok(Some(progress)) = db.get_audiobook_progress(record.id) {
                let pos = match explicit_pos_ms {
                    Some(ms) => ms,
                    None => {
                        if progress.position_ms > 0
                            && (track.duration_ms == 0
                                || progress.position_ms < track.duration_ms.saturating_sub(2_000))
                        {
                            progress.position_ms
                        } else {
                            0
                        }
                    }
                };
                return (pos, progress.playback_speed.clamp(0.5, 3.0));
            }
            return (explicit_pos_ms.unwrap_or(0), 1.0);
        }

        let speed = if track.media_type == MediaType::Audiobook {
            1.0
        } else {
            music_speed
        };
        (explicit_pos_ms.unwrap_or(0), speed)
    }

    /// Persists current EQ, preset name, `requested_crossfade_ms`, and `music_speed`.
    fn persist_audio_settings_now(&self) {
        let Some(db) = &self.db else {
            return;
        };
        let settings = {
            let guard = self.state.lock().unwrap();
            PersistedAudioSettings {
                eq: guard.snapshot.eq.clone(),
                active_eq_preset: guard.active_eq_preset.clone(),
                crossfade_ms: guard.requested_crossfade_ms,
                music_speed: guard.music_speed,
            }
        };
        let _ = db.save_audio_settings(&settings);
    }

    /// Persists the serialized queue structure alongside the current `position_ms`.
    fn persist_queue_now(&self) {
        let Some(db) = &self.db else {
            return;
        };
        let persisted = {
            let guard = self.state.lock().unwrap();
            guard.queue.to_persisted(guard.snapshot.position_ms)
        };
        let _ = db.save_queue_state(&persisted);
    }

    /// Writes current playback position to the DB (and audiobook progress + chapter index).
    ///
    /// When `force` is `false`, writes are throttled to at most once every `5` seconds.
    fn persist_current_progress(&self, force: bool) {
        let Some(db) = &self.db else {
            return;
        };
        let (track_opt, pos_ms, speed) = {
            let mut guard = self.state.lock().unwrap();
            if !force {
                if let Some(last) = guard.last_progress_persist {
                    if last.elapsed() < Duration::from_secs(5) {
                        return;
                    }
                }
            }
            guard.last_progress_persist = Some(Instant::now());
            (
                guard.snapshot.current_track.clone(),
                guard.snapshot.position_ms,
                guard.snapshot.speed,
            )
        };

        let _ = db.update_queue_position(pos_ms);

        let Some(track) = track_opt else {
            return;
        };
        if track.media_type != MediaType::Audiobook {
            return;
        }
        if let Ok(Some(record)) = db.get_track_by_uri(&track.uri) {
            let chapter_index = db
                .get_chapters(record.id)
                .ok()
                .and_then(|chs| {
                    chs.iter()
                        .rfind(|c| c.start_ms <= pos_ms)
                        .map(|c| c.index)
                })
                .unwrap_or(0);
            let _ = db.save_audiobook_progress(record.id, pos_ms, chapter_index, speed);
        }
    }

    /// Resumes playback. If the backend has not yet loaded the restored track (`!backend_loaded`),
    /// performs a cold resume via [`Self::activate_track`] at the saved `position_ms`.
    pub fn play(&self) -> Result<PlaybackSnapshot, String> {
        let cold_resume = {
            let guard = self.state.lock().unwrap();
            if !guard.backend_loaded {
                guard
                    .snapshot
                    .current_track
                    .clone()
                    .map(|t| (t, guard.snapshot.position_ms))
            } else {
                None
            }
        };

        if let Some((track, pos_ms)) = cold_resume {
            return self.activate_track(track, Some(pos_ms));
        }

        self.backend.play()?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.status = PlaybackStatus::Playing;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Pauses output and forces an immediate DB progress save.
    pub fn pause(&self) -> Result<PlaybackSnapshot, String> {
        self.backend.pause()?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.status = PlaybackStatus::Paused;
            guard.snapshot.clone()
        };
        self.persist_current_progress(true);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Toggles between [`Self::pause`] (when `Playing`) and [`Self::play`] (all other states).
    pub fn toggle_play_pause(&self) -> Result<PlaybackSnapshot, String> {
        let status = self.state.lock().unwrap().snapshot.status;
        if status == PlaybackStatus::Playing {
            self.pause()
        } else {
            self.play()
        }
    }

    /// Manually skips to the next queued track (`auto_completed = false`).
    pub fn next(&self) -> Result<PlaybackSnapshot, String> {
        self.advance_queue(false)
    }

    /// Advances the queue to the next track, or transitions to [`PlaybackStatus::Stopped`] and
    /// clears `backend_loaded` when the queue is exhausted.
    fn advance_queue(&self, auto_completed: bool) -> Result<PlaybackSnapshot, String> {
        self.persist_current_progress(true);
        let next_track = {
            let mut guard = self.state.lock().unwrap();
            guard.queue.advance_next(auto_completed)
        };

        if let Some(track) = next_track {
            self.activate_track(track, Some(0))
        } else {
            let (snap, q_snap) = {
                let mut guard = self.state.lock().unwrap();
                guard.backend_loaded = false;
                guard.snapshot.current_track = None;
                guard.snapshot.current_index = None;
                guard.snapshot.queue_len = 0;
                guard.snapshot.position_ms = 0;
                guard.snapshot.duration_ms = 0;
                guard.snapshot.status = PlaybackStatus::Stopped;
                (guard.snapshot.clone(), guard.queue.snapshot())
            };
            let _ = self.backend.stage_next(None);
            self.persist_queue_now();
            self.emit_snapshot(&snap);
            self.emit_queue(&q_snap);
            Ok(snap)
        }
    }

    /// Restarts the current track if `position_ms > 3_000` ms; otherwise activates the previous
    /// track in queue history at `0` ms.
    pub fn previous(&self) -> Result<PlaybackSnapshot, String> {
        self.persist_current_progress(true);
        let (should_restart, prev_track) = {
            let mut guard = self.state.lock().unwrap();
            if guard.snapshot.position_ms > 3_000 {
                (true, None)
            } else {
                (false, guard.queue.step_previous())
            }
        };

        if should_restart {
            return self.seek(0);
        }

        if let Some(track) = prev_track {
            self.activate_track(track, Some(0))
        } else {
            Ok(self.get_snapshot())
        }
    }

    /// Seeks the backend to `pos_ms` ms, updates the snapshot, and forces progress persistence.
    pub fn seek(&self, pos_ms: u64) -> Result<PlaybackSnapshot, String> {
        self.backend.seek(pos_ms)?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.position_ms = pos_ms;
            guard.snapshot.clone()
        };
        self.persist_current_progress(true);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Sets linear output gain (non-finite defaults to `1.0`; finite clamped to `0.0..=1.0`).
    ///
    /// Calls the backend before updating `snapshot.volume` so failures leave state untouched.
    pub fn set_volume(&self, gain: f32) -> Result<PlaybackSnapshot, String> {
        let clamped = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.backend.set_volume(clamped)?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.volume = clamped;
            guard.snapshot.clone()
        };
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Sets playback speed multiplier (non-finite defaults to `1.0`; finite clamped to `0.5..=3.0`).
    ///
    /// Calls `backend.set_speed` **before** locking/mutating state so a backend error leaves
    /// `music_speed`, `snapshot.speed`, and persisted DB values unchanged.
    ///
    /// Per-audiobook speed isolation: when the active track is [`MediaType::Audiobook`], only
    /// `snapshot.speed` and that book's DB progress row are updated — global `music_speed` is untouched.
    pub fn set_speed(&self, rate: f32) -> Result<PlaybackSnapshot, String> {
        let clamped = if rate.is_finite() {
            rate.clamp(0.5, 3.0)
        } else {
            1.0
        };
        self.backend.set_speed(clamped)?;
        let (is_audiobook, snap) = {
            let mut guard = self.state.lock().unwrap();
            let is_book = guard
                .snapshot
                .current_track
                .as_ref()
                .is_some_and(|t| t.media_type == MediaType::Audiobook);
            if !is_book {
                guard.music_speed = clamped;
            }
            guard.snapshot.speed = clamped;
            (is_book, guard.snapshot.clone())
        };
        if is_audiobook {
            self.persist_current_progress(true);
        } else {
            self.persist_audio_settings_now();
        }
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Sets the user crossfade preference in ms (clamped to `0..=12_000` ms) and pushes the
    /// effective crossfade ([`effective_crossfade_for`]) to the backend.
    ///
    /// Note: in-memory state is updated before calling `backend.set_crossfade_ms(eff)?`.
    pub fn set_crossfade_ms(&self, duration_ms: u32) -> Result<PlaybackSnapshot, String> {
        let clamped = duration_ms.min(12_000);
        let (eff, snap) = {
            let mut guard = self.state.lock().unwrap();
            guard.requested_crossfade_ms = clamped;
            guard.snapshot.requested_crossfade_ms = clamped;
            let next = guard.queue.peek_next();
            let eff = match &guard.snapshot.current_track {
                Some(cur) => effective_crossfade_for(cur, next.as_ref(), clamped),
                None => clamped,
            };
            guard.snapshot.crossfade_ms = eff;
            (eff, guard.snapshot.clone())
        };
        self.backend.set_crossfade_ms(eff)?;
        self.persist_audio_settings_now();
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Applies a custom EQ configuration (clears `active_eq_preset` to `None`).
    pub fn set_eq(&self, config: EqConfig) -> Result<PlaybackSnapshot, String> {
        self.set_eq_with_preset(config, None)
    }

    /// Sanitizes and applies an EQ configuration (in dB) along with its optional preset label.
    ///
    /// Non-finite `preamp_db` / `bands_db` values are replaced with `0.0` dB and all values are
    /// clamped to `-12.0..=12.0` dB before calling `backend.set_eq`. State and DB are updated only
    /// if the backend succeeds.
    pub fn set_eq_with_preset(
        &self,
        mut config: EqConfig,
        preset_name: Option<String>,
    ) -> Result<PlaybackSnapshot, String> {
        config.preamp_db = if config.preamp_db.is_finite() {
            config.preamp_db.clamp(-12.0, 12.0)
        } else {
            0.0
        };
        for g in &mut config.bands_db {
            *g = if g.is_finite() {
                g.clamp(-12.0, 12.0)
            } else {
                0.0
            };
        }
        self.backend.set_eq(config.clone())?;
        let snap = {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot.eq = config;
            guard.active_eq_preset = preset_name.clone();
            guard.snapshot.active_eq_preset = preset_name;
            guard.snapshot.clone()
        };
        self.persist_audio_settings_now();
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    /// Returns a cloned snapshot of the current queue sections and shuffle/repeat flags.
    pub fn get_queue_snapshot(&self) -> QueueSnapshot {
        self.state.lock().unwrap().queue.snapshot()
    }

    /// Inserts `track` at the front of the user "Up Next" queue and re-stages the backend.
    pub fn enqueue_next(&self, track: AudioTrackItem) -> Result<QueueSnapshot, String> {
        self.try_mutate_queue(|q| q.enqueue_next(track))
    }

    /// Appends `track` to the end of the user "Up Next" queue and re-stages the backend.
    pub fn enqueue_end(&self, track: AudioTrackItem) -> Result<QueueSnapshot, String> {
        self.try_mutate_queue(|q| q.enqueue_end(track))
    }

    /// Reorders an item within the combined "Up Next" list (`from_idx`, `to_idx` are 0-based).
    pub fn reorder_up_next(&self, from_idx: usize, to_idx: usize) -> Result<QueueSnapshot, String> {
        self.try_mutate_queue(|q| q.reorder_up_next(from_idx, to_idx))
    }

    /// Removes the item at 0-based `index` from "Up Next" and re-stages the backend.
    pub fn remove_up_next(&self, index: usize) -> Result<QueueSnapshot, String> {
        self.try_mutate_queue(|q| q.remove_up_next(index))
    }

    /// Promotes a context track at 0-based `index` into the user queue.
    pub fn promote_to_user_queue(&self, index: usize) -> Result<QueueSnapshot, String> {
        self.try_mutate_queue(|q| q.promote_to_user_queue(index).map(|_| ()))
    }

    /// Clears all manually queued tracks while preserving the underlying context queue.
    pub fn clear_user_queue(&self) -> QueueSnapshot {
        self.mutate_queue(|q| q.clear_user_queue())
    }

    /// Jumps directly to 0-based `index` in "Up Next" and activates it from `0` ms.
    pub fn jump_to_up_next(&self, index: usize) -> Result<PlaybackSnapshot, String> {
        self.persist_current_progress(true);
        let track = {
            let mut guard = self.state.lock().unwrap();
            guard
                .queue
                .jump_to_up_next(index)
                .ok_or_else(|| format!("Queue index {index} out of bounds"))?
        };
        self.activate_track(track, Some(0))
    }

    /// Enables or disables shuffle, recomputes effective crossfade, and re-stages the next track.
    pub fn set_shuffle(&self, enabled: bool) -> QueueSnapshot {
        self.mutate_queue(|q| q.set_shuffle(enabled))
    }

    /// Updates repeat mode, recomputes effective crossfade, and re-stages the next track.
    pub fn set_repeat(&self, mode: RepeatMode) -> QueueSnapshot {
        self.mutate_queue(|q| q.set_repeat(mode))
    }

    /// Convenience wrapper over [`Self::try_mutate_queue`] for infallible queue mutations.
    fn mutate_queue<F>(&self, f: F) -> QueueSnapshot
    where
        F: FnOnce(&mut QueueManager),
    {
        self.try_mutate_queue(|q| {
            f(q);
            Ok(())
        })
        .unwrap()
    }

    /// Applies a queue mutation under lock, then updates effective crossfade, re-stages the next
    /// track, persists the queue, and emits both `playback-state` and `queue-updated` events.
    fn try_mutate_queue<F>(&self, f: F) -> Result<QueueSnapshot, String>
    where
        F: FnOnce(&mut QueueManager) -> Result<(), String>,
    {
        let (q_snap, snap, next_track, eff_cf) = {
            let mut guard = self.state.lock().unwrap();
            f(&mut guard.queue)?;
            let next_track = guard.queue.peek_next();
            let eff_cf = match &guard.snapshot.current_track {
                Some(cur) => {
                    effective_crossfade_for(cur, next_track.as_ref(), guard.requested_crossfade_ms)
                }
                None => guard.requested_crossfade_ms,
            };
            guard.snapshot.queue_len = guard.queue.total_len();
            guard.snapshot.shuffle_enabled = guard.queue.shuffle_enabled();
            guard.snapshot.repeat_mode = guard.queue.repeat_mode();
            guard.snapshot.crossfade_ms = eff_cf;
            (
                guard.queue.snapshot(),
                guard.snapshot.clone(),
                next_track,
                eff_cf,
            )
        };

        let _ = self.backend.set_crossfade_ms(eff_cf);
        let _ = self.backend.stage_next(next_track);
        self.persist_queue_now();
        self.emit_snapshot(&snap);
        self.emit_queue(&q_snap);
        Ok(q_snap)
    }

    /// Returns a cloned copy of the current [`PlaybackSnapshot`].
    pub fn get_snapshot(&self) -> PlaybackSnapshot {
        self.state.lock().unwrap().snapshot.clone()
    }

    /// Processes an incoming [`AudioEvent`] from either the desktop worker or Android event thread.
    ///
    /// Always re-emits the raw event on `marcy://audio-event` first, then updates controller state.
    /// A `duration_ms` of `0` is ignored so transient backend ticks never erase a known duration.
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
                self.persist_current_progress(false);
                self.emit_snapshot(&snap);
            }
            AudioEvent::TrackCompleted => {
                let _ = self.advance_queue(true);
            }
            AudioEvent::TrackTransitioned {
                uri,
                position_ms,
                duration_ms,
            } => {
                self.handle_track_transitioned(&uri, position_ms, duration_ms);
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

    /// Reconciles controller/queue state after a backend natively crossfaded into `uri`.
    ///
    /// Unlike [`Self::activate_track`], this **never** calls `load_and_play` because the backend
    /// is already playing the incoming deck. Guards against stale/duplicate notifications by
    /// confirming `queue.peek_next().uri == uri` before advancing.
    fn handle_track_transitioned(&self, uri: &str, position_ms: u64, duration_ms: u64) {
        self.persist_current_progress(true);
        let (music_speed, peek_uri) = {
            let guard = self.state.lock().unwrap();
            (
                guard.music_speed,
                guard.queue.peek_next().map(|t| t.uri),
            )
        };

        // Ignore stale or out-of-order transition notifications if the queue changed mid-fade.
        if peek_uri.as_deref() != Some(uri) {
            return;
        }

        let next_track = {
            let mut guard = self.state.lock().unwrap();
            guard.queue.advance_next(true)
        };

        let Some(track) = next_track else {
            return;
        };

        let (_, resolved_speed) = self.resolve_start_state(&track, Some(position_ms), music_speed);
        let (staged_next, eff_cf, snap, q_snap) = {
            let mut guard = self.state.lock().unwrap();
            let staged_next = guard.queue.peek_next();
            let eff_cf = effective_crossfade_for(
                &track,
                staged_next.as_ref(),
                guard.requested_crossfade_ms,
            );
            guard.backend_loaded = true;
            guard.last_progress_persist = Some(Instant::now());
            guard.snapshot.current_track = Some(track.clone());
            guard.snapshot.current_index = guard.queue.current_context_index();
            guard.snapshot.queue_len = guard.queue.total_len();
            guard.snapshot.position_ms = position_ms;
            guard.snapshot.duration_ms = if duration_ms > 0 {
                duration_ms
            } else {
                track.duration_ms
            };
            guard.snapshot.status = PlaybackStatus::Playing;
            guard.snapshot.crossfade_ms = eff_cf;
            guard.snapshot.requested_crossfade_ms = guard.requested_crossfade_ms;
            guard.snapshot.shuffle_enabled = guard.queue.shuffle_enabled();
            guard.snapshot.repeat_mode = guard.queue.repeat_mode();
            guard.snapshot.speed = resolved_speed;
            (
                staged_next,
                eff_cf,
                guard.snapshot.clone(),
                guard.queue.snapshot(),
            )
        };

        let _ = self.backend.set_speed(resolved_speed);
        let _ = self.backend.set_crossfade_ms(eff_cf);
        let _ = self.backend.stage_next(staged_next);
        self.persist_queue_now();
        self.emit_snapshot(&snap);
        self.emit_queue(&q_snap);
    }

    /// Emits `marcy://playback-state` to the frontend webview when attached.
    fn emit_snapshot(&self, snap: &PlaybackSnapshot) {
        if let Some(app) = &self.app {
            let _ = app.emit("marcy://playback-state", snap);
        }
    }

    /// Emits `marcy://queue-updated` to the frontend webview when attached.
    fn emit_queue(&self, queue: &QueueSnapshot) {
        if let Some(app) = &self.app {
            let _ = app.emit("marcy://queue-updated", queue);
        }
    }

    /// Emits the raw backend [`AudioEvent`] on `marcy://audio-event` when attached.
    fn emit_event(&self, event: &AudioEvent) {
        if let Some(app) = &self.app {
            let _ = app.emit("marcy://audio-event", event);
        }
    }
}

/// Computes the effective crossfade duration (in ms) for a transition from `current` to `next`.
///
/// Forces `0` ms whenever either `current` or `next` is [`MediaType::Audiobook`] so spoken-word
/// chapters never overlap; otherwise clamps `requested_ms` to `0..=12_000` ms.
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

        let snap = controller.set_tracks_and_play(tracks, 0, None).unwrap();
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
        let snap = controller.set_tracks_and_play(vec![book], 0, None).unwrap();
        assert_eq!(snap.crossfade_ms, 0);
    }

    #[test]
    fn crossfade_transition_and_per_audiobook_speed_isolation() {
        use crate::db::{FolderKind, NewTrackInput};

        let db = Arc::new(Database::open_in_memory().unwrap());
        let folder = db
            .upsert_folder("/mix", "Mix", FolderKind::Music)
            .unwrap();
        for (name, mt, dur) in [
            ("SongA", MediaType::Music, 180_000u64),
            ("SongB", MediaType::Music, 180_000u64),
            ("BookA", MediaType::Audiobook, 3_600_000u64),
        ] {
            db.upsert_track_with_chapters(
                &NewTrackInput {
                    folder_id: folder.id,
                    uri: format!("file:///{name}.mp3"),
                    file_name: format!("{name}.mp3"),
                    media_type: mt,
                    title: name.into(),
                    artist: "Marcy".into(),
                    album_artist: "Marcy".into(),
                    album: "Nightosphere".into(),
                    track_no: None,
                    disc_no: None,
                    duration_ms: dur,
                    art_hash: None,
                    mtime: 1,
                    size_bytes: 1024,
                    lrc_uri: None,
                    series: None,
                    series_index: None,
                    subtitle: None,
                    parent_dir: None,
                    scanned_folder_kind: FolderKind::Music,
                    metadata_version: crate::db::CURRENT_METADATA_VERSION,
                },
                &[],
            )
            .unwrap();
        }

        let mock = Arc::new(MockBackend::default());
        let controller: PlayerController<Wry> = PlayerController::new(mock.clone(), None).with_db(db);
        controller.set_crossfade_ms(6000).unwrap();

        let song_a = sample_track("SongA", MediaType::Music);
        let song_b = sample_track("SongB", MediaType::Music);
        let book_a = sample_track("BookA", MediaType::Audiobook);

        controller
            .play_context(vec![song_a.clone(), song_b.clone()], 0, false, "Music".into(), None)
            .unwrap();
        let before_loads = mock
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("load:"))
            .count();

        // Crossfade transitioned natively from SongA to SongB without calling load_and_play again
        controller.handle_backend_event(AudioEvent::TrackTransitioned {
            uri: song_b.uri.clone(),
            position_ms: 0,
            duration_ms: 180_000,
        });
        let after_loads = mock
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("load:"))
            .count();
        assert_eq!(after_loads, before_loads);
        assert_eq!(
            controller.get_snapshot().current_track.as_ref().unwrap().uri,
            song_b.uri
        );

        // Switch to BookA and set 1.75x speed; switching back to SongA keeps music at 1.0x
        controller
            .play_context(vec![book_a.clone()], 0, false, "Books".into(), None)
            .unwrap();
        controller.set_speed(1.75).unwrap();
        assert!((controller.get_snapshot().speed - 1.75).abs() < 0.01);

        let song_snap = controller
            .play_context(vec![song_a.clone()], 0, false, "Music".into(), None)
            .unwrap();
        assert!((song_snap.speed - 1.0).abs() < 0.01);

        // Returning to BookA restores saved 1.75x speed
        let book_snap = controller
            .play_context(vec![book_a], 0, false, "Books".into(), None)
            .unwrap();
        assert!((book_snap.speed - 1.75).abs() < 0.01);
    }
}
