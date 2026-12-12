import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type MediaType = "music" | "audiobook";

export type PlaybackStatus = "stopped" | "buffering" | "playing" | "paused";

export interface AppInfo {
  name: string;
  version: string;
  os: string;
  arch: string;
}

export interface PersistedFolder {
  uri: string;
  name: string;
}

export interface PermissionStatus {
  audioGranted: boolean;
  notificationsGranted: boolean;
  persistedFolders: PersistedFolder[];
}

export interface AudioTrackItem {
  uri: string;
  fileName: string;
  title: string;
  artist: string;
  album: string;
  durationMs: number;
  mediaType: MediaType;
  sizeBytes: number;
}

export interface EqConfig {
  enabled: boolean;
  preampDb: number;
  bandsDb: number[];
}

export interface PlaybackSnapshot {
  status: PlaybackStatus;
  currentTrack: AudioTrackItem | null;
  currentIndex: number | null;
  queueLen: number;
  positionMs: number;
  durationMs: number;
  volume: number;
  speed: number;
  crossfadeMs: number;
  eq: EqConfig;
}

export type AudioEventPayload =
  | {
      kind: "playbackStateChanged";
      status: PlaybackStatus;
      position_ms?: number;
      positionMs?: number;
      duration_ms?: number;
      durationMs?: number;
    }
  | {
      kind: "positionTick";
      position_ms?: number;
      positionMs?: number;
      duration_ms?: number;
      durationMs?: number;
    }
  | { kind: "trackCompleted" }
  | { kind: "remoteCommand"; command: string | { seek: number } }
  | { kind: "error"; message: string };

export const getAppInfo = () => invoke<AppInfo>("get_app_info");

export const checkStoragePermissions = () =>
  invoke<PermissionStatus>("check_storage_permissions");

export const requestStoragePermissions = () =>
  invoke<PermissionStatus>("request_storage_permissions");

export const pickFolder = () => invoke<PersistedFolder | null>("pick_folder");

export const listFolderAudio = (treeUri: string) =>
  invoke<AudioTrackItem[]>("list_folder_audio", { treeUri });

export const scanMediaStoreAudio = () =>
  invoke<AudioTrackItem[]>("scan_mediastore_audio");

export const playTrackAt = (
  tracks: AudioTrackItem[],
  index: number,
  startPosMs = 0
) =>
  invoke<PlaybackSnapshot>("play_track_at", {
    tracks,
    index,
    startPosMs,
  });

export const playerPlay = () => invoke<PlaybackSnapshot>("player_play");
export const playerPause = () => invoke<PlaybackSnapshot>("player_pause");
export const playerNext = () => invoke<PlaybackSnapshot>("player_next");
export const playerPrevious = () => invoke<PlaybackSnapshot>("player_previous");

export const playerSeek = (positionMs: number) =>
  invoke<PlaybackSnapshot>("player_seek", { positionMs });

export const playerSetVolume = (volume: number) =>
  invoke<PlaybackSnapshot>("player_set_volume", { volume });

export const playerSetSpeed = (speed: number) =>
  invoke<PlaybackSnapshot>("player_set_speed", { speed });

export const getPlaybackState = () =>
  invoke<PlaybackSnapshot>("get_playback_state");

export const onPlaybackState = (
  handler: (snap: PlaybackSnapshot) => void
): Promise<UnlistenFn> =>
  listen<PlaybackSnapshot>("marcy://playback-state", (e) => handler(e.payload));

export const onAudioEvent = (
  handler: (evt: AudioEventPayload) => void
): Promise<UnlistenFn> =>
  listen<AudioEventPayload>("marcy://audio-event", (e) => handler(e.payload));
