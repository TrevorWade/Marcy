import type { FolderRecord, TrackRecord } from "../api/library";

export interface FolderPlaylist {
  folder: FolderRecord;
  tracks: TrackRecord[];
  totalDurationMs: number;
  artHashes: string[];
  customArtHash: string | null;
}

/**
 * Derives automatic Spotify-style Playlists from each imported Music folder
 * ("Chill", "Everything Burrito", etc.), leaving Songs, Albums, and Artists untouched.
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
