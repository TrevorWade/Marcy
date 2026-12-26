/**
 * @file library.ts
 * Typed Tauri IPC wrapper for the local SQLite library index: folders, tracks, chapters,
 * search, audiobook progress/bookmarks, favorites, and user playlists.
 *
 * Cross-layer contract:
 * - Custom artwork protocol: `artUrl()` resolves cached art hashes to
 *   `http://marcy-art.localhost/<artHash>.jpg`.
 * - Events listened:
 *   - `marcy://scan-progress` -> `ScanProgressEvent`
 *   - `marcy://library-updated` -> `void`
 * - Commands invoked: `add_and_scan_folder`, `set_folder_kind`, `set_track_media_type`, `set_folder_custom_art`,
 *   `scan_folder_cmd`, `scan_all_folders`, `import_mediastore_to_library`, `list_folders`,
 *   `remove_folder`, `get_library_tracks`, `get_library_artists`, `get_library_albums`,
 *   `list_recently_played`, `get_track_chapters`, `search_library`, `get_audiobook_progress`,
 *   `save_audiobook_progress`, `list_recent_audiobooks`, `add_bookmark`, `list_bookmarks`,
 *   `delete_bookmark`, `toggle_favorite`, `list_favorite_track_ids`, `list_favorite_tracks`,
 *   `create_user_playlist`, `rename_user_playlist`, `delete_user_playlist`,
 *   `set_user_playlist_custom_art`, `list_user_playlists`, `get_user_playlist_tracks`,
 *   `add_track_to_playlist`, `remove_track_from_playlist`, `reorder_playlist_track`.
 *
 * Units contract:
 * - `durationMs`, `totalDurationMs`, `startMs`, `endMs`, `positionMs`, and `elapsedMs` are in `ms`.
 * - `sizeBytes` is in bytes.
 * - `playbackSpeed` is a playback rate multiplier.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AudioTrackItem, MediaType } from "./audio";

export type FolderKind = "music" | "audiobook";

export interface FolderRecord {
  id: number;
  uriOrPath: string;
  name: string;
  kind: FolderKind;
  lastScannedAt: number | null;
  customArtHash: string | null;
}

export interface TrackRecord {
  id: number;
  folderId: number;
  uri: string;
  fileName: string;
  mediaType: MediaType;
  title: string;
  artist: string;
  albumArtist: string;
  album: string;
  trackNo: number | null;
  discNo: number | null;
  /** Track duration in milliseconds (`ms`). */
  durationMs: number;
  artHash: string | null;
  mtime: number;
  sizeBytes: number;
  lrcUri: string | null;
  chapterCount: number;
  series: string | null;
  seriesIndex: number | null;
  subtitle: string | null;
  parentDir: string | null;
  mediaTypeOverride: MediaType | null;
  metadataVersion: number;
}

export interface ChapterRecord {
  id: number;
  trackId: number;
  index: number;
  title: string;
  /** Chapter start timestamp in milliseconds (`ms`). */
  startMs: number;
  /** Chapter end timestamp in milliseconds (`ms`). May be `<= startMs` when open-ended. */
  endMs: number;
}

export interface AudiobookProgress {
  trackId: number;
  /** Saved resume position in milliseconds (`ms`). */
  positionMs: number;
  chapterIndex: number;
  playbackSpeed: number;
  updatedAt: number;
}

export interface RecentAudiobook {
  track: TrackRecord;
  progress: AudiobookProgress;
}

export interface BookmarkRecord {
  id: number;
  trackId: number;
  /** Bookmarked timestamp in milliseconds (`ms`). */
  positionMs: number;
  note: string;
  createdAt: number;
}

export interface ArtistSummary {
  name: string;
  trackCount: number;
  albumCount: number;
  artHash: string | null;
}

export interface AlbumSummary {
  album: string;
  albumArtist: string;
  trackCount: number;
  /** Sum of album track durations in milliseconds (`ms`). */
  totalDurationMs: number;
  artHash: string | null;
}

export interface UserPlaylistSummary {
  id: number;
  name: string;
  description: string;
  customArtHash: string | null;
  trackCount: number;
  /** Sum of playlist track durations in milliseconds (`ms`). */
  totalDurationMs: number;
  artHashes: string[];
  createdAt: number;
  updatedAt: number;
}

export type TopSearchResult =
  | { kind: "song"; track: TrackRecord }
  | { kind: "audiobook"; track: TrackRecord }
  | { kind: "artist"; artist: ArtistSummary }
  | { kind: "album"; album: AlbumSummary };

export interface GroupedSearchResults {
  topResult: TopSearchResult | null;
  artists: ArtistSummary[];
  albums: AlbumSummary[];
  songs: TrackRecord[];
  audiobooks: TrackRecord[];
  /** Search execution duration in milliseconds (`ms`). */
  elapsedMs: number;
}

