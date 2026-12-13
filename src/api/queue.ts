import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AudioTrackItem, PlaybackSnapshot, RepeatMode } from "./audio";

export interface QueueSnapshot {
  current: AudioTrackItem | null;
  userQueue: AudioTrackItem[];
  contextQueue: AudioTrackItem[];
  historyLen: number;
  shuffleEnabled: boolean;
  repeatMode: RepeatMode;
  contextLabel: string;
}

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

export const queueShuffleAll = (
  tracks: AudioTrackItem[],
  contextLabel: string
) =>
  invoke<PlaybackSnapshot>("queue_shuffle_all", {
    tracks,
    contextLabel,
  });

export const queueGetState = () => invoke<QueueSnapshot>("queue_get_state");

export const queueAddNext = (track: AudioTrackItem) =>
  invoke<QueueSnapshot>("queue_add_next", { track });

export const queueAddEnd = (track: AudioTrackItem) =>
  invoke<QueueSnapshot>("queue_add_end", { track });

export const queueReorder = (fromIdx: number, toIdx: number) =>
  invoke<QueueSnapshot>("queue_reorder", { fromIdx, toIdx });

export const queueRemove = (index: number) =>
  invoke<QueueSnapshot>("queue_remove", { index });

export const queuePromoteToUserQueue = (index: number) =>
  invoke<QueueSnapshot>("queue_promote_to_user_queue", { index });

export const queueClearUserQueue = () =>
  invoke<QueueSnapshot>("queue_clear_user_queue");

export const queueJumpTo = (index: number) =>
  invoke<PlaybackSnapshot>("queue_jump_to", { index });

export const queueSetShuffle = (enabled: boolean) =>
  invoke<QueueSnapshot>("queue_set_shuffle", { enabled });

export const queueSetRepeat = (mode: RepeatMode) =>
  invoke<QueueSnapshot>("queue_set_repeat", { mode });

export const onQueueUpdated = (
  handler: (queue: QueueSnapshot) => void
): Promise<UnlistenFn> =>
  listen<QueueSnapshot>("marcy://queue-updated", (e) => handler(e.payload));
