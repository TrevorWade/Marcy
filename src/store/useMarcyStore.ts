/**
 * @file useMarcyStore.ts
 * Central Zustand application store coordinating navigation history, overlays/drawers,
 * Tauri IPC playback/queue/library/importer state, permissions, and notifications.
 *
 * Cross-layer callers/consumers:
 * - Initialized once by `App.tsx` (`init()`), which returns a StrictMode-safe teardown callback.
 * - Subscribes to Tauri events from `src/api/audio.ts`, `src/api/queue.ts`,
 *   `src/api/library.ts`, and `src/api/importer.ts`:
 *   - `marcy://playback-state`, `marcy://audio-event`
 *   - `marcy://queue-updated`
 *   - `marcy://scan-progress`, `marcy://library-updated`
 *   - `marcy://spotify-setup-progress`, `marcy://spotify-import-progress`
 * - Delegates high-frequency 100 ms playhead interpolation to `usePlaybackClockStore` so this
 *   store does not re-render unrelated views ten times per second.
 * - Coordinates with `useSleepTimerStore` in `handleBack()` and `closeAllDrawers()`.
 *
 * Critical concurrency & rollback invariants:
 * - `refreshLibrarySeq`: discards out-of-order `refreshLibrary()` responses.
 * - `seekSeq`: prevents stale `player_seek` completions (or track-change races) from overwriting
 *   newer seeks or error rollbacks (`setAnchor(fallbackPos, ..., true)`).
 * - `playlistMutationSeq`: monotonic counter bumped when tracks are added/removed in a user
 *   playlist so open playlist views know to refetch their track list.
 * - `searchFocusSeq`: monotonic counter bumped by `focusSearch()` so `SearchPage` focuses input.
 * - `loadedChaptersUri`: avoids refetching chapters on repeated snapshots for the same track.
 * - `cancelled` flag in `init()`: detaches listeners resolved after unmount (React StrictMode).
 *
 * Units contract:
 * - All positions, durations, seeks, skips, and crossfades are in milliseconds (`ms`).
 * - `volume` / `lastNonZeroVolume` are linear scalars in `[0, 1]`; EQ gains are in `dB`.
 */
import { create } from "zustand";
import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  type AppInfo,
  type AudioEventPayload,
  type AudioTrackItem,
  type EqConfig,
  type EqPreset,
  type MediaType,
  type PermissionStatus,
  type PlaybackSnapshot,
  type RepeatMode,
  checkBatteryOptimization,
  checkStoragePermissions,
  deleteEqPreset,
  getAppInfo,
  getPlaybackState,
  listEqPresets,
  onAudioEvent,
  onPlaybackState,
  openBatteryOptimizationSettings,
  pickFolder,
  playerNext,
  playerPause,
  playerPlay,
  playerPrevious,
  playerSeek,
  playerSetCrossfade,
  playerSetEq,
  playerSetSpeed,
  playerSetVolume,
  requestStoragePermissions,
  saveEqPreset,
} from "../api/audio";
import {
  type AlbumSummary,
  type ArtistSummary,
  type ChapterRecord,
  type FolderKind,
  type FolderRecord,
  type RecentAudiobook,
  type ScanProgressEvent,
  type TrackRecord,
  type UserPlaylistSummary,
  addAndScanFolder,
  addTrackToPlaylist,
  createUserPlaylist as apiCreateUserPlaylist,
  deleteUserPlaylist as apiDeleteUserPlaylist,
  getLibraryAlbums,
  getLibraryArtists,
  getLibraryTracks,
  getTrackChapters,
  importMediaStoreToLibrary,
  listFavoriteTrackIds,
  listFolders,
  listRecentAudiobooks,
  listRecentlyPlayed,
  listUserPlaylists,
  onLibraryUpdated,
  onScanProgress,
  removeFolder,
  removeTrackFromPlaylist,
  renameUserPlaylist as apiRenameUserPlaylist,
  reorderPlaylistTrack,
  scanAllFolders,
  scanFolderById,
  setFolderCustomArt,
  setFolderKind,
  setTrackMediaType as apiSetTrackMediaType,
  setUserPlaylistCustomArt,
  toAudioTrackItem,
  toggleFavorite as apiToggleFavorite,
} from "../api/library";
import {
  type ImporterSettings,
  type ImporterStatus,
  type SpotifyImportProgressEvent,
  type SpotifyImportRecord,
  type SpotifySetupProgressEvent,
  type SpotifyTrackEvent,
  checkImporterStatus,
  getImporterSettings,
  listSpotifyImports,
  onSpotifyImportProgress,
  onSpotifySetupProgress,
  resyncSpotifyFolder,
} from "../api/importer";
import { findActiveChapter } from "../utils/chapters";
import type { AudiobookSubTab, LibraryModePref } from "../utils/audiobooks";
import { usePlaybackClockStore } from "./usePlaybackClockStore";
import { useSleepTimerStore } from "./useSleepTimerStore";
import {
  type QueueSnapshot,
  onQueueUpdated,
  queueAddEnd,
  queueAddNext,
  queueClearUserQueue,
  queueGetState,
  queueJumpTo,
  queuePlayContext,
  queuePromoteToUserQueue,
  queueRemove,
  queueReorder,
  queueSetRepeat,
  queueSetShuffle,
  queueShuffleAll,
} from "../api/queue";

/** Top-level navigation route rendered in `<main>`. */
export type AppRoute = "home" | "search" | "library";
/** Active sub-tab within `LibraryPage`. */
export type LibraryTab =
  | "playlists"
  | "songs"
  | "albums"
  | "artists"
  | "audiobooks"
  | "folders";

/** Serializable navigation frame stored in `navHistory` (capped at 30 entries) for back traversal. */
export interface NavSnapshot {
  activeRoute: AppRoute;
  libraryTab: LibraryTab;
  audiobookSubTab: AudiobookSubTab;
  selectedAlbum: AlbumSummary | null;
  selectedArtist: string | null;
  selectedPlaylistFolderId: number | null;
  selectedUserPlaylistId: number | null;
  selectedLikedSongs: boolean;
  selectedSeries: string | null;
  selectedAudiobookAuthor: string | null;
}

interface MarcyState {
  // Navigation & overlays
  activeRoute: AppRoute;
  libraryTab: LibraryTab;
  audiobookSubTab: AudiobookSubTab;
  selectedAlbum: AlbumSummary | null;
  selectedArtist: string | null;
  selectedPlaylistFolderId: number | null;
  selectedUserPlaylistId: number | null;
  selectedLikedSongs: boolean;
  selectedSeries: string | null;
  selectedAudiobookAuthor: string | null;
  navHistory: NavSnapshot[];
  /** Monotonic counter bumped on `focusSearch()` so `SearchPage` focuses its input element. */
  searchFocusSeq: number;

  nowPlayingOpen: boolean;
  queueOpen: boolean;
  audioSettingsOpen: boolean;
  lyricsOpen: boolean;
  chaptersTrack: TrackRecord | null;
  diagnosticsOpen: boolean;
  spotifyImportOpen: boolean;
  carModeOpen: boolean;
  actionMenuContext: { track: TrackRecord; userPlaylistId?: number } | null;

  // App & Permissions

  // App & Permissions
  appInfo: AppInfo | null;
  permissions: PermissionStatus | null;
  batteryOptimizationIgnored: boolean | null;
  isAndroid: boolean;
  initialized: boolean;

