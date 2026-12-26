/**
 * @file TrackActionMenu.tsx
 *
 * Shared bottom-sheet (mobile) / centered modal (desktop) context menu for a
 * single track or audiobook, triggered via `openTrackActionMenu()` from lists,
 * `DesktopPlayerBar`, and full-screen player views.
 *
 * Context rules:
 * - Music (`mediaType !== "audiobook"`): shows Play Next, Add to Queue,
 *   inline Add to Playlist (with create-and-add), Go to Artist, Go to Album
 *   (when matched), and View Lyrics (only when `isCurrent`).
 * - Inside a user playlist (`userPlaylistId !== undefined`, music only):
 *   additionally exposes `Remove from this Playlist`.
 * - Audiobook (`mediaType === "audiobook"`): hides music queue/playlist/lyrics
 *   navigation actions and exposes `Chapters & Bookmarks` instead.
 * - Liked Songs toggle and expandable `Track Details` appear for all items.
 *
 * Cross-layer connections:
 * - Mutating playlists via `addTrackToUserPlaylist` / `removeTrackFromUserPlaylist`
 *   increments `playlistMutationSeq` in `useMarcyStore` (when an addition
 *   succeeds, or on removal). `UserPlaylistView` watches `playlistMutationSeq`
 *   to re-fetch playlist tracks after edits made from this shared menu.
 * - Uses `useDialogFocusTrap(true, dialogRef, closeTrackActionMenu)` for Tab
 *   cycling, Escape dismissal, and restoring prior focus when closed.
 *
 * Critical invariants:
 * - Keyed on `${ctx.track.id}:${ctx.userPlaylistId ?? ""}` so opening the menu
 *   for a different track or playlist context resets all local accordion/input
 *   state automatically.
 * - Mounted at `z-[75]` — above standard drawers (`z-[60]`) and import/car
 *   overlays (`z-[70]`–`z-[72]`), below `SleepTimerModal` (`z-[76]`) and
 *   `ToastBanner` (`z-[80]`).
 */

import { useRef, useState } from "react";
import {
  ArrowLeftRight,
  BookOpen,
  ChevronRight,
  Disc3,
  Heart,
  Info,
  ListEnd,
  ListPlus,
  Mic2,
  Plus,
  Trash2,
  User,
  X,
} from "lucide-react";
import type { TrackRecord } from "../../api/library";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { formatTime } from "../../utils/format";
import { TrackArtwork } from "./TrackArtwork";

