/**
 * @file audio.ts
 * Typed Tauri IPC wrapper for playback control, permissions, battery optimization, folder picking,
 * and 10-band equalizer commands and events.
 *
 * Cross-layer contract:
 * - Commands invoked (22): `get_app_info`, `check_storage_permissions`,
 *   `request_storage_permissions`, `check_battery_optimization`,
 *   `open_battery_optimization_settings`, `pick_folder`, `list_folder_audio`,
 *   `scan_mediastore_audio`, `play_track_at`, `player_play`, `player_pause`, `player_next`,
 *   `player_previous`, `player_seek`, `player_set_volume`, `player_set_speed`,
 *   `player_set_crossfade`, `player_set_eq`, `list_eq_presets`, `save_eq_preset`,
 *   `delete_eq_preset`, `get_playback_state`.
 * - Events listened (2):
 *   - `marcy://playback-state` -> `PlaybackSnapshot`
 *   - `marcy://audio-event` -> `AudioEventPayload`
 *
 * Units contract:
 * - All durations, positions, seeks, and crossfades are in milliseconds (`ms`).
 * - EQ frequencies are in Hertz (`Hz`); `preampDb` and `bandsDb` are in decibels (`dB`).
 * - `volume` is a linear gain scalar (UI/stores operate in `[0, 1]`).
 * - `speed` is a playback rate multiplier (e.g., `1.0`).
 *
 * Consumers: `useMarcyStore`, `useSleepTimerStore`, and player/settings UI components.
 */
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
  /** Track duration in milliseconds (`ms`). */
  durationMs: number;
  mediaType: MediaType;
  sizeBytes: number;
}

/** Center frequencies in Hertz (`Hz`) for the 10-band graphic equalizer. */
export const EQ_BAND_FREQUENCIES_HZ = [
  31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000,
] as const;

export const EQ_BAND_LABELS = [
  "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
] as const;

export interface EqPreset {
  name: string;
  /** Preamp gain in decibels (`dB`). */
  preampDb: number;
  /** Per-band gain values in decibels (`dB`), ordered to match `EQ_BAND_FREQUENCIES_HZ`. */
  bandsDb: number[];
  isBuiltin: boolean;
}

export interface EqConfig {
  enabled: boolean;
  /** Preamp gain in decibels (`dB`). */
  preampDb: number;
  /** Per-band gain values in decibels (`dB`), ordered to match `EQ_BAND_FREQUENCIES_HZ`. */
  bandsDb: number[];
}

export interface PlaybackSnapshot {
  status: PlaybackStatus;
  currentTrack: AudioTrackItem | null;
  currentIndex: number | null;
  queueLen: number;
  /** Current position in milliseconds (`ms`). */
  positionMs: number;
  /** Total track duration in milliseconds (`ms`). */
  durationMs: number;
  /** Linear output volume scalar. */
  volume: number;
  /** Playback rate multiplier. */
  speed: number;
  /** Effective crossfade duration in milliseconds (`ms`). */
  crossfadeMs: number;
  /** User-requested crossfade duration in milliseconds (`ms`) before backend clamping/constraints. */
  requestedCrossfadeMs: number;
  shuffleEnabled: boolean;
  repeatMode: RepeatMode;
  eq: EqConfig;
  activeEqPreset: string | null;
}

/**
 * Union payload emitted on `marcy://audio-event`.
 * Both `snake_case` (`position_ms`/`duration_ms`) and `camelCase` (`positionMs`/`durationMs`)
 * fields are typed on `playbackStateChanged` and `positionTick` because Rust's
 * `#[serde(tag = "kind", rename_all = "camelCase")]` on `AudioEvent` renames variant names
 * while leaving struct-variant fields in `snake_case`; consumers prefer camelCase with snake_case fallback.
 */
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

/** IPC `get_app_info`: returns app name, version, OS identifier (e.g. `"android"`), and arch. */
export const getAppInfo = () => invoke<AppInfo>("get_app_info");

/** IPC `check_storage_permissions`: inspects audio/notification grants and persisted folder URIs. */
export const checkStoragePermissions = () =>
  invoke<PermissionStatus>("check_storage_permissions");

/** IPC `request_storage_permissions`: prompts OS runtime storage & notification permissions. */
export const requestStoragePermissions = () =>
  invoke<PermissionStatus>("request_storage_permissions");