  // Library
  folders: FolderRecord[];
  tracks: TrackRecord[];
  /** URI-indexed lookup cache rebuilt on every `refreshLibrary()` for O(1) track resolution. */
  tracksByUri: Record<string, TrackRecord>;
  artists: ArtistSummary[];
  albums: AlbumSummary[];
  recentBooks: RecentAudiobook[];
  recentlyPlayed: TrackRecord[];
  favoriteTrackIds: Record<number, true>;
  userPlaylists: UserPlaylistSummary[];
  /**
   * Monotonic counter incremented when a track is successfully added to or removed from a user
   * playlist; playlist detail views observe this counter to trigger track-list refetches.
   */
  playlistMutationSeq: number;
  spotifyImports: SpotifyImportRecord[];
  importerStatus: ImporterStatus | null;
  importerSettings: ImporterSettings | null;
  spotifyImportProgress: SpotifyImportProgressEvent | null;
  spotifyImportEvents: SpotifyTrackEvent[];
  spotifyImportLogs: string[];
  spotifySetupProgress: SpotifySetupProgressEvent | null;
  scanProgress: ScanProgressEvent | null;
  scanning: boolean;
  notice: string | null;
  noticeAction: { label: string; onAction: () => void } | null;
  error: string | null;

  // Playback & Queue
  playback: PlaybackSnapshot | null;
  currentChapters: ChapterRecord[];
  musicCount: number;
  audiobookCount: number;
  libraryModePref: LibraryModePref;
  lastNonZeroVolume: number;
  queue: QueueSnapshot | null;
  eqPresets: EqPreset[];
  eventLogs: string[];
  queueSwipeRightEnabled: boolean;
  queueSwipeLeftEnabled: boolean;

  // Lifecycle & Library actions
  /**
   * Initializes Tauri event subscriptions, hydrates backend state, registers Android focus
   * battery-exemption checks, and starts the 100 ms `usePlaybackClockStore` ticker.
   * Returns a teardown function safe for React StrictMode double-mount cleanup.
   */
  init: () => () => void;
  /** Reloads all library aggregates from SQLite with `refreshLibrarySeq` stale-response protection. */
  refreshLibrary: () => Promise<void>;
  /** Best-effort background refresh for Home recent audiobooks and recently played tracks. */
  refreshHomeRecents: () => Promise<void>;
  refreshPermissions: () => Promise<void>;
  requestPermissions: () => Promise<void>;
  refreshBatteryOptimization: () => Promise<void>;
  openBatterySettings: () => Promise<void>;
  addFolder: (kind: FolderKind) => Promise<void>;
  toggleFolderKind: (folder: FolderRecord) => Promise<void>;
  setTrackMediaType: (trackId: number, mediaType: MediaType) => Promise<void>;
  setPlaylistCustomCover: (
    folderId: number,
    imageBytes: number[] | null
  ) => Promise<void>;
  toggleFavorite: (trackId: number) => Promise<void>;
  createUserPlaylist: (
    name: string,
    description?: string
  ) => Promise<UserPlaylistSummary | null>;
  renameUserPlaylist: (playlistId: number, name: string) => Promise<boolean>;
  deleteUserPlaylist: (playlistId: number) => Promise<void>;
  setUserPlaylistCover: (
    playlistId: number,
    imageBytes: number[] | null
  ) => Promise<void>;
  addTrackToUserPlaylist: (
    playlistId: number,
    trackId: number,
    playlistName?: string
  ) => Promise<boolean>;
  removeTrackFromUserPlaylist: (
    playlistId: number,
    trackId: number
  ) => Promise<boolean>;
  reorderUserPlaylistTrack: (
    playlistId: number,
    fromIdx: number,
    toIdx: number
  ) => Promise<boolean>;
  openLikedSongs: () => void;
  openUserPlaylist: (playlistId: number) => void;
  rescanAll: () => Promise<void>;
  importMediaStore: () => Promise<void>;
  removeFolderById: (folderId: number) => Promise<void>;

  // Playback & Queue actions
  playContext: (
    tracks: TrackRecord[] | AudioTrackItem[],
    index: number,
    shuffle: boolean,
    contextLabel: string,
    startPosMs?: number
  ) => Promise<void>;
  shuffleAllMusic: () => Promise<void>;
  shuffleContext: (
    tracks: TrackRecord[] | AudioTrackItem[],
    contextLabel: string
  ) => Promise<void>;
  playAudiobook: (track: TrackRecord, startPosMs?: number) => Promise<void>;
  togglePlayPause: () => Promise<void>;
  next: () => Promise<void>;
  previous: () => Promise<void>;
  nextChapter: () => Promise<void>;
  previousChapter: () => Promise<void>;
  /**
   * Seeks to `positionMs` (`ms`) with a 450 ms optimistic clock update and `seekSeq` race guard.
   * Rolls the clock back to the last authoritative `playback.positionMs` if the IPC fails.
   */
  seek: (positionMs: number) => Promise<void>;
  /** Relative seek by `deltaMs` (`ms`), clamped to `[0, durationMs]` when duration is known. */
  skipBy: (deltaMs: number) => Promise<void>;
  setVolume: (volume: number) => Promise<void>;
  toggleMute: () => Promise<void>;
  setSpeed: (speed: number) => Promise<void>;
  setCrossfade: (durationMs: number) => Promise<void>;
  applyEq: (config: EqConfig, presetName?: string | null) => Promise<void>;
  savePreset: (
    name: string,
    preampDb: number,
    bandsDb: number[]
  ) => Promise<boolean>;
  deletePreset: (name: string) => Promise<void>;

  enqueueNext: (track: TrackRecord | AudioTrackItem) => Promise<void>;
  enqueueEnd: (track: TrackRecord | AudioTrackItem) => Promise<void>;
  reorderQueue: (fromIdx: number, toIdx: number) => Promise<void>;
  removeQueueItem: (index: number) => Promise<void>;
  promoteQueueItem: (index: number, title?: string) => Promise<void>;
  clearUserQueue: () => Promise<void>;
  jumpToQueueItem: (index: number) => Promise<void>;
  toggleShuffle: () => Promise<void>;
  cycleRepeat: () => Promise<void>;

  // Navigation & Drawer actions
  setRoute: (route: AppRoute) => void;
  focusSearch: () => void;
  setLibraryTab: (tab: LibraryTab) => void;
  setLibraryModePref: (pref: LibraryModePref) => void;
  setAudiobookSubTab: (tab: AudiobookSubTab) => void;
  openAlbum: (album: AlbumSummary) => void;
  openArtist: (artistName: string) => void;
  openPlaylist: (folderId: number) => void;
  openSeries: (seriesName: string) => void;
  openAudiobookAuthor: (authorName: string) => void;
  openBooksHome: () => void;
  clearDrilldown: () => void;
  /**
   * Handles Android back-button presses (`window.__marcyHandleBack`) in strict overlay priority:
   * modals/menus -> full-screen/drawers -> drilldown/history -> Home.
   * Returns `true` if navigation was consumed, or `false` at root Home to allow OS exit.
   */
  handleBack: () => boolean;
  setNowPlayingOpen: (open: boolean) => void;
  setQueueOpen: (open: boolean) => void;
  setAudioSettingsOpen: (open: boolean) => void;
  setLyricsOpen: (open: boolean) => void;
  openChaptersForTrack: (track: TrackRecord | null) => void;
  openChaptersForCurrent: () => void;
  setDiagnosticsOpen: (open: boolean) => void;
  setSpotifyImportOpen: (open: boolean) => void;
  setCarModeOpen: (open: boolean) => void;
  openTrackActionMenu: (track: TrackRecord, userPlaylistId?: number) => void;
  closeTrackActionMenu: () => void;
  refreshImporterState: () => Promise<void>;
  setImporterSettingsState: (settings: ImporterSettings) => void;
  setImporterStatusState: (status: ImporterStatus) => void;
  syncSpotifyPlaylist: (folderId: number) => Promise<void>;
  clearSpotifyImportProgress: () => void;
  setQueueSwipeRightEnabled: (enabled: boolean) => void;
  setQueueSwipeLeftEnabled: (enabled: boolean) => void;
  /** Closes the sleep timer modal and every slide-up sheet, drawer, and overlay simultaneously. */
  closeAllDrawers: () => void;
  setNotice: (
    msg: string | null,
    action?: { label: string; onAction: () => void } | null
  ) => void;
  setError: (msg: string | null) => void;
  clearBanner: () => void;
  appendLog: (line: string) => void;
}

