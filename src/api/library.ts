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
  durationMs: number;
  artHash: string | null;
  mtime: number;
  sizeBytes: number;
  lrcUri: string | null;
  chapterCount: number;
}

export interface ChapterRecord {
  id: number;
  trackId: number;
  index: number;
  title: string;
  startMs: number;
  endMs: number;
}

export interface AudiobookProgress {
  trackId: number;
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
  totalDurationMs: number;
  artHash: string | null;
}

export interface UserPlaylistSummary {
  id: number;
  name: string;
  description: string;
  customArtHash: string | null;
  trackCount: number;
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
  elapsedMs: number;
}

export interface ScanSummary {
  folderId: number;
  scannedFiles: number;
  skippedUnchanged: number;
  removedFiles: number;
  chaptersExtracted: number;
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

export function artUrl(artHash: string | null | undefined): string | null {
  if (!artHash) return null;
  return `http://marcy-art.localhost/${artHash}.jpg`;
}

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

export const setFolderKind = (folderId: number, kind: FolderKind) =>
  invoke<FolderRecord>("set_folder_kind", { folderId, kind });

export const setFolderCustomArt = (
  folderId: number,
  imageBytes: number[] | null
) => invoke<FolderRecord>("set_folder_custom_art", { folderId, imageBytes });

export const scanFolderById = (folderId: number) =>
  invoke<ScanSummary>("scan_folder_cmd", { folderId });

export const scanAllFolders = () => invoke<ScanSummary[]>("scan_all_folders");

export const importMediaStoreToLibrary = () =>
  invoke<ScanSummary>("import_mediastore_to_library");

export const listFolders = () => invoke<FolderRecord[]>("list_folders");

export const removeFolder = (folderId: number) =>
  invoke<void>("remove_folder", { folderId });

export const getLibraryTracks = (mediaType?: MediaType | null) =>
  invoke<TrackRecord[]>("get_library_tracks", {
    mediaType: mediaType ?? null,
  });

export const getLibraryArtists = () =>
  invoke<ArtistSummary[]>("get_library_artists");

export const getLibraryAlbums = () =>
  invoke<AlbumSummary[]>("get_library_albums");

export const listRecentlyPlayed = (limit = 16) =>
  invoke<TrackRecord[]>("list_recently_played", { limit });

export const getTrackChapters = (trackId: number) =>
  invoke<ChapterRecord[]>("get_track_chapters", { trackId });

export const searchLibrary = (query: string) =>
  invoke<GroupedSearchResults>("search_library", { query });

export const getAudiobookProgress = (trackId: number) =>
  invoke<AudiobookProgress | null>("get_audiobook_progress", { trackId });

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

export const listRecentAudiobooks = (limit = 10) =>
  invoke<RecentAudiobook[]>("list_recent_audiobooks", { limit });

export const addBookmark = (
  trackId: number,
  positionMs: number,
  note: string
) => invoke<BookmarkRecord>("add_bookmark", { trackId, positionMs, note });

export const listBookmarks = (trackId: number) =>
  invoke<BookmarkRecord[]>("list_bookmarks", { trackId });

export const deleteBookmark = (bookmarkId: number) =>
  invoke<void>("delete_bookmark", { bookmarkId });

export const toggleFavorite = (trackId: number) =>
  invoke<boolean>("toggle_favorite", { trackId });

export const listFavoriteTrackIds = () =>
  invoke<number[]>("list_favorite_track_ids");

export const listFavoriteTracks = () =>
  invoke<TrackRecord[]>("list_favorite_tracks");

export const createUserPlaylist = (name: string, description = "") =>
  invoke<UserPlaylistSummary>("create_user_playlist", { name, description });

export const renameUserPlaylist = (playlistId: number, name: string) =>
  invoke<UserPlaylistSummary>("rename_user_playlist", { playlistId, name });

export const deleteUserPlaylist = (playlistId: number) =>
  invoke<void>("delete_user_playlist", { playlistId });

export const setUserPlaylistCustomArt = (
  playlistId: number,
  imageBytes: number[] | null
) =>
  invoke<UserPlaylistSummary>("set_user_playlist_custom_art", {
    playlistId,
    imageBytes,
  });

export const listUserPlaylists = () =>
  invoke<UserPlaylistSummary[]>("list_user_playlists");

export const getUserPlaylistTracks = (playlistId: number) =>
  invoke<TrackRecord[]>("get_user_playlist_tracks", { playlistId });

export const addTrackToPlaylist = (playlistId: number, trackId: number) =>
  invoke<boolean>("add_track_to_playlist", { playlistId, trackId });

export const removeTrackFromPlaylist = (playlistId: number, trackId: number) =>
  invoke<void>("remove_track_from_playlist", { playlistId, trackId });

export const reorderPlaylistTrack = (
  playlistId: number,
  fromIndex: number,
  toIndex: number
) =>
  invoke<void>("reorder_playlist_track", { playlistId, fromIndex, toIndex });

export const onScanProgress = (
  cb: (event: ScanProgressEvent) => void
): Promise<UnlistenFn> =>
  listen<ScanProgressEvent>("marcy://scan-progress", (e) => cb(e.payload));

export const onLibraryUpdated = (cb: () => void): Promise<UnlistenFn> =>
  listen<void>("marcy://library-updated", () => cb());
