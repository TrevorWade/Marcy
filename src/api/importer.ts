/**
 * @file importer.ts
 * Typed Tauri IPC wrapper for the desktop Spotify/spotDL importer toolchain, settings,
 * URL preview, import/resync jobs, and clipboard helper.
 *
 * Cross-layer contract:
 * - Commands invoked (11): `check_importer_status`, `install_importer_tools`,
 *   `uninstall_importer_tools`, `get_importer_settings`, `save_importer_settings`,
 *   `list_spotify_imports`, `preview_spotify_url`, `start_spotify_import`,
 *   `resync_spotify_folder`, `cancel_spotify_import`, `read_clipboard_text`.
 * - Events listened (2):
 *   - `marcy://spotify-setup-progress` -> `SpotifySetupProgressEvent`
 *   - `marcy://spotify-import-progress` -> `SpotifyImportProgressEvent`
 *
 * Platform note: `ImporterStatus.supported` indicates whether the importer toolchain is
 * supported on the current OS (desktop-only in `useMarcyStore`).
 *
 * Consumers: `useMarcyStore` and `SpotifyImportModal`.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type ImporterAudioFormat = "mp3" | "m4a" | "flac" | "ogg";

export interface ImporterStatus {
  supported: boolean;
  ready: boolean;
  spotdlFound: boolean;
  spotdlSource: string | null;
  spotdlVersion: string | null;
  ffmpegFound: boolean;
  ffmpegSource: string | null;
  defaultDownloadRoot: string;
}

export interface UninstallImporterResult {
  removedToolsDir: boolean;
  removedSpotdlHome: boolean;
  removedArchives: number;
  bytesFreed: number;
  status: ImporterStatus;
}

export interface ImporterSettings {
  downloadRoot: string;
  audioFormat: ImporterAudioFormat | string;
  spotifyClientId: string;
  spotifyClientSecret: string;
}

export interface SpotifyImportRecord {
  id: number;
  folderId: number;
  canonicalKey: string;
  spotifyUrl: string;
  kind: string;
  title: string;
  thumbnailUrl: string | null;
  lastSyncedAt: number | null;
  lastAddedCount: number;
  lastSkippedCount: number;
  createdAt: number;
}

export interface SpotifyUrlPreview {
  canonicalKey: string;
  canonicalUrl: string;
  kind: string;
  spotifyId: string;
  title: string;
  thumbnailUrl: string | null;
  existingFolderId: number | null;
  existingFolderName: string | null;
  lastSyncedAt: number | null;
}

export interface SpotifySetupProgressEvent {
  phase: "checking" | "downloading-spotdl" | "installing-ffmpeg" | "done" | "error" | string;
  message: string;
  /** Completion percentage `[0, 100]`, or `null` when indeterminate. */
  progressPct: number | null;
}

export interface SpotifyTrackEvent {
  status: "downloaded" | "skipped" | "failed" | "info" | string;
  label: string;
}

export interface SpotifyImportProgressEvent {
  jobId: number;
  phase: "resolving" | "downloading" | "scanning" | "done" | "cancelled" | "error" | string;
  message: string;
  playlistTitle: string;
  spotifyUrl: string;
  folderId: number | null;
  folderPath: string | null;
  totalTracks: number | null;
  downloadedCount: number;
  skippedCount: number;
  failedCount: number;
  currentTrack: string | null;
  recentEvent: SpotifyTrackEvent | null;
  logLine: string | null;
  isResync: boolean;
  error: string | null;
}

/** IPC `check_importer_status`: probes spotDL and FFmpeg availability and platform support. */
export const checkImporterStatus = () =>
  invoke<ImporterStatus>("check_importer_status");

/** IPC `install_importer_tools`: downloads/installs managed spotDL and FFmpeg binaries. */
export const installImporterTools = () =>
  invoke<ImporterStatus>("install_importer_tools");

/** IPC `uninstall_importer_tools`: removes managed importer tool directories and reports bytes freed. */
export const uninstallImporterTools = () =>
  invoke<UninstallImporterResult>("uninstall_importer_tools");

/** IPC `get_importer_settings`: reads persisted download root, format, and Spotify API credentials. */
export const getImporterSettings = () =>
  invoke<ImporterSettings>("get_importer_settings");

/** IPC `save_importer_settings`: persists importer configuration and returns the normalized record. */
export const saveImporterSettings = (settings: ImporterSettings) =>
  invoke<ImporterSettings>("save_importer_settings", { settings });

/** IPC `list_spotify_imports`: lists previously imported Spotify playlist/album sync records. */
export const listSpotifyImports = () =>
  invoke<SpotifyImportRecord[]>("list_spotify_imports");

/** IPC `preview_spotify_url`: resolves metadata and checks whether the URL maps to an existing folder. */
export const previewSpotifyUrl = (url: string) =>
  invoke<SpotifyUrlPreview>("preview_spotify_url", { url });

/** IPC `start_spotify_import`: starts an async import job for `url` and returns its numeric `jobId`. */
export const startSpotifyImport = (url: string) =>
  invoke<number>("start_spotify_import", { url });

/** IPC `resync_spotify_folder`: starts an async resync job for `folderId` and returns its numeric `jobId`. */
export const resyncSpotifyFolder = (folderId: number) =>
  invoke<number>("resync_spotify_folder", { folderId });

/** IPC `cancel_spotify_import`: requests cancellation of the active import job; returns whether one was active. */
export const cancelSpotifyImport = () =>
  invoke<boolean>("cancel_spotify_import");

/** IPC `read_clipboard_text`: reads plain text from the OS clipboard for one-click URL paste. */
export const readClipboardText = () =>
  invoke<string>("read_clipboard_text");

/** Subscribes to `marcy://spotify-setup-progress` tool installation progress events. */
export const onSpotifySetupProgress = (
  cb: (event: SpotifySetupProgressEvent) => void
): Promise<UnlistenFn> =>
  listen<SpotifySetupProgressEvent>("marcy://spotify-setup-progress", (e) =>
    cb(e.payload)
  );

/** Subscribes to `marcy://spotify-import-progress` download, scan, and log streaming events. */
export const onSpotifyImportProgress = (
  cb: (event: SpotifyImportProgressEvent) => void
): Promise<UnlistenFn> =>
  listen<SpotifyImportProgressEvent>("marcy://spotify-import-progress", (e) =>
    cb(e.payload)
  );