/** Normalizes either a DB `TrackRecord` or an `AudioTrackItem` to the lighter IPC item shape. */
function asAudioItem(t: TrackRecord | AudioTrackItem): AudioTrackItem {
  return "fileName" in t && "folderId" in t ? toAudioTrackItem(t) : t;
}

/** Extracts a displayable error message from unknown thrown values (Error, string, or fallback). */
function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  return String(err);
}

/** localStorage keys persisting queue row swipe-gesture toggles and library mode across sessions. */
const PREF_SWIPE_RIGHT = "marcy:pref:queueSwipeRight";
const PREF_SWIPE_LEFT = "marcy:pref:queueSwipeLeft";
const PREF_LIBRARY_MODE = "marcy:pref:libraryMode";

/** Reads the adaptive library mode preference from `localStorage`, defaulting to `"auto"`. */
function readLibraryModePref(): LibraryModePref {
  try {
    const raw = window.localStorage.getItem(PREF_LIBRARY_MODE);
    if (raw === "auto" || raw === "hybrid" || raw === "audiobooks-only") {
      return raw;
    }
    return "auto";
  } catch {
    return "auto";
  }
}

/** Persists the adaptive library mode preference to `localStorage`; ignores storage errors. */
function writeLibraryModePref(pref: LibraryModePref) {
  try {
    window.localStorage.setItem(PREF_LIBRARY_MODE, pref);
  } catch {
    // ignore storage errors
  }
}

/** Captures a serializable navigation frame for `navHistory`. */
function captureNavSnapshot(s: MarcyState): NavSnapshot {
  return {
    activeRoute: s.activeRoute,
    libraryTab: s.libraryTab,
    audiobookSubTab: s.audiobookSubTab,
    selectedAlbum: s.selectedAlbum,
    selectedArtist: s.selectedArtist,
    selectedPlaylistFolderId: s.selectedPlaylistFolderId,
    selectedUserPlaylistId: s.selectedUserPlaylistId,
    selectedLikedSongs: s.selectedLikedSongs,
    selectedSeries: s.selectedSeries,
    selectedAudiobookAuthor: s.selectedAudiobookAuthor,
  };
}

/** Reads a boolean preference from `localStorage`, returning `fallback` when unset or inaccessible. */
function readBoolPref(key: string, fallback: boolean): boolean {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw === null) return fallback;
    return raw === "true";
  } catch {
    return fallback;
  }
}

/** Persists a boolean preference to `localStorage`; ignores storage quota/privacy errors. */
function writeBoolPref(key: string, value: boolean) {
  try {
    window.localStorage.setItem(key, value ? "true" : "false");
  } catch {
    // ignore storage errors
  }
}

