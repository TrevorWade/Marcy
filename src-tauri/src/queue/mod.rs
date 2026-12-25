//! Playback queue state machine owned by `PlayerController` and persisted to SQLite.
//!
//! Core invariants:
//! - **Audiobook vs. music isolation**: a queue contains strictly one `MediaType` at a time.
//!   Starting a new context drops incompatible history/`user_queue` entries, manual enqueue
//!   returns `Err` on mismatch, and `from_persisted` sanitizes mixed snapshots on restore.
//! - **Two-tier up-next queue**: `user_queue` always drains ahead of `context_queue` (even
//!   when shuffle is enabled). Unified up-next indices address `user_queue` first, then
//!   `context_queue` (`ctx_idx = index - user_queue.len()`).
//! - **True Fisher-Yates shuffle**: `original_order` preserves the unshuffled context so
//!   toggling shuffle off/on or wrapping under `RepeatMode::All` rebuilds `context_queue`
//!   without repetition in a single cycle.
//! - **Bounded history**: `history` is capped at `MAX_HISTORY` (200) entries, evicting oldest first.
//!
//! Serialized snapshots (`QueueSnapshot`) are returned by the `queue_*` Tauri commands in
//! `src/lib.rs`, and `PersistedQueueState` round-trips through `Database::save_queue_state`
//! / `Database::load_queue_state`.

use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::audio::{AudioTrackItem, MediaType, RepeatMode};
use crate::db::PersistedQueueState;

/// Maximum number of recently played tracks retained for `step_previous`.
const MAX_HISTORY: usize = 200;

/// Serializable view of the queue exposed over Tauri IPC (`queue_*` commands).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSnapshot {
    pub current: Option<AudioTrackItem>,
    pub user_queue: Vec<AudioTrackItem>,
    pub context_queue: Vec<AudioTrackItem>,
    pub history_len: usize,
    pub shuffle_enabled: bool,
    pub repeat_mode: RepeatMode,
    pub context_label: String,
}

/// Strict Fisher-Yates shuffle: every permutation has equal 1/N! probability
/// with zero weighted repetition.
pub fn fisher_yates_shuffle<T, R: Rng>(items: &mut [T], rng: &mut R) {
    for i in (1..items.len()).rev() {
        let j = rng.random_range(0..=i);
        items.swap(i, j);
    }
}

/// In-memory queue state managing the active track, history stack, manual `user_queue`,
/// context playback order (`context_queue`), and unshuffled `original_order`.
#[derive(Debug, Clone, Default)]
pub struct QueueManager {
    current: Option<AudioTrackItem>,
    history: Vec<AudioTrackItem>,
    user_queue: Vec<AudioTrackItem>,
    context_queue: Vec<AudioTrackItem>,
    original_order: Vec<AudioTrackItem>,
    shuffle_enabled: bool,
    repeat_mode: RepeatMode,
    context_label: String,
}

impl QueueManager {
    /// Creates an empty queue with shuffle off and `RepeatMode::Off`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconstructs a `QueueManager` from SQLite state, sanitizing any mixed music/audiobook
    /// items to match the restored `current_track`'s `MediaType`.
    pub fn from_persisted(state: PersistedQueueState) -> Self {
        let mut mgr = Self {
            current: state.current_track,
            history: state.history,
            user_queue: state.user_queue,
            context_queue: state.context_queue,
            original_order: state.original_order,
            shuffle_enabled: state.shuffle_enabled,
            repeat_mode: RepeatMode::from_str(&state.repeat_mode),
            context_label: state.context_label,
        };
        // Guard against corrupt or legacy persisted rows mixing audiobooks and songs.
        if let Some(cur) = mgr.current.as_ref().map(|t| t.media_type) {
            mgr.retain_media_type(cur);
        }
        mgr
    }

    /// Returns the active `MediaType` enforced for new enqueues, checking `current`,
    /// then `user_queue`, then `context_queue`.
    fn active_media_type(&self) -> Option<MediaType> {
        self.current
            .as_ref()
            .or_else(|| self.user_queue.first())
            .or_else(|| self.context_queue.first())
            .map(|t| t.media_type)
    }

