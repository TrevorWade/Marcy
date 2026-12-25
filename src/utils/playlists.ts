/**
 * @file playlists.ts
 * Pure client-side helper that derives automatic folder-backed playlists from imported
 * music folders.
 *
 * Consumers: Library and Home playlist views that render music folders as playlists alongside
 * user-created playlists (`UserPlaylistSummary`).
 */
import type { FolderRecord, TrackRecord } from "../api/library";

/** Synthesized playlist view model backed by a single `kind === "music"` library folder. */
export interface FolderPlaylist {
  folder: FolderRecord;
  /** Tracks belonging to `folder` filtered to `mediaType === "music"`. */
  tracks: TrackRecord[];
  /** Sum of track durations in milliseconds (`ms`). */
  totalDurationMs: number;
  /** Up to 4 deduplicated cover-art hashes used to build a 2x2 mosaic when no custom art is set. */
  artHashes: string[];
  /** User-uploaded custom cover art hash from the folder record, or `null` to show the mosaic. */
  customArtHash: string | null;
}

/**
 * Derives automatic Spotify-style Playlists from each imported Music folder
 * ("Chill", "Everything Burrito", etc.), leaving Songs, Albums, and Artists untouched.
 *
 * Non-music folders (`kind !== "music"`) and audiobook tracks are excluded.
 */
export function deriveFolderPlaylists(
  folders: FolderRecord[],
  tracks: TrackRecord[]
): FolderPlaylist[] {
  const byFolder = new Map<number, TrackRecord[]>();
  for (const track of tracks) {
    if (track.mediaType !== "music") continue;
    const list = byFolder.get(track.folderId);
    if (list) {
      list.push(track);
    } else {
      byFolder.set(track.folderId, [track]);
    }
  }

  return folders
    .filter((f) => f.kind === "music")
    .map((folder) => {
      const folderTracks = byFolder.get(folder.id) ?? [];
      let totalDurationMs = 0;
      const seenHashes = new Set<string>();
      const artHashes: string[] = [];

      for (const track of folderTracks) {
        totalDurationMs += track.durationMs;
        if (
          track.artHash &&
          artHashes.length < 4 &&
          !seenHashes.has(track.artHash)
        ) {
          seenHashes.add(track.artHash);
          artHashes.push(track.artHash);
        }
      }

      return {
        folder,
        tracks: folderTracks,
        totalDurationMs,
        artHashes,
        customArtHash: folder.customArtHash ?? null,
      };
    });
}