export const useMarcyStore = create<MarcyState>((set, get) => {
  /** Prepends a local-time-stamped diagnostic line, keeping only the 50 most recent entries. */
  const pushLog = (line: string) => {
    const stamp = new Date().toLocaleTimeString();
    set((s) => ({
      eventLogs: [`[${stamp}] ${line}`, ...s.eventLogs.slice(0, 49)],
    }));
  };

  /** Tracks which audiobook URI already had chapters fetched to avoid redundant IPC calls. */
  let loadedChaptersUri: string | null = null;
  /** Async sequence guard discarding out-of-order `refreshLibrary()` responses. */
  let refreshLibrarySeq = 0;
  /** Async sequence guard discarding stale `playerSeek()` responses and track-switch races. */
  let seekSeq = 0;
  /** Session guard ensuring stale-metadata auto-rescan fires at most once per app session. */
  let autoRescanAttempted = false;

  /** Shared rescan implementation supporting a custom initial notice string. */
  const runRescanAll = async (
    initialNotice = "Rescanning folders...",
  ): Promise<boolean> => {
    set({
      error: null,
      scanning: true,
      notice: initialNotice,
      noticeAction: null,
    });
    try {
      const summaries = await scanAllFolders();
      await get().refreshLibrary();
      const updated = summaries.reduce((acc, s) => acc + s.scannedFiles, 0);
      set({
        scanning: false,
        scanProgress: null,
        notice: `Rescan complete across ${summaries.length} folder(s) (${updated} updated).`,
        noticeAction: null,
      });
      return true;
    } catch (err) {
      set({ scanning: false, scanProgress: null, error: errorMessage(err) });
      return false;
    }
  };

  /**
   * Synchronizes `currentChapters` for `uri` when the active track is an audiobook.
   * Re-checks `playback.currentTrack.uri` after awaiting so stale chapter loads are dropped.
   */
  const syncChaptersForUri = async (uri: string | null) => {
    if (!uri) {
      loadedChaptersUri = null;
      if (get().currentChapters.length > 0) {
        set({ currentChapters: [] });
      }
      return;
    }
    const rec = get().tracksByUri[uri];
    if (!rec || rec.mediaType !== "audiobook") {
      if (rec) {
        loadedChaptersUri = uri;
        if (get().currentChapters.length > 0) {
          set({ currentChapters: [] });
        }
      }
      return;
    }
    if (loadedChaptersUri === uri) return;
    loadedChaptersUri = uri;
    try {
      const chapters = await getTrackChapters(rec.id);
      if (get().playback?.currentTrack?.uri === uri) {
        set({ currentChapters: chapters });
      }
    } catch {
      if (get().playback?.currentTrack?.uri === uri) {
        set({ currentChapters: [] });
      }
    }
  };

  /**
   * Applies an authoritative `PlaybackSnapshot` from IPC or `marcy://playback-state`.
   * Force-anchors `usePlaybackClockStore` (clearing any optimistic seek guard), invalidates
   * in-flight seeks when the track URI changes, and triggers chapter/recents refreshes.
   */
  const applyPlaybackSnapshot = (snap: PlaybackSnapshot) => {
    const prevUri = get().playback?.currentTrack?.uri ?? null;
    const nextUri = snap.currentTrack?.uri ?? null;
    if (nextUri !== prevUri) {
      // Invalidate any pending seek IPC belonging to the previous track.
      seekSeq += 1;
    }
    usePlaybackClockStore
      .getState()
      .setAnchor(snap.positionMs, performance.now(), true);
    set({
      playback: snap,
    });
    if (nextUri !== prevUri) {
      loadedChaptersUri = null;
      if (!nextUri || snap.currentTrack?.mediaType !== "audiobook") {
        set({ currentChapters: [] });
      } else {
        void syncChaptersForUri(nextUri);
      }
      if (nextUri) {
        void get().refreshHomeRecents();
      }
    } else if (nextUri && loadedChaptersUri !== nextUri) {
      void syncChaptersForUri(nextUri);
    }
  };

  /**
   * Handles granular `marcy://audio-event` payloads.
   * Accepts both camelCase and snake_case timestamp keys for desktop/Android compatibility.
   */
  const handleAudioEvent = (evt: AudioEventPayload) => {
    if (evt.kind === "positionTick") {
      const pos = evt.positionMs ?? evt.position_ms ?? 0;
      const dur = evt.durationMs ?? evt.duration_ms;
      // Non-forced anchor respects seekGuardUntilPerf so late ticks cannot snap the scrubber back.
      usePlaybackClockStore.getState().setAnchor(pos);
      if (typeof dur === "number" && dur > 0) {
        const cur = get().playback;
        if (cur && cur.durationMs !== dur) {
          set({ playback: { ...cur, durationMs: dur } });
        }
      }
      return;
    }

    if (evt.kind === "playbackStateChanged") {
      const pos = evt.positionMs ?? evt.position_ms;
      const dur = evt.durationMs ?? evt.duration_ms;
      const now = performance.now();
      const nextPos =
        typeof pos === "number"
          ? pos
          : usePlaybackClockStore.getState().positionAnchorMs;
      // Force-anchor on state transitions so paused/playing position is authoritative.
      usePlaybackClockStore.getState().setAnchor(nextPos, now, true);
      set((s) => ({
        playback: s.playback
          ? {
              ...s.playback,
              status: evt.status,
              positionMs: nextPos,
              durationMs:
                typeof dur === "number" && dur > 0
                  ? dur
                  : s.playback.durationMs,
            }
          : s.playback,
      }));
      pushLog(`Playback -> ${evt.status}`);
      return;
    }

    if (evt.kind === "trackTransitioned") {
      pushLog(`Crossfade transitioned -> ${evt.uri}`);
      return;
    }

    if (evt.kind === "trackCompleted") {
      pushLog("Track completed");
      return;
    }

    if (evt.kind === "remoteCommand") {
      const cmd =
        typeof evt.command === "string"
          ? evt.command
          : `seek(${evt.command.seek}ms)`;
      pushLog(`Remote / Car MediaSession -> ${cmd}`);
      return;
    }

    if (evt.kind === "error") {
      pushLog(`Audio error: ${evt.message}`);
      set({ error: evt.message });
    }
  };

  return {
    activeRoute: "home",
    libraryTab: "songs",
    audiobookSubTab: "all",
    selectedAlbum: null,
    selectedArtist: null,
    selectedPlaylistFolderId: null,
    selectedUserPlaylistId: null,
    selectedLikedSongs: false,
    selectedSeries: null,
    selectedAudiobookAuthor: null,
    navHistory: [],
    searchFocusSeq: 0,

    nowPlayingOpen: false,
    queueOpen: false,
    audioSettingsOpen: false,
    lyricsOpen: false,
    chaptersTrack: null,
    diagnosticsOpen: false,
    spotifyImportOpen: false,
    carModeOpen: false,
    actionMenuContext: null,

    appInfo: null,
    permissions: null,
    batteryOptimizationIgnored: null,
    isAndroid: false,
    initialized: false,

    folders: [],
    tracks: [],
    tracksByUri: {},
    artists: [],
    albums: [],
    recentBooks: [],
    recentlyPlayed: [],
    favoriteTrackIds: {},
    userPlaylists: [],
    playlistMutationSeq: 0,
    spotifyImports: [],
    importerStatus: null,
    importerSettings: null,
    spotifyImportProgress: null,
    spotifyImportEvents: [],
    spotifyImportLogs: [],
    spotifySetupProgress: null,
    scanProgress: null,
    scanning: false,
    notice: null,
    noticeAction: null,
    error: null,

    playback: null,
    currentChapters: [],
    musicCount: 0,
    audiobookCount: 0,
    libraryModePref: readLibraryModePref(),
    lastNonZeroVolume: 1,
    queue: null,
    eqPresets: [],
    eventLogs: [],
    queueSwipeRightEnabled: readBoolPref(PREF_SWIPE_RIGHT, true),
    queueSwipeLeftEnabled: readBoolPref(PREF_SWIPE_LEFT, true),

    appendLog: pushLog,

    init: () => {
      // StrictMode guard: if cleanup ran while Tauri listen() promises were still pending,
      // immediately unlisten each newly resolved handle instead of leaking duplicate listeners.
      let cancelled = false;
      const unlisteners: UnlistenFn[] = [];

      const attach = async (promise: Promise<UnlistenFn>) => {
        const unlisten = await promise;
        if (cancelled) {
          try {
            unlisten();
          } catch {
            // ignore cleanup errors
          }
        } else {
          unlisteners.push(unlisten);
        }
      };

      const bindAll = async () => {
        try {
          if (cancelled) return;
          await attach(
            onPlaybackState((snap) => {
              if (!cancelled) applyPlaybackSnapshot(snap);
            })
          );
          if (cancelled) return;
          await attach(
            onQueueUpdated((q) => {
              if (!cancelled) set({ queue: q });
            })
          );
          if (cancelled) return;
          await attach(
            onAudioEvent((evt) => {
              if (!cancelled) handleAudioEvent(evt);
            })
          );
          if (cancelled) return;
          await attach(
            onScanProgress((evt) => {
              if (cancelled) return;
              if (evt.phase === "done") {
                set({ scanProgress: null, scanning: false });
              } else {
                set({ scanProgress: evt, scanning: true });
              }
            })
          );
          if (cancelled) return;
          await attach(
            onLibraryUpdated(() => {
              if (!cancelled) {
                void get().refreshLibrary();
              }
            })
          );
          if (cancelled) return;
          await attach(
            onSpotifySetupProgress((evt) => {
              if (!cancelled) {
                set({ spotifySetupProgress: evt });
              }
            })
          );
          if (cancelled) return;
          await attach(
            onSpotifyImportProgress((evt) => {
              if (cancelled) return;
              const prevJobId = get().spotifyImportProgress?.jobId ?? null;
              const isNewJob = prevJobId !== evt.jobId;
              set((s) => {
                const baseEvents = isNewJob ? [] : s.spotifyImportEvents;
                const baseLogs = isNewJob ? [] : s.spotifyImportLogs;
                const nextEvents = evt.recentEvent
                  ? baseEvents.length >= 1000
                    ? [evt.recentEvent, ...baseEvents.slice(0, 999)]
                    : [evt.recentEvent, ...baseEvents]
                  : baseEvents;
                // Cap retained events at 1000 and raw log lines at 150 to bound memory on large playlists.
                const nextLogs = evt.logLine
                  ? [...baseLogs, evt.logLine].slice(-150)
                  : baseLogs;
                return {
                  spotifyImportProgress: evt,
                  spotifyImportEvents: nextEvents,
                  spotifyImportLogs: nextLogs,
                };
              });
              if (evt.phase === "done") {
                void get().refreshLibrary();
                set({
                  notice:
                    evt.skippedCount > 0
                      ? `Imported "${evt.playlistTitle}": ${evt.downloadedCount} new · ${evt.skippedCount} skipped`
                      : `Imported "${evt.playlistTitle}": ${evt.downloadedCount} song(s) ready`,
                  noticeAction: null,
                });
              } else if (evt.phase === "cancelled") {
                void get().refreshLibrary();
              }
            })
          );
        } catch (err) {
          pushLog(`Event bind warning: ${errorMessage(err)}`);
        }
      };

      const hydrate = async () => {
        try {
          const [info, perms, snap, q, presets, batteryIgnored] = await Promise.all([
            getAppInfo(),
            checkStoragePermissions().catch(() => null),
            getPlaybackState().catch(() => null),
            queueGetState().catch(() => null),
            listEqPresets().catch(() => []),
            checkBatteryOptimization().catch(() => null),
          ]);
          if (cancelled) return;
          set({
            appInfo: info,
            isAndroid: info.os === "android",
            permissions: perms,
            batteryOptimizationIgnored: batteryIgnored,
            eqPresets: presets,
            queue: q,
          });
          if (snap) applyPlaybackSnapshot(snap);
          await get().refreshLibrary();
          if (!cancelled) {
            set({ initialized: true });
          }
        } catch (err) {
          if (!cancelled) {
            set({ error: errorMessage(err), initialized: true });
          }
        }
      };

      void bindAll();
      void hydrate();

      // Re-check battery exemption when returning from Android system settings.
      const onWindowFocus = () => {
        if (!cancelled && get().isAndroid) {
          void get().refreshBatteryOptimization();
        }
      };
      window.addEventListener("focus", onWindowFocus);

      // Tick only the isolated playback clock store every 100 ms so unrelated subscribers don't re-render.
      const timer = window.setInterval(() => {
        const pb = get().playback;
        if (!pb || pb.status !== "playing") return;
        const speed = pb.speed > 0 ? pb.speed : 1;
        usePlaybackClockStore.getState().tick(true, speed, pb.durationMs);
      }, 100);

      return () => {
        cancelled = true;
        window.removeEventListener("focus", onWindowFocus);
        window.clearInterval(timer);
        while (unlisteners.length > 0) {
          try {
            unlisteners.pop()?.();
          } catch {
            // ignore cleanup errors
          }
        }
      };
    },

    refreshLibrary: async () => {
      const seq = ++refreshLibrarySeq;
      try {
        const [
          folders,
          tracks,
          artists,
          albums,
          recentBooks,
          recentlyPlayed,
          spotifyImports,
          favIds,
          userPlaylists,
        ] = await Promise.all([
          listFolders(),
          getLibraryTracks(null),
          getLibraryArtists(),
          getLibraryAlbums(),
          listRecentAudiobooks(200),
          listRecentlyPlayed(16),
          listSpotifyImports().catch(() => []),
          listFavoriteTrackIds().catch(() => null),
          listUserPlaylists().catch(() => null),
        ]);
        if (seq !== refreshLibrarySeq) return;
        const tracksByUri: Record<string, TrackRecord> = {};
        let musicCount = 0;
        let audiobookCount = 0;
        for (const t of tracks) {
          tracksByUri[t.uri] = t;
          if (t.mediaType === "music") musicCount += 1;
          else if (t.mediaType === "audiobook") audiobookCount += 1;
        }
        // Preserve existing favorites/playlists if those optional queries failed transiently (null).
        const nextFavorites =
          favIds === null
            ? get().favoriteTrackIds
            : favIds.reduce<Record<number, true>>((acc, id) => {
                acc[id] = true;
                return acc;
              }, {});
        set({
          folders,
          tracks,
          tracksByUri,
          musicCount,
          audiobookCount,
          artists,
          albums,
          recentBooks,
          recentlyPlayed,
          spotifyImports,
          favoriteTrackIds: nextFavorites,
          userPlaylists: userPlaylists ?? get().userPlaylists,
        });
        const curUri = get().playback?.currentTrack?.uri ?? null;
        if (curUri) {
          void syncChaptersForUri(curUri);
        }
        const EXPECTED_METADATA_VERSION = 4;
        const AUTO_RESCAN_KEY = "marcy:lastAutoRescanMetadataVersion";
        let alreadyAutoRescanned = false;
        try {
          alreadyAutoRescanned =
            typeof localStorage !== "undefined" &&
            localStorage.getItem(AUTO_RESCAN_KEY) ===
              String(EXPECTED_METADATA_VERSION);
        } catch {
          alreadyAutoRescanned = false;
        }
        if (
          !autoRescanAttempted &&
          !alreadyAutoRescanned &&
          !get().scanning &&
          tracks.some((t) => t.metadataVersion < EXPECTED_METADATA_VERSION)
        ) {
          autoRescanAttempted = true;
          void runRescanAll("Updating library metadata…").then((succeeded) => {
            if (!succeeded) return;
            try {
              if (typeof localStorage !== "undefined") {
                localStorage.setItem(
                  AUTO_RESCAN_KEY,
                  String(EXPECTED_METADATA_VERSION),
                );
              }
            } catch {
              // ignore storage quota/access errors
            }
          });
        }
      } catch (err) {
        if (seq === refreshLibrarySeq) {
          set({ error: errorMessage(err) });
        }
      }
    },

    refreshHomeRecents: async () => {
      try {
        const [recentBooks, recentlyPlayed] = await Promise.all([
          listRecentAudiobooks(200),
          listRecentlyPlayed(16),
        ]);
        set({ recentBooks, recentlyPlayed });
      } catch {
        // non-critical background refresh
      }
    },

    refreshPermissions: async () => {
      try {
        const perms = await checkStoragePermissions();
        set({ permissions: perms });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    requestPermissions: async () => {
      try {
        const perms = await requestStoragePermissions();
        set({
          permissions: perms,
          notice: "Storage & notification permissions updated.",
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    refreshBatteryOptimization: async () => {
      try {
        const ignoring = await checkBatteryOptimization();
        set({ batteryOptimizationIgnored: ignoring });
      } catch {
        // non-critical
      }
    },

    openBatterySettings: async () => {
      try {
        await openBatteryOptimizationSettings();
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    addFolder: async (kind) => {
      set({ error: null });
      try {
        const picked = await pickFolder();
        if (!picked) return;
        set({
          scanning: true,
          notice: `Scanning ${picked.name} (${kind})...`,
          noticeAction: null,
        });
        const summary = await addAndScanFolder(picked.uri, picked.name, kind);
        await get().refreshLibrary();
        set({
          scanning: false,
          scanProgress: null,
          notice: `Scanned "${picked.name}": ${summary.scannedFiles} updated, ${summary.skippedUnchanged} unchanged`,
          noticeAction: null,
        });
      } catch (err) {
        set({ scanning: false, scanProgress: null, error: errorMessage(err) });
      }
    },

    toggleFolderKind: async (folder) => {
      const nextKind: FolderKind =
        folder.kind === "music" ? "audiobook" : "music";
      set({ error: null });
      let kindUpdated = false;
      try {
        await setFolderKind(folder.id, nextKind);
        kindUpdated = true;
        set({ scanning: true, scanProgress: null });
        await scanFolderById(folder.id);
        await get().refreshLibrary();
        set({
          notice: `Moved "${folder.name}" to ${
            nextKind === "audiobook" ? "Audiobooks" : "Music"
          }.`,
          noticeAction: null,
        });
      } catch (err) {
        if (kindUpdated) {
          try {
            await get().refreshLibrary();
          } catch {
            // Preserve the original scan error.
          }
        }
        set({ error: errorMessage(err) });
      } finally {
        set({ scanning: false, scanProgress: null });
      }
    },

    setTrackMediaType: async (trackId, mediaType) => {
      set({ error: null });
      try {
        const updated = await apiSetTrackMediaType(trackId, mediaType);
        await get().refreshLibrary();
        set({
          notice: `Moved "${updated.title}" to ${
            mediaType === "audiobook" ? "Audiobooks" : "Music"
          }.`,
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    setPlaylistCustomCover: async (folderId, imageBytes) => {
      set({ error: null });
      try {
        await setFolderCustomArt(folderId, imageBytes);
        await get().refreshLibrary();
        set({
          notice: imageBytes
            ? "Playlist cover updated."
            : "Playlist cover reset to album mosaic.",
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    toggleFavorite: async (trackId) => {
      try {
        const liked = await apiToggleFavorite(trackId);
        set((s) => {
          const next = { ...s.favoriteTrackIds };
          if (liked) next[trackId] = true;
          else delete next[trackId];
          return {
            favoriteTrackIds: next,
            notice: liked ? "Added to Liked Songs." : "Removed from Liked Songs.",
            noticeAction: null,
          };
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    createUserPlaylist: async (name, description = "") => {
      try {
        const created = await apiCreateUserPlaylist(name, description);
        const userPlaylists = await listUserPlaylists();
        set({
          userPlaylists,
          notice: `Created playlist "${created.name}".`,
          noticeAction: null,
        });
        return created;
      } catch (err) {
        set({ error: errorMessage(err) });
        return null;
      }
    },

    renameUserPlaylist: async (playlistId, name) => {
      try {
        const updated = await apiRenameUserPlaylist(playlistId, name);
        const userPlaylists = await listUserPlaylists();
        set({
          userPlaylists,
          notice: `Renamed playlist to "${updated.name}".`,
          noticeAction: null,
        });
        return true;
      } catch (err) {
        set({ error: errorMessage(err) });
        return false;
      }
    },

    deleteUserPlaylist: async (playlistId) => {
      try {
        await apiDeleteUserPlaylist(playlistId);
        const userPlaylists = await listUserPlaylists();
        set((s) => ({
          userPlaylists,
          selectedUserPlaylistId:
            s.selectedUserPlaylistId === playlistId
              ? null
              : s.selectedUserPlaylistId,
          navHistory: s.navHistory.filter(
            (h) => h.selectedUserPlaylistId !== playlistId
          ),
          notice: "Playlist deleted.",
          noticeAction: null,
        }));
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    setUserPlaylistCover: async (playlistId, imageBytes) => {
      try {
        await setUserPlaylistCustomArt(playlistId, imageBytes);
        const userPlaylists = await listUserPlaylists();
        set({
          userPlaylists,
          notice: imageBytes
            ? "Playlist cover updated."
            : "Playlist cover reset to mosaic.",
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    addTrackToUserPlaylist: async (playlistId, trackId, playlistName) => {
      try {
        const added = await addTrackToPlaylist(playlistId, trackId);
        const userPlaylists = await listUserPlaylists();
        set((s) => ({
          userPlaylists,
          playlistMutationSeq: added
            ? s.playlistMutationSeq + 1
            : s.playlistMutationSeq,
          notice: added
            ? `Added to ${playlistName ? `"${playlistName}"` : "playlist"}.`
            : `Already in ${playlistName ? `"${playlistName}"` : "playlist"}.`,
          noticeAction: null,
        }));
        return added;
      } catch (err) {
        set({ error: errorMessage(err) });
        return false;
      }
    },

    removeTrackFromUserPlaylist: async (playlistId, trackId) => {
      try {
        await removeTrackFromPlaylist(playlistId, trackId);
        const userPlaylists = await listUserPlaylists();
        set((s) => ({
          userPlaylists,
          playlistMutationSeq: s.playlistMutationSeq + 1,
          notice: "Removed track from playlist.",
          noticeAction: null,
        }));
        return true;
      } catch (err) {
        set({ error: errorMessage(err) });
        return false;
      }
    },

    reorderUserPlaylistTrack: async (playlistId, fromIdx, toIdx) => {
      try {
        await reorderPlaylistTrack(playlistId, fromIdx, toIdx);
        const userPlaylists = await listUserPlaylists();
        set({ userPlaylists });
        return true;
      } catch (err) {
        set({ error: errorMessage(err) });
        return false;
      }
    },

    rescanAll: async () => {
      await runRescanAll("Rescanning folders...");
    },

    importMediaStore: async () => {
      set({
        error: null,
        scanning: true,
        notice: "Importing Android MediaStore...",
        noticeAction: null,
      });
      try {
        const summary = await importMediaStoreToLibrary();
        await get().refreshLibrary();
        set({
          scanning: false,
          scanProgress: null,
          notice: `MediaStore import complete: ${summary.scannedFiles} indexed.`,
          noticeAction: null,
        });
      } catch (err) {
        set({ scanning: false, scanProgress: null, error: errorMessage(err) });
      }
    },

    removeFolderById: async (folderId) => {
      set({ error: null });
      try {
        await removeFolder(folderId);
        await get().refreshLibrary();
        set({ notice: "Folder removed from library.", noticeAction: null });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    playContext: async (tracks, index, shuffle, contextLabel, startPosMs) => {
      if (tracks.length === 0) return;
      set({ error: null });
      try {
        const items = tracks.map(asAudioItem);
        const snap = await queuePlayContext(
          items,
          index,
          shuffle,
          contextLabel,
          startPosMs
        );
        applyPlaybackSnapshot(snap);
        const q = await queueGetState();
        set({ queue: q });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    shuffleAllMusic: async () => {
      const musicTracks = get()
        .tracks.filter((t) => t.mediaType === "music")
        .map(toAudioTrackItem);
      if (musicTracks.length === 0) {
        set({
          notice: "Add a music folder first to shuffle your library.",
          noticeAction: null,
          activeRoute: "library",
          libraryTab: "folders",
        });
        return;
      }
      set({ error: null });
      try {
        const snap = await queueShuffleAll(musicTracks, "All Music");
        applyPlaybackSnapshot(snap);
        const q = await queueGetState();
        set({ queue: q });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    shuffleContext: async (tracks, contextLabel) => {
      if (tracks.length === 0) return;
      set({ error: null });
      try {
        const items = tracks.map(asAudioItem);
        const snap = await queueShuffleAll(items, contextLabel);
        applyPlaybackSnapshot(snap);
        const q = await queueGetState();
        set({ queue: q });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    playAudiobook: async (track, startPosMs) => {
      const books = get()
        .tracks.filter((t) => t.mediaType === "audiobook")
        .map(toAudioTrackItem);
      const list = books.length > 0 ? books : [toAudioTrackItem(track)];
      const idx = Math.max(
        0,
        list.findIndex((b) => b.uri === track.uri)
      );
      await get().playContext(list, idx, false, "Audiobooks", startPosMs);
    },

    togglePlayPause: async () => {
      const status = get().playback?.status ?? "stopped";
      set({ error: null });
      try {
        const snap =
          status === "playing" ? await playerPause() : await playerPlay();
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    next: async () => {
      set({ error: null });
      try {
        const snap = await playerNext();
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    previous: async () => {
      set({ error: null });
      try {
        const snap = await playerPrevious();
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    nextChapter: async () => {
      const s = get();
      const posMs = usePlaybackClockStore.getState().displayPositionMs;
      if (
        s.playback?.currentTrack?.mediaType === "audiobook" &&
        s.currentChapters.length > 0
      ) {
        const active = findActiveChapter(s.currentChapters, posMs);
        if (active) {
          const curArrIdx = s.currentChapters.findIndex(
            (c) => c.index === active.index
          );
          if (curArrIdx >= 0 && curArrIdx + 1 < s.currentChapters.length) {
            await s.seek(s.currentChapters[curArrIdx + 1].startMs);
            return;
          }
        }
      }
      await s.next();
    },

    previousChapter: async () => {
      const s = get();
      const posMs = usePlaybackClockStore.getState().displayPositionMs;
      if (
        s.playback?.currentTrack?.mediaType === "audiobook" &&
        s.currentChapters.length > 0
      ) {
        const active = findActiveChapter(s.currentChapters, posMs);
        if (active) {
          const curArrIdx = s.currentChapters.findIndex(
            (c) => c.index === active.index
          );
          if (posMs - active.startMs > 4000 || curArrIdx <= 0) {
            await s.seek(active.startMs);
            return;
          }
          await s.seek(s.currentChapters[curArrIdx - 1].startMs);
          return;
        }
      }
      await s.previous();
    },

    seek: async (positionMs) => {
      const target = Math.max(0, Math.floor(positionMs));
      const seq = ++seekSeq;
      // Optimistically jump the scrubber and block stale position ticks for 450 ms.
      usePlaybackClockStore.getState().setOptimisticSeek(target, 450);
      try {
        const snap = await playerSeek(target);
        if (seq === seekSeq) {
          applyPlaybackSnapshot(snap);
        }
      } catch (err) {
        // Roll back only if this is still the latest seek attempt (no newer seek or track switch).
        if (seq === seekSeq) {
          const fallbackPos = get().playback?.positionMs ?? 0;
          usePlaybackClockStore
            .getState()
            .setAnchor(fallbackPos, performance.now(), true);
          set({ error: errorMessage(err) });
        }
      }
    },

    skipBy: async (deltaMs) => {
      const s = get();
      const dur = s.playback?.durationMs ?? 0;
      const raw = usePlaybackClockStore.getState().displayPositionMs + deltaMs;
      const target =
        dur > 0 ? Math.min(dur, Math.max(0, raw)) : Math.max(0, raw);
      await s.seek(target);
    },

    setVolume: async (volume) => {
      try {
        const snap = await playerSetVolume(volume);
        if (snap.volume > 0.01) {
          set({ lastNonZeroVolume: snap.volume });
        }
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    toggleMute: async () => {
      const s = get();
      const currentVol = s.playback?.volume ?? 1;
      if (currentVol > 0.001) {
        if (currentVol > 0.01) {
          set({ lastNonZeroVolume: currentVol });
        }
        await s.setVolume(0);
      } else {
        const restore = s.lastNonZeroVolume > 0.01 ? s.lastNonZeroVolume : 1;
        await s.setVolume(restore);
      }
    },

    setSpeed: async (speed) => {
      try {
        const snap = await playerSetSpeed(speed);
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    setCrossfade: async (durationMs) => {
      try {
        const snap = await playerSetCrossfade(durationMs);
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    applyEq: async (config, presetName) => {
      try {
        const snap = await playerSetEq(config, presetName ?? null);
        applyPlaybackSnapshot(snap);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    savePreset: async (name, preampDb, bandsDb) => {
      const trimmed = name.trim();
      if (!trimmed) return false;
      try {
        const presets = await saveEqPreset(trimmed, preampDb, bandsDb);
        set({
          eqPresets: presets,
          notice: `Saved EQ preset "${trimmed}".`,
          noticeAction: null,
        });
        return true;
      } catch (err) {
        set({ error: errorMessage(err) });
        return false;
      }
    },

    deletePreset: async (name) => {
      try {
        const presets = await deleteEqPreset(name);
        set({
          eqPresets: presets,
          notice: `Deleted EQ preset "${name}".`,
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    enqueueNext: async (track) => {
      try {
        const q = await queueAddNext(asAudioItem(track));
        set({ queue: q, notice: `Playing next: ${track.title}`, noticeAction: null });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    enqueueEnd: async (track) => {
      try {
        const q = await queueAddEnd(asAudioItem(track));
        set({ queue: q, notice: `Added to queue: ${track.title}`, noticeAction: null });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    reorderQueue: async (fromIdx, toIdx) => {
      if (fromIdx === toIdx) return;
      try {
        const q = await queueReorder(fromIdx, toIdx);
        set({ queue: q });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    removeQueueItem: async (index) => {
      const prevQueue = get().queue;
      const wasUserQueue = prevQueue ? index < prevQueue.userQueue.length : true;
      const removed = prevQueue
        ? wasUserQueue
          ? prevQueue.userQueue[index]
          : prevQueue.contextQueue[index - prevQueue.userQueue.length]
        : undefined;
      try {
        const q = await queueRemove(index);
        set({
          queue: q,
          notice: removed
            ? `Removed "${removed.title}" from queue.`
            : "Removed track from queue.",
          noticeAction: removed
            ? {
                label: "Undo",
                onAction: () => {
                  void (async () => {
                    try {
                      // Re-insert at front via queueAddNext, then move back into its original
                      // userQueue or contextQueue slot using queueReorder.
                      let nextQ = await queueAddNext(removed);
                      const total =
                        nextQ.userQueue.length + nextQ.contextQueue.length;
                      const target = Math.max(0, Math.min(index, total - 1));
                      if (wasUserQueue) {
                        if (target > 0) {
                          nextQ = await queueReorder(0, target);
                        }
                      } else if (nextQ.contextQueue.length > 0) {
                        // Moving past userQueue.length shifts the item into contextQueue first.
                        const pivot = Math.min(
                          nextQ.userQueue.length,
                          total - 1
                        );
                        nextQ = await queueReorder(0, pivot);
                        if (target !== pivot) {
                          nextQ = await queueReorder(pivot, target);
                        }
                      }
                      set({ queue: nextQ, notice: null, noticeAction: null });
                    } catch (err) {
                      set({ error: errorMessage(err) });
                    }
                  })();
                },
              }
            : null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    promoteQueueItem: async (index, title) => {
      try {
        const q = await queuePromoteToUserQueue(index);
        set({
          queue: q,
          notice: title ? `Added to queue: ${title}` : null,
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    clearUserQueue: async () => {
      try {
        const q = await queueClearUserQueue();
        set({
          queue: q,
          notice: "Cleared Up Next queue.",
          noticeAction: null,
        });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    jumpToQueueItem: async (index) => {
      try {
        const snap = await queueJumpTo(index);
        applyPlaybackSnapshot(snap);
        const q = await queueGetState();
        set({ queue: q });
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    toggleShuffle: async () => {
      const enabled = !(
        get().queue?.shuffleEnabled ??
        get().playback?.shuffleEnabled ??
        false
      );
      try {
        const q = await queueSetShuffle(enabled);
        set((s) => ({
          queue: q,
          playback: s.playback
            ? { ...s.playback, shuffleEnabled: q.shuffleEnabled }
            : s.playback,
        }));
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    cycleRepeat: async () => {
      const current: RepeatMode =
        get().queue?.repeatMode ?? get().playback?.repeatMode ?? "off";
      const next: RepeatMode =
        current === "off" ? "all" : current === "all" ? "one" : "off";
      try {
        const q = await queueSetRepeat(next);
        set((s) => ({
          queue: q,
          playback: s.playback
            ? { ...s.playback, repeatMode: q.repeatMode }
            : s.playback,
        }));
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },

    setRoute: (route) =>
      set((s) => {
        if (
          s.activeRoute === route &&
          !s.selectedAlbum &&
          !s.selectedArtist &&
          s.selectedPlaylistFolderId === null &&
          s.selectedUserPlaylistId === null &&
          !s.selectedLikedSongs &&
          s.selectedSeries === null &&
          s.selectedAudiobookAuthor === null
        ) {
          return s;
        }
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: route,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    focusSearch: () => {
      get().setRoute("search");
      set((s) => ({ searchFocusSeq: s.searchFocusSeq + 1 }));
    },
    setLibraryTab: (tab) =>
      set((s) => {
        if (
          s.activeRoute === "library" &&
          s.libraryTab === tab &&
          !s.selectedAlbum &&
          !s.selectedArtist &&
          s.selectedPlaylistFolderId === null &&
          s.selectedUserPlaylistId === null &&
          !s.selectedLikedSongs &&
          s.selectedSeries === null &&
          s.selectedAudiobookAuthor === null
        ) {
          return s;
        }
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: tab,
          selectedAlbum: null,
          selectedArtist: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    setLibraryModePref: (pref) => {
      writeLibraryModePref(pref);
      set({ libraryModePref: pref });
    },
    setAudiobookSubTab: (tab) =>
      set((s) => {
        if (
          s.audiobookSubTab === tab &&
          s.selectedSeries === null &&
          s.selectedAudiobookAuthor === null
        ) {
          return s;
        }
        return {
          audiobookSubTab: tab,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
        };
      }),
    openAlbum: (album) =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "albums",
          selectedAlbum: album,
          selectedArtist: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openArtist: (artistName) =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "artists",
          selectedArtist: artistName,
          selectedAlbum: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openPlaylist: (folderId) =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "playlists",
          selectedPlaylistFolderId: folderId,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          selectedAlbum: null,
          selectedArtist: null,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openSeries: (seriesName) =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "audiobooks",
          selectedSeries: seriesName,
          selectedAudiobookAuthor: null,
          selectedAlbum: null,
          selectedArtist: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openAudiobookAuthor: (authorName) =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "audiobooks",
          selectedAudiobookAuthor: authorName,
          selectedSeries: null,
          selectedAlbum: null,
          selectedArtist: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openBooksHome: () =>
      set((s) => {
        if (
          s.activeRoute === "library" &&
          s.libraryTab === "audiobooks" &&
          !s.selectedAlbum &&
          !s.selectedArtist &&
          s.selectedPlaylistFolderId === null &&
          s.selectedUserPlaylistId === null &&
          !s.selectedLikedSongs &&
          s.selectedSeries === null &&
          s.selectedAudiobookAuthor === null
        ) {
          return s;
        }
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "audiobooks",
          selectedAlbum: null,
          selectedArtist: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openLikedSongs: () =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "playlists",
          selectedLikedSongs: true,
          selectedUserPlaylistId: null,
          selectedPlaylistFolderId: null,
          selectedAlbum: null,
          selectedArtist: null,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    openUserPlaylist: (playlistId) =>
      set((s) => {
        const prev = captureNavSnapshot(s);
        return {
          activeRoute: "library",
          libraryTab: "playlists",
          selectedUserPlaylistId: playlistId,
          selectedLikedSongs: false,
          selectedPlaylistFolderId: null,
          selectedAlbum: null,
          selectedArtist: null,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
          navHistory: [...s.navHistory.slice(-29), prev],
        };
      }),
    clearDrilldown: () =>
      set((s) => {
        if (s.navHistory.length > 0) {
          const prev = s.navHistory[s.navHistory.length - 1];
          return {
            ...prev,
            navHistory: s.navHistory.slice(0, -1),
          };
        }
        return {
          selectedAlbum: null,
          selectedArtist: null,
          selectedPlaylistFolderId: null,
          selectedUserPlaylistId: null,
          selectedLikedSongs: false,
          selectedSeries: null,
          selectedAudiobookAuthor: null,
        };
      }),
    handleBack: () => {
      const s = get();
      // Dismissal priority: transient modals/menus -> overlays/drawers -> Now Playing ->
      // library drilldowns -> navHistory stack -> Home route -> false (let Android exit).
      if (useSleepTimerStore.getState().modalOpen) {
        useSleepTimerStore.getState().setModalOpen(false);
        return true;
      }
      if (s.actionMenuContext !== null) {
        set({ actionMenuContext: null });
        return true;
      }
      if (s.carModeOpen) {
        set({ carModeOpen: false });
        return true;
      }
      if (s.spotifyImportOpen) {
        set({ spotifyImportOpen: false });
        return true;
      }
      if (s.diagnosticsOpen) {
        set({ diagnosticsOpen: false });
        return true;
      }
      if (s.lyricsOpen) {
        set({ lyricsOpen: false });
        return true;
      }
      if (s.queueOpen) {
        set({ queueOpen: false });
        return true;
      }
      if (s.audioSettingsOpen) {
        set({ audioSettingsOpen: false });
        return true;
      }
      if (s.chaptersTrack !== null) {
        set({ chaptersTrack: null });
        return true;
      }
      if (s.nowPlayingOpen) {
        set({ nowPlayingOpen: false });
        return true;
      }
      if (
        s.selectedAlbum !== null ||
        s.selectedArtist !== null ||
        s.selectedPlaylistFolderId !== null ||
        s.selectedUserPlaylistId !== null ||
        s.selectedLikedSongs ||
        s.selectedSeries !== null ||
        s.selectedAudiobookAuthor !== null
      ) {
        s.clearDrilldown();
        return true;
      }
      if (s.navHistory.length > 0) {
        const prev = s.navHistory[s.navHistory.length - 1];
        set({
          ...prev,
          navHistory: s.navHistory.slice(0, -1),
        });
        return true;
      }
      if (s.activeRoute !== "home") {
        set({ activeRoute: "home" });
        return true;
      }
      return false;
    },

    setNowPlayingOpen: (open) => set({ nowPlayingOpen: open }),
    setQueueOpen: (open) => set({ queueOpen: open }),
    setAudioSettingsOpen: (open) => set({ audioSettingsOpen: open }),
    setLyricsOpen: (open) => set({ lyricsOpen: open }),
    openChaptersForTrack: (track) => set({ chaptersTrack: track }),
    openChaptersForCurrent: () => {
      const s = get();
      const uri = s.playback?.currentTrack?.uri;
      if (!uri) return;
      const rec = s.tracksByUri[uri] ?? null;
      if (rec) set({ chaptersTrack: rec });
    },
    setDiagnosticsOpen: (open) => set({ diagnosticsOpen: open }),
    setSpotifyImportOpen: (open) => {
      set({ spotifyImportOpen: open });
      if (open && !get().isAndroid) {
        void get().refreshImporterState();
      }
    },
    setCarModeOpen: (open) => set({ carModeOpen: open }),
    openTrackActionMenu: (track, userPlaylistId) =>
      set({ actionMenuContext: { track, userPlaylistId } }),
    closeTrackActionMenu: () => set({ actionMenuContext: null }),
    refreshImporterState: async () => {
      try {
        const [status, settings, imports] = await Promise.all([
          checkImporterStatus(),
          getImporterSettings(),
          listSpotifyImports().catch(() => get().spotifyImports),
        ]);
        set({
          importerStatus: status,
          importerSettings: settings,
          spotifyImports: imports,
        });
      } catch {
        // non-critical background check
      }
    },
    setImporterSettingsState: (settings) => set({ importerSettings: settings }),
    setImporterStatusState: (status) => set({ importerStatus: status }),
    syncSpotifyPlaylist: async (folderId) => {
      set({ spotifyImportOpen: true, error: null });
      if (!get().isAndroid) {
        void get().refreshImporterState();
      }
      try {
        await resyncSpotifyFolder(folderId);
      } catch (err) {
        set({ error: errorMessage(err) });
      }
    },
    clearSpotifyImportProgress: () =>
      set({
        spotifyImportProgress: null,
        spotifyImportEvents: [],
        spotifyImportLogs: [],
      }),
    setQueueSwipeRightEnabled: (enabled) => {
      writeBoolPref(PREF_SWIPE_RIGHT, enabled);
      set({ queueSwipeRightEnabled: enabled });
    },
    setQueueSwipeLeftEnabled: (enabled) => {
      writeBoolPref(PREF_SWIPE_LEFT, enabled);
      set({ queueSwipeLeftEnabled: enabled });
    },
    closeAllDrawers: () => {
      useSleepTimerStore.getState().setModalOpen(false);
      set({
        nowPlayingOpen: false,
        queueOpen: false,
        audioSettingsOpen: false,
        lyricsOpen: false,
        chaptersTrack: null,
        diagnosticsOpen: false,
        spotifyImportOpen: false,
        carModeOpen: false,
        actionMenuContext: null,
      });
    },
    setNotice: (msg, action = null) => set({ notice: msg, noticeAction: action }),
    setError: (msg) => set({ error: msg }),
    clearBanner: () => set({ notice: null, noticeAction: null, error: null }),
  };
});