    /// Drops any items from history, `user_queue`, `context_queue`, and `original_order`
    /// that do not match `media_type`.
    fn retain_media_type(&mut self, media_type: MediaType) {
        self.history.retain(|t| t.media_type == media_type);
        self.user_queue.retain(|t| t.media_type == media_type);
        self.context_queue.retain(|t| t.media_type == media_type);
        self.original_order.retain(|t| t.media_type == media_type);
    }

    /// Captures the full queue state plus `current_position_ms` (in ms) for SQLite persistence.
    pub fn to_persisted(&self, current_position_ms: u64) -> PersistedQueueState {
        PersistedQueueState {
            current_track: self.current.clone(),
            current_position_ms,
            shuffle_enabled: self.shuffle_enabled,
            repeat_mode: self.repeat_mode.as_str().to_string(),
            context_label: self.context_label.clone(),
            history: self.history.clone(),
            user_queue: self.user_queue.clone(),
            context_queue: self.context_queue.clone(),
            original_order: self.original_order.clone(),
        }
    }

    /// Returns the currently loaded track, if any.
    pub fn current(&self) -> Option<&AudioTrackItem> {
        self.current.as_ref()
    }

    /// Returns whether Fisher-Yates shuffle is currently active for `context_queue`.
    pub fn shuffle_enabled(&self) -> bool {
        self.shuffle_enabled
    }

    /// Returns the active `RepeatMode` (`Off`, `All`, or `One`).
    pub fn repeat_mode(&self) -> RepeatMode {
        self.repeat_mode
    }

    /// Returns the combined length of `user_queue` and `context_queue`.
    pub fn up_next_len(&self) -> usize {
        self.user_queue.len() + self.context_queue.len()
    }

    /// Returns total tracks in the active queue (`current` + `up_next_len()`).
    pub fn total_len(&self) -> usize {
        usize::from(self.current.is_some()) + self.up_next_len()
    }

    /// Returns the 0-based index of `current` within `original_order`, matched by URI.
    pub fn current_context_index(&self) -> Option<usize> {
        let cur = self.current.as_ref()?;
        self.original_order.iter().position(|t| t.uri == cur.uri)
    }

    /// Replaces the playback context starting at `items[start_idx]` (0-based).
    ///
    /// Filters `items` to the `MediaType` of `items[start_idx]`, strips mismatched items
    /// from `history` and `user_queue`, records the previous track in history only if its
    /// `MediaType` matches, and optionally Fisher-Yates shuffles the remaining context tracks.
    /// Returns `None` if `items` is empty or `start_idx` is out of bounds.
    pub fn play_context(
        &mut self,
        items: Vec<AudioTrackItem>,
        start_idx: usize,
        shuffle: bool,
        context_label: String,
    ) -> Option<AudioTrackItem> {
        if items.is_empty() || start_idx >= items.len() {
            return None;
        }
        let target_type = items[start_idx].media_type;
        if let Some(prev) = self.current.take() {
            if prev.media_type == target_type {
                self.push_history(prev);
            }
        }
        self.history.retain(|t| t.media_type == target_type);
        self.user_queue.retain(|t| t.media_type == target_type);

        // Remap `start_idx` while filtering so mixed input lists still start on the chosen track.
        let mut filtered = Vec::with_capacity(items.len());
        let mut filtered_start_idx = 0usize;
        for (orig_idx, item) in items.into_iter().enumerate() {
            if item.media_type == target_type {
                if orig_idx == start_idx {
                    filtered_start_idx = filtered.len();
                }
                filtered.push(item);
            }
        }
        if filtered.is_empty() || filtered_start_idx >= filtered.len() {
            return None;
        }

        let selected = filtered[filtered_start_idx].clone();
        self.original_order = filtered.clone();
        self.context_label = context_label;
        self.shuffle_enabled = shuffle;
        self.current = Some(selected.clone());

        if shuffle {
            // Exclude the already-selected track so it cannot repeat in this shuffle cycle.
            let mut remaining: Vec<AudioTrackItem> = filtered
                .into_iter()
                .enumerate()
                .filter_map(|(idx, item)| (idx != filtered_start_idx).then_some(item))
                .collect();
            let mut rng = rand::rng();
            fisher_yates_shuffle(&mut remaining, &mut rng);
            self.context_queue = remaining;
        } else {
            self.context_queue = filtered
                .into_iter()
                .skip(filtered_start_idx + 1)
                .collect();
        }

        Some(selected)
    }

