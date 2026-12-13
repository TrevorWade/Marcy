import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type MediaType = "music" | "audiobook";

export type PlaybackStatus = "stopped" | "buffering" | "playing" | "paused";

export type RepeatMode = "off" | "all" | "one";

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

export const EQ_BAND_FREQUENCIES_HZ = [
  31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000,
] as const;

export const EQ_BAND_LABELS = [
  "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
] as const;

export interface EqPreset {
  name: string;
  preampDb: number;
  bandsDb: number[];
  isBuiltin: boolean;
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
  requestedCrossfadeMs: number;
  shuffleEnabled: boolean;
  repeatMode: RepeatMode;
  eq: EqConfig;
  activeEqPreset: string | null;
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
  | {
      kind: "trackTransitioned";
      uri: string;
      positionMs: number;
      durationMs: number;
    }
  | { kind: "remoteCommand"; command: string | { seek: number } }
  | { kind: "error"; message: string };

export const getAppInfo = () => invoke<AppInfo>("get_app_info");

export const checkStoragePermissions = () =>
  invoke<PermissionStatus>("check_storage_permissions");

export const requestStoragePermissions = () =>
  invoke<PermissionStatus>("request_storage_permissions");

export const checkBatteryOptimization = () =>
  invoke<boolean>("check_battery_optimization");

export const openBatteryOptimizationSettings = () =>
  invoke<void>("open_battery_optimization_settings");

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

export const playerSetCrossfade = (durationMs: number) =>
  invoke<PlaybackSnapshot>("player_set_crossfade", { durationMs });

export const playerSetEq = (
  config: EqConfig,
  presetName?: string | null
) =>
  invoke<PlaybackSnapshot>("player_set_eq", {
    config,
    presetName: presetName ?? null,
  });

export const listEqPresets = () => invoke<EqPreset[]>("list_eq_presets");

export const saveEqPreset = (
  name: string,
  preampDb: number,
  bandsDb: number[]
) => invoke<EqPreset[]>("save_eq_preset", { name, preampDb, bandsDb });

export const deleteEqPreset = (name: string) =>
  invoke<EqPreset[]>("delete_eq_preset", { name });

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