export interface ScanSummary {
  folderId: number;
  scannedFiles: number;
  skippedUnchanged: number;
  removedFiles: number;
  chaptersExtracted: number;
  /** Total scan execution duration in milliseconds (`ms`). */
  elapsedMs: number;
}

export interface ScanProgressEvent {
  folderId: number;
  folderName: string;
  folderKind: FolderKind;
  phase: "listing" | "scanning" | "indexing" | "done" | string;
  scanned: number;
  total: number;
}

/** Resolves a cached artwork SHA/hash to the custom `marcy-art.localhost` protocol URL, or `null`. */
export function artUrl(artHash: string | null | undefined): string | null {
  if (!artHash) return null;
  return `http://marcy-art.localhost/${artHash}.jpg`;
}

/** Projects a DB `TrackRecord` into the lighter `AudioTrackItem` expected by playback/queue IPCs. */
export function toAudioTrackItem(t: TrackRecord): AudioTrackItem {
  return {
    uri: t.uri,
    fileName: t.fileName,
    title: t.title,
    artist: t.artist,
    album: t.album,
    durationMs: t.durationMs,
    mediaType: t.mediaType,
    sizeBytes: t.sizeBytes,
  };
}

/** IPC `add_and_scan_folder`: registers a folder path or SAF URI and runs an initial scan. */
export const addAndScanFolder = (
  uriOrPath: string,
  name: string,
  kind: FolderKind
) =>
  invoke<ScanSummary>("add_and_scan_folder", {
    uriOrPath,
    name,
    kind,
  });

/** IPC `set_folder_kind`: toggles a folder between `"music"` and `"audiobook"` classification. */
export const setFolderKind = (folderId: number, kind: FolderKind) =>
  invoke<FolderRecord>("set_folder_kind", { folderId, kind });

/** IPC `set_track_media_type`: overrides a track's classification and pins it across rescans. */
export const setTrackMediaType = (trackId: number, mediaType: MediaType) =>
  invoke<TrackRecord>("set_track_media_type", { trackId, mediaType });

/** IPC `set_folder_custom_art`: stores custom JPEG bytes (`number[]`) or clears art when `null`. */
export const setFolderCustomArt = (
  folderId: number,
  imageBytes: number[] | null
) => invoke<FolderRecord>("set_folder_custom_art", { folderId, imageBytes });

/** IPC `scan_folder_cmd`: rescans a single registered folder by ID. */
export const scanFolderById = (folderId: number) =>
  invoke<ScanSummary>("scan_folder_cmd", { folderId });

/** IPC `scan_all_folders`: rescans all registered library folders. */
export const scanAllFolders = () => invoke<ScanSummary[]>("scan_all_folders");

/** IPC `import_mediastore_to_library`: imports Android MediaStore entries into the SQLite index. */
export const importMediaStoreToLibrary = () =>
  invoke<ScanSummary>("import_mediastore_to_library");

/** IPC `list_folders`: lists all registered library folders. */
export const listFolders = () => invoke<FolderRecord[]>("list_folders");

/** IPC `remove_folder`: unregisters a folder and its indexed tracks from the library. */
export const removeFolder = (folderId: number) =>
  invoke<void>("remove_folder", { folderId });

/** IPC `get_library_tracks`: returns all indexed tracks, optionally filtered by `mediaType`. */
export const getLibraryTracks = (mediaType?: MediaType | null) =>
  invoke<TrackRecord[]>("get_library_tracks", {
    mediaType: mediaType ?? null,
  });

/** IPC `get_library_artists`: lists aggregated artist summaries. */
export const getLibraryArtists = () =>
  invoke<ArtistSummary[]>("get_library_artists");

/** IPC `get_library_albums`: lists aggregated album summaries. */
export const getLibraryAlbums = () =>
  invoke<AlbumSummary[]>("get_library_albums");

/** IPC `list_recently_played`: returns up to `limit` (default `16`) recently played tracks. */
export const listRecentlyPlayed = (limit = 16) =>
  invoke<TrackRecord[]>("list_recently_played", { limit });

/** IPC `get_track_chapters`: loads chapter markers for `trackId`. */
export const getTrackChapters = (trackId: number) =>
  invoke<ChapterRecord[]>("get_track_chapters", { trackId });

/** IPC `search_library`: runs grouped full-library search across artists, albums, songs, and audiobooks. */
export const searchLibrary = (query: string) =>
  invoke<GroupedSearchResults>("search_library", { query });

/** IPC `get_audiobook_progress`: fetches saved resume progress for an audiobook, or `null`. */
export const getAudiobookProgress = (trackId: number) =>
  invoke<AudiobookProgress | null>("get_audiobook_progress", { trackId });