    /// Shuffles all eligible tracks into a new context queue and returns the first track.
    ///
    /// Prefers `MediaType::Music` when present; if `items` contains no music tracks, falls
    /// back to the `MediaType` of `items[0]` so audiobooks stay separated.
    pub fn shuffle_all(
        &mut self,
        items: Vec<AudioTrackItem>,
        context_label: String,
    ) -> Option<AudioTrackItem> {
        if items.is_empty() {
            return None;
        }
        let mut music_items: Vec<AudioTrackItem> = items
            .iter()
            .filter(|t| t.media_type == MediaType::Music)
            .cloned()
            .collect();
        if music_items.is_empty() {
            let fallback_type = items[0].media_type;
            music_items = items
                .into_iter()
                .filter(|t| t.media_type == fallback_type)
                .collect();
        }
        let target_type = music_items[0].media_type;
        if let Some(prev) = self.current.take() {
            if prev.media_type == target_type {
                self.push_history(prev);
            }
        }
        self.history.retain(|t| t.media_type == target_type);
        self.user_queue.retain(|t| t.media_type == target_type);

        self.original_order = music_items.clone();
        self.context_label = context_label;
        self.shuffle_enabled = true;

        let mut rng = rand::rng();
        fisher_yates_shuffle(&mut music_items, &mut rng);

        let first = music_items.remove(0);
        self.current = Some(first.clone());
        self.context_queue = music_items;
        Some(first)
    }

    /// Enables or disables shuffle while leaving `current` and `user_queue` untouched.
    ///
    /// When enabled, rebuilds `context_queue` by Fisher-Yates shuffling all tracks in
    /// `original_order` except `current`. When disabled, restores the linear slice of
    /// `original_order` strictly following `current` (or the full order if not found).
    pub fn set_shuffle(&mut self, enabled: bool) {
        if self.shuffle_enabled == enabled {
            return;
        }
        self.shuffle_enabled = enabled;
        if enabled {
            if !self.original_order.is_empty() {
                let mut pool = self.original_order.clone();
                if let Some(cur) = &self.current {
                    if let Some(pos) = pool.iter().position(|t| t.uri == cur.uri) {
                        pool.remove(pos);
                    }
                }
                if pool.len() > 1 {
                    let mut rng = rand::rng();
                    fisher_yates_shuffle(&mut pool, &mut rng);
                }
                self.context_queue = pool;
            } else if self.context_queue.len() > 1 {
                let mut rng = rand::rng();
                fisher_yates_shuffle(&mut self.context_queue, &mut rng);
            }
        } else if !self.original_order.is_empty() {
            if let Some(cur) = &self.current {
                if let Some(pos) = self.original_order.iter().position(|t| t.uri == cur.uri) {
                    self.context_queue = self.original_order.iter().skip(pos + 1).cloned().collect();
                    return;
                }
            }
            self.context_queue = self.original_order.clone();
        }
    }

