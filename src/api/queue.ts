/**
 * @file queue.ts
 * Typed Tauri IPC wrapper for the two-tier playback queue (`userQueue` + `contextQueue`),
 * shuffle, and repeat controls.
 *
 * Cross-layer contract:
 * - Commands invoked (12): `queue_play_context`, `queue_shuffle_all`, `queue_get_state`,
 *   `queue_add_next`, `queue_add_end`, `queue_reorder`, `queue_remove`,
 *   `queue_promote_to_user_queue`, `queue_clear_user_queue`, `queue_jump_to`,
 *   `queue_set_shuffle`, `queue_set_repeat`.
 * - Events listened (1): `marcy://queue-updated` -> `QueueSnapshot`.
 *
 * Index & unit semantics:
 * - Queue mutation indices (`fromIdx`, `toIdx`, `index`) address the flattened upcoming queue:
 *   indices `[0, userQueue.length)` refer to `userQueue` ("Up Next"), and indices
 *   `[userQueue.length, userQueue.length + contextQueue.length)` refer to `contextQueue`.
 * - Optional `startPosMs` is in milliseconds (`ms`).
 *
 * Consumers: `useMarcyStore`.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AudioTrackItem, PlaybackSnapshot, RepeatMode } from "./audio";

export interface QueueSnapshot {
  current: AudioTrackItem | null;
  /** Explicit user-queued tracks ("Up Next") played before `contextQueue`. */
  userQueue: AudioTrackItem[];
  /** Remaining tracks from the active playback context (album, playlist, folder, etc.). */
  contextQueue: AudioTrackItem[];
  historyLen: number;
  shuffleEnabled: boolean;
  repeatMode: RepeatMode;
  contextLabel: string;
}

/**
 * IPC `queue_play_context`: replaces the active context queue with `tracks`, begins playback
 * at `index`, optionally shuffles, and optionally starts at `startPosMs` (`ms`).
 */
export const queuePlayContext = (
  tracks: AudioTrackItem[],
  index: number,
  shuffle: boolean,
  contextLabel: string,
  startPosMs?: number
) =>
  invoke<PlaybackSnapshot>("queue_play_context", {
    tracks,
    index,
    shuffle,
    contextLabel,
    startPosMs: startPosMs ?? null,
  });

/** IPC `queue_shuffle_all`: starts shuffled playback across all items in `tracks`. */
export const queueShuffleAll = (
  tracks: AudioTrackItem[],
  contextLabel: string
) =>
  invoke<PlaybackSnapshot>("queue_shuffle_all", {
    tracks,
    contextLabel,
  });

/** IPC `queue_get_state`: fetches the backend's current `QueueSnapshot`. */
export const queueGetState = () => invoke<QueueSnapshot>("queue_get_state");

/** IPC `queue_add_next`: inserts `track` at the front of `userQueue`. */
export const queueAddNext = (track: AudioTrackItem) =>
  invoke<QueueSnapshot>("queue_add_next", { track });

/** IPC `queue_add_end`: appends `track` to the end of `userQueue`. */
export const queueAddEnd = (track: AudioTrackItem) =>
  invoke<QueueSnapshot>("queue_add_end", { track });

/** IPC `queue_reorder`: moves a flattened upcoming queue item from `fromIdx` to `toIdx`. */
export const queueReorder = (fromIdx: number, toIdx: number) =>
  invoke<QueueSnapshot>("queue_reorder", { fromIdx, toIdx });

/** IPC `queue_remove`: removes the item at flattened upcoming queue `index`. */
export const queueRemove = (index: number) =>
  invoke<QueueSnapshot>("queue_remove", { index });

/** IPC `queue_promote_to_user_queue`: promotes a context item at flattened `index` into `userQueue`. */
export const queuePromoteToUserQueue = (index: number) =>
  invoke<QueueSnapshot>("queue_promote_to_user_queue", { index });

/** IPC `queue_clear_user_queue`: removes all tracks from `userQueue`, leaving `contextQueue` intact. */
export const queueClearUserQueue = () =>
  invoke<QueueSnapshot>("queue_clear_user_queue");

/** IPC `queue_jump_to`: skips playback directly to flattened upcoming queue `index`. */
export const queueJumpTo = (index: number) =>
  invoke<PlaybackSnapshot>("queue_jump_to", { index });

/** IPC `queue_set_shuffle`: enables or disables queue shuffle mode. */
export const queueSetShuffle = (enabled: boolean) =>
  invoke<QueueSnapshot>("queue_set_shuffle", { enabled });

/** IPC `queue_set_repeat`: sets queue repeat mode (`"off" | "all" | "one"`). */
export const queueSetRepeat = (mode: RepeatMode) =>
  invoke<QueueSnapshot>("queue_set_repeat", { mode });

/** Subscribes to `marcy://queue-updated` snapshots emitted after backend queue mutations. */
export const onQueueUpdated = (
  handler: (queue: QueueSnapshot) => void
): Promise<UnlistenFn> =>
  listen<QueueSnapshot>("marcy://queue-updated", (e) => handler(e.payload));