/** IPC `save_audiobook_progress`: persists resume position (`ms`), chapter index, and playback speed. */
export const saveAudiobookProgress = (
  trackId: number,
  positionMs: number,
  chapterIndex: number,
  playbackSpeed: number
) =>
  invoke<AudiobookProgress>("save_audiobook_progress", {
    trackId,
    positionMs,
    chapterIndex,
    playbackSpeed,
  });

/** IPC `list_recent_audiobooks`: returns up to `limit` (default `10`) audiobooks with progress. */
export const listRecentAudiobooks = (limit = 10) =>
  invoke<RecentAudiobook[]>("list_recent_audiobooks", { limit });

/** IPC `add_bookmark`: creates a bookmark at `positionMs` (`ms`) with a note on `trackId`. */
export const addBookmark = (
  trackId: number,
  positionMs: number,
  note: string
) => invoke<BookmarkRecord>("add_bookmark", { trackId, positionMs, note });

/** IPC `list_bookmarks`: lists bookmarks belonging to `trackId`. */
export const listBookmarks = (trackId: number) =>
  invoke<BookmarkRecord[]>("list_bookmarks", { trackId });

/** IPC `delete_bookmark`: removes a bookmark by ID. */
export const deleteBookmark = (bookmarkId: number) =>
  invoke<void>("delete_bookmark", { bookmarkId });

/** IPC `toggle_favorite`: toggles liked status for `trackId` and returns the new boolean state. */
export const toggleFavorite = (trackId: number) =>
  invoke<boolean>("toggle_favorite", { trackId });

/** IPC `list_favorite_track_ids`: returns IDs of all liked tracks. */
export const listFavoriteTrackIds = () =>
  invoke<number[]>("list_favorite_track_ids");

/** IPC `list_favorite_tracks`: returns full `TrackRecord` entries for all liked tracks. */
export const listFavoriteTracks = () =>
  invoke<TrackRecord[]>("list_favorite_tracks");

/** IPC `create_user_playlist`: creates a new user playlist and returns its summary. */
export const createUserPlaylist = (name: string, description = "") =>
  invoke<UserPlaylistSummary>("create_user_playlist", { name, description });

/** IPC `rename_user_playlist`: renames a user playlist and returns the updated summary. */
export const renameUserPlaylist = (playlistId: number, name: string) =>
  invoke<UserPlaylistSummary>("rename_user_playlist", { playlistId, name });

/** IPC `delete_user_playlist`: deletes a user playlist by ID. */
export const deleteUserPlaylist = (playlistId: number) =>
  invoke<void>("delete_user_playlist", { playlistId });

/** IPC `set_user_playlist_custom_art`: stores custom JPEG bytes (`number[]`) or clears art when `null`. */
export const setUserPlaylistCustomArt = (
  playlistId: number,
  imageBytes: number[] | null
) =>
  invoke<UserPlaylistSummary>("set_user_playlist_custom_art", {
    playlistId,
    imageBytes,
  });

/** IPC `list_user_playlists`: lists all user-created playlists. */
export const listUserPlaylists = () =>
  invoke<UserPlaylistSummary[]>("list_user_playlists");

/** IPC `get_user_playlist_tracks`: returns ordered tracks belonging to `playlistId`. */
export const getUserPlaylistTracks = (playlistId: number) =>
  invoke<TrackRecord[]>("get_user_playlist_tracks", { playlistId });

/** IPC `add_track_to_playlist`: appends `trackId` to `playlistId`; returns `false` if already present. */
export const addTrackToPlaylist = (playlistId: number, trackId: number) =>
  invoke<boolean>("add_track_to_playlist", { playlistId, trackId });

/** IPC `remove_track_from_playlist`: removes `trackId` from `playlistId`. */
export const removeTrackFromPlaylist = (playlistId: number, trackId: number) =>
  invoke<void>("remove_track_from_playlist", { playlistId, trackId });

/** IPC `reorder_playlist_track`: moves a track from `fromIndex` to `toIndex` inside `playlistId`. */
export const reorderPlaylistTrack = (
  playlistId: number,
  fromIndex: number,
  toIndex: number
) =>
  invoke<void>("reorder_playlist_track", { playlistId, fromIndex, toIndex });

/** Subscribes to `marcy://scan-progress` events emitted during folder/MediaStore indexing. */
export const onScanProgress = (
  cb: (event: ScanProgressEvent) => void
): Promise<UnlistenFn> =>
  listen<ScanProgressEvent>("marcy://scan-progress", (e) => cb(e.payload));

/** Subscribes to `marcy://library-updated` invalidation events. */
export const onLibraryUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen<void>("marcy://library-updated", () => cb());