    /// Sets the repeat mode (`Off`, `All`, or `One`).
    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat_mode = mode;
    }

    /// Inserts `track` at the front of `user_queue` so it plays immediately after `current`.
    ///
    /// Returns an error if `track.media_type` conflicts with the active queue's media type.
    pub fn enqueue_next(&mut self, track: AudioTrackItem) -> Result<(), String> {
        if let Some(active) = self.active_media_type() {
            if active != track.media_type {
                return Err("Audiobooks and songs cannot be mixed in the same queue.".to_string());
            }
        }
        self.user_queue.insert(0, track);
        Ok(())
    }

    /// Appends `track` to the end of `user_queue` (FIFO ahead of `context_queue`).
    ///
    /// Returns an error if `track.media_type` conflicts with the active queue's media type.
    pub fn enqueue_end(&mut self, track: AudioTrackItem) -> Result<(), String> {
        if let Some(active) = self.active_media_type() {
            if active != track.media_type {
                return Err("Audiobooks and songs cannot be mixed in the same queue.".to_string());
            }
        }
        self.user_queue.push(track);
        Ok(())
    }

    /// Removes all manually queued tracks while leaving `current` and `context_queue` intact.
    pub fn clear_user_queue(&mut self) {
        self.user_queue.clear();
    }

    /// Moves an up-next track (0-based unified index across `user_queue` then `context_queue`)
    /// into the end of `user_queue` (FIFO: each swiped track stacks underneath previously
    /// queued tracks) without leaving a duplicate copy in `context_queue`.
    ///
    /// Returns an error if `index` is outside `0..up_next_len()`.
    pub fn promote_to_user_queue(&mut self, index: usize) -> Result<AudioTrackItem, String> {
        let user_len = self.user_queue.len();
        if index < user_len {
            let track = self.user_queue.remove(index);
            self.user_queue.push(track.clone());
            return Ok(track);
        }
        let ctx_idx = index - user_len;
        if ctx_idx < self.context_queue.len() {
            let track = self.context_queue.remove(ctx_idx);
            self.user_queue.push(track.clone());
            return Ok(track);
        }
        Err(format!("Queue promote index {index} out of bounds"))
    }

    /// Moves an item within the unified up-next list (`user_queue` followed by `context_queue`),
    /// shifting the boundary between the two sections when an item crosses it.
    ///
    /// Indices are 0-based; returns an error if either index is out of bounds.
    pub fn reorder_up_next(&mut self, from_idx: usize, to_idx: usize) -> Result<(), String> {
        let total = self.up_next_len();
        if from_idx >= total || to_idx >= total {
            return Err(format!(
                "Queue reorder index out of bounds ({from_idx} -> {to_idx}, len={total})"
            ));
        }
        if from_idx == to_idx {
            return Ok(());
        }

        let user_len = self.user_queue.len();
        let mut combined = Vec::with_capacity(total);
        combined.append(&mut self.user_queue);
        combined.append(&mut self.context_queue);

        let item = combined.remove(from_idx);
        combined.insert(to_idx, item);

        // Moving across the `user_queue`/`context_queue` boundary adjusts `user_queue`'s size by 1
        // so dragging a context track up promotes it to the manual queue (and vice versa).
        let new_user_len = match (from_idx < user_len, to_idx < user_len) {
            (true, false) => user_len.saturating_sub(1),
            (false, true) => (user_len + 1).min(total),
            _ => user_len.min(total),
        };

        self.context_queue = combined.split_off(new_user_len);
        self.user_queue = combined;
        Ok(())
    }

    /// Removes the item at 0-based unified index `index` from `user_queue` or `context_queue`.
    ///
    /// Returns an error if `index >= up_next_len()`.
    pub fn remove_up_next(&mut self, index: usize) -> Result<(), String> {
        let user_len = self.user_queue.len();
        if index < user_len {
            self.user_queue.remove(index);
            return Ok(());
        }
        let ctx_idx = index - user_len;
        if ctx_idx < self.context_queue.len() {
            self.context_queue.remove(ctx_idx);
            return Ok(());
        }
        Err(format!("Queue remove index {index} out of bounds"))
    }

    /// Jumps directly to the up-next track at 0-based unified index `index`.
    ///
    /// Pushes the previous `current` onto `history`. Jumping into `context_queue` drops any
    /// skipped context tracks before `ctx_idx` while preserving `user_queue` untouched.
    pub fn jump_to_up_next(&mut self, index: usize) -> Option<AudioTrackItem> {
        let user_len = self.user_queue.len();
        let next = if index < user_len {
            self.user_queue.remove(index)
        } else {
            let ctx_idx = index - user_len;
            if ctx_idx >= self.context_queue.len() {
                return None;
            }
            // Promote selected context track (dropping skipped context items before it)
            let mut rest = self.context_queue.split_off(ctx_idx);
            let picked = rest.remove(0);
            self.context_queue = rest;
            picked
        };

        if let Some(prev) = self.current.take() {
            self.push_history(prev);
        }
        self.current = Some(next.clone());
        Some(next)
    }

    /// Advances playback to the next track following priority:
    /// 1. If `auto_completed` and `RepeatMode::One`, replays `current` (manual Next skips it).
    /// 2. Pops FIFO from `user_queue`.
    /// 3. Pops FIFO from `context_queue`.
    /// 4. Under `RepeatMode::All`, restarts `original_order` (reshuffled if shuffle is enabled).
    /// 5. Otherwise sets `current` to `None` and stops at end of queue.
    pub fn advance_next(&mut self, auto_completed: bool) -> Option<AudioTrackItem> {
        if auto_completed && self.repeat_mode == RepeatMode::One {
            return self.current.clone();
        }

        let finished_uri = self.current.as_ref().map(|t| t.uri.clone());
        if let Some(prev) = self.current.take() {
            self.push_history(prev);
        }

        if !self.user_queue.is_empty() {
            let next = self.user_queue.remove(0);
            self.current = Some(next.clone());
            return Some(next);
        }

        if !self.context_queue.is_empty() {
            let next = self.context_queue.remove(0);
            self.current = Some(next.clone());
            return Some(next);
        }

        if self.repeat_mode == RepeatMode::All && !self.original_order.is_empty() {
            let mut cycle = self.original_order.clone();
            if self.shuffle_enabled && cycle.len() > 1 {
                let mut rng = rand::rng();
                fisher_yates_shuffle(&mut cycle, &mut rng);
                // Avoid playing the just-finished track twice back-to-back across a shuffle wrap.
                if let Some(last_uri) = finished_uri {
                    if cycle[0].uri == last_uri {
                        let last_idx = cycle.len() - 1;
                        cycle.swap(0, last_idx);
                    }
                }
            }
            let next = cycle.remove(0);
            self.context_queue = cycle;
            self.current = Some(next.clone());
            return Some(next);
        }

        None
    }

    /// Steps back to the previous track in `history`, pushing the outgoing `current` onto the
    /// front of `context_queue`.
    ///
    /// When `history` is empty, wraps to `original_order.last()` under `RepeatMode::All`, or
    /// returns `current` unchanged otherwise.
    pub fn step_previous(&mut self) -> Option<AudioTrackItem> {
        if let Some(prev) = self.history.pop() {
            if let Some(cur) = self.current.take() {
                self.context_queue.insert(0, cur);
            }
            self.current = Some(prev.clone());
            return Some(prev);
        }

        if self.repeat_mode == RepeatMode::All && !self.original_order.is_empty() {
            let prev = self.original_order.last().cloned()?;
            if let Some(cur) = self.current.take() {
                self.context_queue.insert(0, cur);
            }
            self.current = Some(prev.clone());
            return Some(prev);
        }

        self.current.clone()
    }

    /// Predicts the next track for gapless/crossfade preloading without mutating queue state.
    ///
    /// Returns `None` at the end of a shuffled `RepeatMode::All` cycle because the next
    /// Fisher-Yates cycle order is only materialized when `advance_next` runs.
    pub fn peek_next(&self) -> Option<AudioTrackItem> {
        if self.repeat_mode == RepeatMode::One {
            return self.current.clone();
        }
        if let Some(t) = self.user_queue.first() {
            return Some(t.clone());
        }
        if let Some(t) = self.context_queue.first() {
            return Some(t.clone());
        }
        if self.repeat_mode == RepeatMode::All && !self.shuffle_enabled {
            return self.original_order.first().cloned();
        }
        None
    }

    /// Returns a cloned snapshot suitable for Tauri IPC serialization.
    pub fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            current: self.current.clone(),
            user_queue: self.user_queue.clone(),
            context_queue: self.context_queue.clone(),
            history_len: self.history.len(),
            shuffle_enabled: self.shuffle_enabled,
            repeat_mode: self.repeat_mode,
            context_label: self.context_label.clone(),
        }
    }

    /// Appends `track` to `history` and evicts the oldest entries if it exceeds `MAX_HISTORY`.
    fn push_history(&mut self, track: AudioTrackItem) {
        self.history.push(track);
        if self.history.len() > MAX_HISTORY {
            let excess = self.history.len() - MAX_HISTORY;
            self.history.drain(0..excess);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MediaType;
    use crate::db::Database;
    use std::collections::HashSet;

    fn mk_track(id: usize) -> AudioTrackItem {
        AudioTrackItem {
            uri: format!("file:///track_{id}.mp3"),
            file_name: format!("track_{id}.mp3"),
            title: format!("Track {id}"),
            artist: "Marceline".to_string(),
            album: "Nightosphere".to_string(),
            duration_ms: 180_000,
            media_type: MediaType::Music,
            size_bytes: 1024,
        }
    }

    #[test]
    fn fisher_yates_no_repetition_full_cycle() {
        let tracks: Vec<AudioTrackItem> = (0..50).map(mk_track).collect();
        let mut q = QueueManager::new();
        let first = q.shuffle_all(tracks.clone(), "All Music".into()).unwrap();

        let mut seen = HashSet::new();
        seen.insert(first.uri.clone());

        while let Some(next) = q.advance_next(true) {
            assert!(
                seen.insert(next.uri.clone()),
                "Duplicate track {} played in single shuffle cycle",
                next.uri
            );
        }

        assert_eq!(seen.len(), 50);
    }

    #[test]
    fn user_queue_takes_priority_over_shuffled_context() {
        let tracks: Vec<AudioTrackItem> = (0..5).map(mk_track).collect();
        let mut q = QueueManager::new();
        q.play_context(tracks, 0, true, "Album".into());

        let manual1 = mk_track(99);
        let manual2 = mk_track(100);
        q.enqueue_end(manual1.clone()).unwrap();
        q.enqueue_next(manual2.clone()).unwrap();

        // manual2 was added with enqueue_next -> plays first; then manual1
        assert_eq!(q.advance_next(false).unwrap().uri, manual2.uri);
        assert_eq!(q.advance_next(false).unwrap().uri, manual1.uri);
        // Then remaining 4 shuffled context tracks
        let mut remaining = 0;
        while q.advance_next(false).is_some() {
            remaining += 1;
        }
        assert_eq!(remaining, 4);
    }

    #[test]
    fn reorder_remove_jump_and_previous_history() {
        let tracks: Vec<AudioTrackItem> = (0..5).map(mk_track).collect();
        let mut q = QueueManager::new();
        q.play_context(tracks, 0, false, "Library".into());
        // Up next is [1, 2, 3, 4]
        q.enqueue_end(mk_track(99)).unwrap(); // user_queue=[99], context=[1,2,3,4]

        // Move context[1] (idx 2 -> track 2) into user_queue position 0
        q.reorder_up_next(2, 0).unwrap();
        let snap = q.snapshot();
        assert_eq!(snap.user_queue.len(), 2);
        assert_eq!(snap.user_queue[0].uri, mk_track(2).uri);

        // Remove track 99 (now at idx 1)
        q.remove_up_next(1).unwrap();
        assert_eq!(q.snapshot().user_queue.len(), 1);

        // Jump to context track 4 (now idx 3: user=[2], context=[1, 3, 4])
        let jumped = q.jump_to_up_next(3).unwrap();
        assert_eq!(jumped.uri, mk_track(4).uri);

        // Previous returns to track 0
        let prev = q.step_previous().unwrap();
        assert_eq!(prev.uri, mk_track(0).uri);
    }

    #[test]
    fn repeat_modes_one_all_and_off() {
        let tracks: Vec<AudioTrackItem> = (0..2).map(mk_track).collect();
        let mut q = QueueManager::new();
        q.play_context(tracks, 0, false, "Album".into());

        q.set_repeat(RepeatMode::One);
        assert_eq!(q.advance_next(true).unwrap().uri, mk_track(0).uri);
        // Manual Next skips RepeatOne
        assert_eq!(q.advance_next(false).unwrap().uri, mk_track(1).uri);

        q.set_repeat(RepeatMode::All);
        assert_eq!(q.advance_next(true).unwrap().uri, mk_track(0).uri);

        q.set_repeat(RepeatMode::Off);
        assert_eq!(q.advance_next(true).unwrap().uri, mk_track(1).uri);
        assert!(q.advance_next(true).is_none());
    }

    #[test]
    fn queue_persists_and_restores_across_sqlite_restart() {
        let db = Database::open_in_memory().unwrap();
        let tracks: Vec<AudioTrackItem> = (0..4).map(mk_track).collect();
        let mut q = QueueManager::new();
        q.play_context(tracks, 1, true, "Nightosphere".into());
        q.enqueue_next(mk_track(77)).unwrap();
        q.set_repeat(RepeatMode::All);

        let before = q.snapshot();
        db.save_queue_state(&q.to_persisted(42_500)).unwrap();

        let loaded = db.load_queue_state().unwrap().unwrap();
        assert_eq!(loaded.current_position_ms, 42_500);
        let restored = QueueManager::from_persisted(loaded);
        let after = restored.snapshot();

        assert_eq!(after.current.unwrap().uri, before.current.unwrap().uri);
        assert_eq!(after.user_queue.len(), 1);
        assert_eq!(after.user_queue[0].uri, mk_track(77).uri);
        assert_eq!(after.context_queue.len(), before.context_queue.len());
        assert!(after.shuffle_enabled);
        assert_eq!(after.repeat_mode, RepeatMode::All);
        assert_eq!(after.context_label, "Nightosphere");
    }

    #[test]
    fn toggle_shuffle_off_and_on_restores_full_context_queue() {
        let tracks: Vec<AudioTrackItem> = (0..10).map(mk_track).collect();
        let mut q = QueueManager::new();
        q.play_context(tracks, 8, true, "All Music".into());
        assert_eq!(q.snapshot().context_queue.len(), 9);

        q.set_shuffle(false);
        assert_eq!(q.snapshot().context_queue.len(), 1);

        q.enqueue_end(mk_track(99)).unwrap();
        q.set_shuffle(true);
        let snap = q.snapshot();
        assert_eq!(snap.current.as_ref().unwrap().uri, mk_track(8).uri);
        assert_eq!(snap.user_queue.len(), 1);
        assert_eq!(snap.context_queue.len(), 9);
        assert!(snap.context_queue.iter().all(|t| t.uri != mk_track(8).uri));
    }

    #[test]
    fn separates_audiobooks_and_music_queues() {
        let mut book = mk_track(500);
        book.media_type = MediaType::Audiobook;
        book.uri = "file:///book.m4b".into();
        book.title = "Dungeon Crawler Carl".into();

        let song1 = mk_track(1);
        let song2 = mk_track(2);

        let mut q = QueueManager::new();
        q.play_context(
            vec![song1.clone(), book.clone(), song2.clone()],
            0,
            false,
            "Mixed".into(),
        )
        .unwrap();

        let snap = q.snapshot();
        assert_eq!(snap.context_queue.len(), 1);
        assert_eq!(snap.context_queue[0].uri, song2.uri);

        // Cannot enqueue audiobook into music queue
        assert!(q.enqueue_next(book.clone()).is_err());
        assert!(q.enqueue_end(book.clone()).is_err());

        // Switching to audiobook strips music history and music user queue
        q.enqueue_end(mk_track(99)).unwrap();
        q.play_context(vec![book.clone()], 0, false, "Audiobooks".into())
            .unwrap();
        let book_snap = q.snapshot();
        assert!(book_snap.user_queue.is_empty());
        assert_eq!(book_snap.history_len, 0);
        assert!(q.enqueue_next(song1.clone()).is_err());

        // Persisted mixed queues are sanitized on restore
        let mut persisted = q.to_persisted(12_000);
        persisted.context_queue.push(song2);
        let restored = QueueManager::from_persisted(persisted).snapshot();
        assert!(restored
            .context_queue
            .iter()
            .all(|t| t.media_type == MediaType::Audiobook));
    }

    #[test]
    fn promote_to_user_queue_stacks_fifo_without_duplicates() {
        let tracks: Vec<AudioTrackItem> = (0..5).map(mk_track).collect();
        let mut q = QueueManager::new();
        // Current: 0, context_queue: [1, 2, 3, 4]
        q.play_context(tracks, 0, false, "Library".into()).unwrap();

        // First swipe left-to-right on Track 3 (unified index 2) -> user=[3], context=[1, 2, 4]
        q.promote_to_user_queue(2).unwrap();
        let snap1 = q.snapshot();
        assert_eq!(snap1.user_queue.len(), 1);
        assert_eq!(snap1.user_queue[0].uri, mk_track(3).uri);
        assert_eq!(snap1.context_queue.len(), 3);

        // Second swipe left-to-right on Track 2 (now at unified index 2: user=[3], ctx=[1, 2, 4])
        // Should stack underneath Track 3 -> user=[3, 2], context=[1, 4]
        q.promote_to_user_queue(2).unwrap();
        let snap2 = q.snapshot();
        assert_eq!(snap2.user_queue.len(), 2);
        assert_eq!(snap2.user_queue[0].uri, mk_track(3).uri);
        assert_eq!(snap2.user_queue[1].uri, mk_track(2).uri);
        assert_eq!(snap2.context_queue.len(), 2);

        // Advance order plays 3, then 2, then 1, then 4
        assert_eq!(q.advance_next(false).unwrap().uri, mk_track(3).uri);
        assert_eq!(q.advance_next(false).unwrap().uri, mk_track(2).uri);
        assert_eq!(q.advance_next(false).unwrap().uri, mk_track(1).uri);
        assert_eq!(q.advance_next(false).unwrap().uri, mk_track(4).uri);
        assert!(q.advance_next(false).is_none());
    }
}
