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

export const checkImporterStatus = () =>
  invoke<ImporterStatus>("check_importer_status");

export const installImporterTools = () =>
  invoke<ImporterStatus>("install_importer_tools");

export const uninstallImporterTools = () =>
  invoke<UninstallImporterResult>("uninstall_importer_tools");

export const getImporterSettings = () =>
  invoke<ImporterSettings>("get_importer_settings");

export const saveImporterSettings = (settings: ImporterSettings) =>
  invoke<ImporterSettings>("save_importer_settings", { settings });

export const listSpotifyImports = () =>
  invoke<SpotifyImportRecord[]>("list_spotify_imports");

export const previewSpotifyUrl = (url: string) =>
  invoke<SpotifyUrlPreview>("preview_spotify_url", { url });

export const startSpotifyImport = (url: string) =>
  invoke<number>("start_spotify_import", { url });

export const resyncSpotifyFolder = (folderId: number) =>
  invoke<number>("resync_spotify_folder", { folderId });

export const cancelSpotifyImport = () =>
  invoke<boolean>("cancel_spotify_import");

export const readClipboardText = () =>
  invoke<string>("read_clipboard_text");

export const onSpotifySetupProgress = (
  cb: (event: SpotifySetupProgressEvent) => void
): Promise<UnlistenFn> =>
  listen<SpotifySetupProgressEvent>("marcy://spotify-setup-progress", (e) =>
    cb(e.payload)
  );

export const onSpotifyImportProgress = (
  cb: (event: SpotifyImportProgressEvent) => void
): Promise<UnlistenFn> =>
  listen<SpotifyImportProgressEvent>("marcy://spotify-import-progress", (e) =>
    cb(e.payload)
  );