/** IPC `check_battery_optimization`: returns `true` if battery optimization is ignored (Android). */
export const checkBatteryOptimization = () =>
  invoke<boolean>("check_battery_optimization");

/** IPC `open_battery_optimization_settings`: opens OS battery exemption settings screen (Android). */
export const openBatteryOptimizationSettings = () =>
  invoke<void>("open_battery_optimization_settings");

/** IPC `pick_folder`: opens native folder/SAF picker; resolves to `null` if cancelled. */
export const pickFolder = () => invoke<PersistedFolder | null>("pick_folder");

/** IPC `list_folder_audio`: enumerates audio items inside a folder path or Android SAF `treeUri`. */
export const listFolderAudio = (treeUri: string) =>
  invoke<AudioTrackItem[]>("list_folder_audio", { treeUri });

/** IPC `scan_mediastore_audio`: scans audio entries from Android MediaStore. */
export const scanMediaStoreAudio = () =>
  invoke<AudioTrackItem[]>("scan_mediastore_audio");

/**
 * IPC `play_track_at`: replaces playback list with `tracks`, starts at `index`, and optionally
 * seeks to `startPosMs` (in milliseconds, defaults to `0`).
 */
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

/** IPC `player_play`: resumes or starts playback. */
export const playerPlay = () => invoke<PlaybackSnapshot>("player_play");
/** IPC `player_pause`: pauses active playback. */
export const playerPause = () => invoke<PlaybackSnapshot>("player_pause");
/** IPC `player_next`: advances to the next track. */
export const playerNext = () => invoke<PlaybackSnapshot>("player_next");
/** IPC `player_previous`: jumps to the previous track (or track start per backend rules). */
export const playerPrevious = () => invoke<PlaybackSnapshot>("player_previous");

/** IPC `player_seek`: seeks active playback to `positionMs` (`ms`). */
export const playerSeek = (positionMs: number) =>
  invoke<PlaybackSnapshot>("player_seek", { positionMs });

/** IPC `player_set_volume`: sets linear output volume scalar. */
export const playerSetVolume = (volume: number) =>
  invoke<PlaybackSnapshot>("player_set_volume", { volume });

/** IPC `player_set_speed`: sets playback speed multiplier. */
export const playerSetSpeed = (speed: number) =>
  invoke<PlaybackSnapshot>("player_set_speed", { speed });

/** IPC `player_set_crossfade`: requests crossfade duration in milliseconds (`ms`). */
export const playerSetCrossfade = (durationMs: number) =>
  invoke<PlaybackSnapshot>("player_set_crossfade", { durationMs });

/** IPC `player_set_eq`: applies EQ config (`preampDb`/`bandsDb` in `dB`) and optional preset label. */
export const playerSetEq = (
  config: EqConfig,
  presetName?: string | null
) =>
  invoke<PlaybackSnapshot>("player_set_eq", {
    config,
    presetName: presetName ?? null,
  });

/** IPC `list_eq_presets`: lists built-in and user-saved EQ presets. */
export const listEqPresets = () => invoke<EqPreset[]>("list_eq_presets");

/** IPC `save_eq_preset`: saves/overwrites a custom EQ preset (`preampDb`/`bandsDb` in `dB`). */
export const saveEqPreset = (
  name: string,
  preampDb: number,
  bandsDb: number[]
) => invoke<EqPreset[]>("save_eq_preset", { name, preampDb, bandsDb });

/** IPC `delete_eq_preset`: deletes a custom EQ preset by name and returns remaining presets. */
export const deleteEqPreset = (name: string) =>
  invoke<EqPreset[]>("delete_eq_preset", { name });

/** IPC `get_playback_state`: fetches the backend's current `PlaybackSnapshot`. */
export const getPlaybackState = () =>
  invoke<PlaybackSnapshot>("get_playback_state");

/** Subscribes to `marcy://playback-state` snapshot broadcasts. */
export const onPlaybackState = (
  handler: (snap: PlaybackSnapshot) => void
): Promise<UnlistenFn> =>
  listen<PlaybackSnapshot>("marcy://playback-state", (e) => handler(e.payload));

/** Subscribes to `marcy://audio-event` granular playback/error/remote-command events. */
export const onAudioEvent = (
  handler: (evt: AudioEventPayload) => void
): Promise<UnlistenFn> =>
  listen<AudioEventPayload>("marcy://audio-event", (e) => handler(e.payload));