/** Formats a byte count as `"—"` (empty), KB (rounded), or MB (1 decimal). */
function formatBytes(bytes: number): string {
  if (bytes <= 0) return "—";
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

/**
 * Root wrapper for the shared track context menu. Returns `null` when
 * `actionMenuContext` is closed; otherwise mounts a keyed inner dialog so
 * local UI state resets cleanly per track/playlist combination.
 */
export function TrackActionMenu() {
  const ctx = useMarcyStore((s) => s.actionMenuContext);
  if (!ctx) return null;
  return (
    <TrackActionMenuContent
      key={`${ctx.track.id}:${ctx.userPlaylistId ?? ""}`}
      track={ctx.track}
      userPlaylistId={ctx.userPlaylistId}
    />
  );
}

/**
 * Inner dialog body mounted only while the menu is open, allowing
 * `useDialogFocusTrap` to stay active for its entire lifetime.
 */
function TrackActionMenuContent({
  track,
  userPlaylistId,
}: {
  track: TrackRecord;
  /** Defined only when invoked from inside a user-created playlist view. */
  userPlaylistId?: number;
}) {
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  const userPlaylists = useMarcyStore((s) => s.userPlaylists);
  const albums = useMarcyStore((s) => s.albums);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );

  const closeTrackActionMenu = useMarcyStore((s) => s.closeTrackActionMenu);
  const toggleFavorite = useMarcyStore((s) => s.toggleFavorite);
  const enqueueNext = useMarcyStore((s) => s.enqueueNext);
  const enqueueEnd = useMarcyStore((s) => s.enqueueEnd);
  const addTrackToUserPlaylist = useMarcyStore(
    (s) => s.addTrackToUserPlaylist
  );
  const removeTrackFromUserPlaylist = useMarcyStore(
    (s) => s.removeTrackFromUserPlaylist
  );
  const createUserPlaylist = useMarcyStore((s) => s.createUserPlaylist);
  const openArtist = useMarcyStore((s) => s.openArtist);
  const openAlbum = useMarcyStore((s) => s.openAlbum);
  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);
  const setTrackMediaType = useMarcyStore((s) => s.setTrackMediaType);
  const setLyricsOpen = useMarcyStore((s) => s.setLyricsOpen);
  const setNowPlayingOpen = useMarcyStore((s) => s.setNowPlayingOpen);

  const [showPlaylists, setShowPlaylists] = useState(false);
  const [newPlName, setNewPlName] = useState("");
  const [creatingPl, setCreatingPl] = useState(false);
  const [showDetails, setShowDetails] = useState(false);

  // Traps Tab/Shift+Tab inside the dialog stack entry, closes on Escape, and
  // restores focus to the trigger element when unmounted.
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, closeTrackActionMenu);

  const isLiked = Boolean(favoriteTrackIds[track.id]);
  const isBook = track.mediaType === "audiobook";
  // Prefer an exact (album, albumArtist) match for compilation disambiguation,
  // falling back to album-name-only if tags differ.
  const matchingAlbum = !isBook
    ? albums.find(
        (a) => a.album === track.album && a.albumArtist === track.albumArtist
      ) ?? albums.find((a) => a.album === track.album)
    : undefined;
  const isCurrent = currentUri === track.uri;

  /**
   * Creates a new user playlist from `newPlName`, adds the current track to it
   * (incrementing `playlistMutationSeq` in `useMarcyStore`), and closes the menu
   * only if the add succeeds.
   */
  const handleCreateAndAdd = async () => {
    const clean = newPlName.trim();
    if (!clean || creatingPl) return;
    setCreatingPl(true);
    try {
      const created = await createUserPlaylist(clean);
      if (created) {
        const added = await addTrackToUserPlaylist(
          created.id,
          track.id,
          created.name
        );
        if (added) {
          setNewPlName("");
          closeTrackActionMenu();
        }
      }
    } finally {
      setCreatingPl(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-[75] flex items-end justify-center bg-black/75 backdrop-blur-sm md:items-center md:p-6"
      onClick={closeTrackActionMenu}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={`Actions for ${track.title}`}
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-md overflow-hidden rounded-t-3xl border border-[#2A1619] bg-[#0B0708] pb-safe text-white shadow-2xl md:rounded-3xl md:pb-0"
      >
        <div className="mx-auto mt-2.5 h-1 w-10 rounded-full bg-white/20 md:hidden" />

        {/* Track Header */}
        <div className="flex items-center gap-3 border-b border-[#2A1619] px-4 py-3.5">
          <TrackArtwork
            artHash={track.artHash}
            mediaType={track.mediaType}
            className="h-12 w-12 shrink-0"
            rounded="lg"
          />
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-bold text-white">
              {track.title}
            </div>
            <div className="truncate text-xs text-[#A1A1AA]">
              {track.artist || "Unknown Artist"}
              {track.album ? ` · ${track.album}` : ""}
            </div>
          </div>
          <button
            type="button"
            onClick={closeTrackActionMenu}
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
            aria-label="Close menu"
          >
            <X size={19} />
          </button>
        </div>

        {/* Actions */}
        <div className="max-h-[65vh] overflow-y-auto px-2 py-2 marcy-scroll">
          <button
            type="button"
            onClick={() => {
              void toggleFavorite(track.id);
              closeTrackActionMenu();
            }}
            className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
          >
            <Heart
              size={18}
              className={isLiked ? "fill-[#EF4444] text-[#EF4444]" : "text-[#A1A1AA]"}
            />
            <span>{isLiked ? "Remove from Liked Songs" : "Save to Liked Songs"}</span>
          </button>

          {!isBook && (
            <>
              <button
                type="button"
                onClick={() => {
                  void enqueueNext(track);
                  closeTrackActionMenu();
                }}
                className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
              >
                <ListPlus size={18} className="text-[#A1A1AA]" />
                <span>Play Next</span>
              </button>

              <button
                type="button"
                onClick={() => {
                  void enqueueEnd(track);
                  closeTrackActionMenu();
                }}
                className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
              >
                <ListEnd size={18} className="text-[#A1A1AA]" />
                <span>Add to Queue</span>
              </button>

              <button
                type="button"
                onClick={() => setShowPlaylists((v) => !v)}
                className="flex min-h-[48px] w-full items-center justify-between gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
                aria-expanded={showPlaylists}
              >
                <span className="flex items-center gap-3">
                  <Plus size={18} className="text-[#EF4444]" />
                  <span>Add to Playlist</span>
                </span>
                <ChevronRight
                  size={16}
                  className={`text-[#A1A1AA] transition-transform ${
                    showPlaylists ? "rotate-90" : ""
                  }`}
                />
              </button>

              {showPlaylists && (
                <div className="mx-2 mb-2 space-y-1.5 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-2.5">
                  <div className="flex gap-1.5">
                    <input
                      type="text"
                      value={newPlName}
                      onChange={(e) => setNewPlName(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") void handleCreateAndAdd();
                      }}
                      placeholder="New playlist name..."
                      aria-label="New playlist name"
                      className="min-h-[40px] flex-1 rounded-lg border border-[#2A1619] bg-[#161012] px-2.5 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
                    />
                    <button
                      type="button"
                      disabled={!newPlName.trim() || creatingPl}
                      onClick={() => void handleCreateAndAdd()}
                      className="min-h-[40px] rounded-lg bg-[#B91C1C] px-3 text-xs font-bold text-white hover:bg-[#991B1B] disabled:opacity-40"
                    >
                      Create
                    </button>
                  </div>

                  {userPlaylists.length === 0 ? (
                    <div className="px-1 py-1.5 text-[11px] text-[#A1A1AA]">
                      Create your first playlist above to save this song.
                    </div>
                  ) : (
                    userPlaylists.map((pl) => (
                      <button
                        key={pl.id}
                        type="button"
                        onClick={() => {
                          void addTrackToUserPlaylist(pl.id, track.id, pl.name);
                          closeTrackActionMenu();
                        }}
                        className="flex min-h-[42px] w-full items-center justify-between gap-2 rounded-lg px-2.5 text-left text-xs font-semibold text-white transition hover:bg-[#1A1214]"
                      >
                        <span className="truncate">{pl.name}</span>
                        <span className="shrink-0 text-[11px] text-[#A1A1AA]">
                          {pl.trackCount}
                        </span>
                      </button>
                    ))
                  )}
                </div>
              )}

              {/* Only exposed when opened inside a user playlist; removal increments playlistMutationSeq so UserPlaylistView refreshes */}
              {userPlaylistId !== undefined && (
                <button
                  type="button"
                  onClick={() => {
                    void removeTrackFromUserPlaylist(userPlaylistId, track.id);
                    closeTrackActionMenu();
                  }}
                  className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-danger-soft transition hover:bg-[#1F0C0E]"
                >
                  <Trash2 size={18} />
                  <span>Remove from this Playlist</span>
                </button>
              )}

              {track.artist && (
                <button
                  type="button"
                  onClick={() => {
                    setNowPlayingOpen(false);
                    openArtist(track.artist);
                    closeTrackActionMenu();
                  }}
                  className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
                >
                  <User size={18} className="text-[#A1A1AA]" />
                  <span className="truncate">Go to Artist</span>
                </button>
              )}

              {matchingAlbum && (
                <button
                  type="button"
                  onClick={() => {
                    setNowPlayingOpen(false);
                    openAlbum(matchingAlbum);
                    closeTrackActionMenu();
                  }}
                  className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
                >
                  <Disc3 size={18} className="text-[#A1A1AA]" />
                  <span className="truncate">Go to Album</span>
                </button>
              )}

              {isCurrent && (
                <button
                  type="button"
                  onClick={() => {
                    closeTrackActionMenu();
                    setLyricsOpen(true);
                  }}
                  className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
                >
                  <Mic2 size={18} className="text-[#A1A1AA]" />
                  <span>View Lyrics</span>
                </button>
              )}
            </>
          )}

          {isBook && (
            <button
              type="button"
              onClick={() => {
                closeTrackActionMenu();
                openChaptersForTrack(track);
              }}
              className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
            >
              <BookOpen size={18} className="text-[#A1A1AA]" />
              <span>Chapters & Bookmarks</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              void setTrackMediaType(track.id, isBook ? "music" : "audiobook");
              closeTrackActionMenu();
            }}
            className="flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
          >
            <ArrowLeftRight size={18} className="text-[#A1A1AA]" />
            <span>{isBook ? "Move to Music" : "Move to Audiobooks"}</span>
          </button>

          <button
            type="button"
            onClick={() => setShowDetails((v) => !v)}
            className="flex min-h-[48px] w-full items-center justify-between gap-3 rounded-xl px-3 text-left text-sm font-medium text-white transition hover:bg-[#161012]"
            aria-expanded={showDetails}
          >
            <span className="flex items-center gap-3">
              <Info size={18} className="text-[#A1A1AA]" />
              <span>Track Details</span>
            </span>
            <ChevronRight
              size={16}
              className={`text-[#A1A1AA] transition-transform ${
                showDetails ? "rotate-90" : ""
              }`}
            />
          </button>

          {showDetails && (
            <div className="mx-2 mb-2 space-y-1.5 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-xs text-[#A1A1AA]">
              <div>
                <span className="font-semibold text-white">File: </span>
                <span className="break-all">{track.fileName}</span>
              </div>
              <div>
                <span className="font-semibold text-white">Duration: </span>
                <span className="tabular-nums">{formatTime(track.durationMs)}</span>
              </div>
              <div>
                <span className="font-semibold text-white">Size: </span>
                <span className="tabular-nums">{formatBytes(track.sizeBytes)}</span>
              </div>
              <div>
                <span className="font-semibold text-white">Type: </span>
                <span className="capitalize">{track.mediaType}</span>
              </div>
              {track.series !== null && track.series.trim() !== "" && (
                <div>
                  <span className="font-semibold text-white">Series: </span>
                  <span>{track.series}</span>
                </div>
              )}
              {track.seriesIndex !== null && (
                <div>
                  <span className="font-semibold text-white">Book: </span>
                  <span className="tabular-nums">#{track.seriesIndex}</span>
                </div>
              )}
              <div className="break-all">
                <span className="font-semibold text-white">Location: </span>
                <span>{track.uri}</span>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
