/**
 * @file UserPlaylistView.tsx
 * @description Full-screen drill-down for editable user-created playlists.
 * Supports playback/shuffle, custom cover art upload/reset, inline rename,
 * two-step delete confirmation, track removal, and `@dnd-kit` drag-and-drop
 * track reordering persisted to SQLite.
 *
 * Cross-layer connections:
 * - Fetches ordered playlist tracks via `getUserPlaylistTracks(playlist.id)`
 *   from `src/api/library.ts`.
 * - Dispatches mutations (`renameUserPlaylist`, `deleteUserPlaylist`,
 *   `setUserPlaylistCover`, `removeTrackFromUserPlaylist`,
 *   `reorderUserPlaylistTrack`, `toggleFavorite`) through `useMarcyStore`.
 * - Passes `playlist.id` to `openTrackActionMenu(track, playlist.id)` so
 *   external menu actions can target this playlist; those add/remove mutations
 *   increment `playlistMutationSeq` to trigger a silent background re-fetch.
 *
 * Critical invariants:
 * - Sortable item IDs use the `pl-t-${track.id}` prefix consistently across
 *   `useSortable`, `SortableContext.items`, and `handleDragEnd`.
 * - Both `handleRemoveTrack` and `handleDragEnd` apply optimistic local state
 *   updates and roll back to the pre-mutation snapshot if the store returns
 *   `false` (IPC/SQLite persistence failure).
 * - All async `getUserPlaylistTracks` effects guard state writes with a
 *   per-effect `cancelled` flag to prevent stale responses from overwriting
 *   newer playlist selections or unmounted state.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import {
  DndContext,
  type DragEndEvent,
  KeyboardSensor,
  PointerSensor,
  TouchSensor,
  closestCenter,
  useSensor,
  useSensors,
} from "@dnd-kit/core";
import {
  SortableContext,
  sortableKeyboardCoordinates,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  ArrowLeft,
  Camera,
  Check,
  GripVertical,
  Heart,
  MoreHorizontal,
  Pencil,
  Play,
  RotateCcw,
  Shuffle,
  Trash2,
  X,
} from "lucide-react";
import type { TrackRecord, UserPlaylistSummary } from "../../api/library";
import { getUserPlaylistTracks } from "../../api/library";
import { useMarcyStore } from "../../store/useMarcyStore";
import { pluralize } from "../../utils/chapters";
import { formatLongDuration, formatTime } from "../../utils/format";
import { prepareSquareCoverJpeg } from "../../utils/image";
import { PlaylistCoverGrid } from "../common/PlaylistCoverGrid";
import { TrackArtwork } from "../common/TrackArtwork";

/**
 * Draggable row inside `UserPlaylistView`.
 *
 * Attaches `@dnd-kit` `attributes`/`listeners` strictly to the right-hand
 * `GripVertical` handle (with `touch-none`) so tapping row controls or
 * scrolling on touch devices does not accidentally initiate a drag.
 */
function SortablePlaylistTrackRow({
  track,
  index,
  isCurrent,
  isLiked,
  onPlay,
  onToggleLike,
  onOpenMenu,
  onRemove,
}: {
  track: TrackRecord;
  index: number;
  isCurrent: boolean;
  isLiked: boolean;
  onPlay: (idx: number) => void;
  onToggleLike: (trackId: number) => void;
  onOpenMenu: (track: TrackRecord) => void;
  onRemove: (trackId: number) => void;
}) {
  const {
    attributes,
    listeners,
    setNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id: `pl-t-${track.id}` });

  return (
    <div
      ref={setNodeRef}
      style={{
        transform: CSS.Transform.toString(transform),
        transition,
      }}
      className={`flex min-h-[62px] items-center gap-2 rounded-xl border px-2 py-1.5 transition ${
        isDragging
          ? "z-20 scale-[1.01] border-[#EF4444] bg-[#241317] shadow-2xl"
          : "border-[#2A1619]/60 bg-[#110C0D] hover:bg-[#161012]"
      }`}
    >
      <button
        type="button"
        onClick={() => onPlay(index)}
        className="flex min-w-0 flex-1 items-center gap-3 text-left"
      >
        <TrackArtwork
          artHash={track.artHash}
          mediaType={track.mediaType}
          className="h-11 w-11 shrink-0"
          rounded="lg"
          isPlaying={isCurrent}
        />
        <div className="min-w-0 flex-1">
          <div
            className={`truncate text-sm font-semibold ${
              isCurrent ? "text-[#F87171]" : "text-white"
            }`}
          >
            {track.title}
          </div>
          <div className="truncate text-xs text-[#A1A1AA]">
            {track.artist || "Unknown Artist"} · {formatTime(track.durationMs)}
          </div>
        </div>
      </button>

      <button
        type="button"
        onClick={() => onToggleLike(track.id)}
        className={`flex h-10 w-10 shrink-0 items-center justify-center rounded-full transition hover:bg-white/10 ${
          isLiked ? "text-[#EF4444]" : "text-[#A1A1AA] hover:text-white"
        }`}
        aria-label={
          isLiked
            ? `Remove ${track.title} from Liked Songs`
            : `Add ${track.title} to Liked Songs`
        }
        aria-pressed={isLiked}
      >
        <Heart size={16} className={isLiked ? "fill-[#EF4444]" : ""} />
      </button>

      <button
        type="button"
        onClick={() => onOpenMenu(track)}
        className="flex h-11 w-11 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
        aria-label={`More options for ${track.title}`}
        title="More options"
      >
        <MoreHorizontal size={16} />
      </button>

      <button
        type="button"
        onClick={() => onRemove(track.id)}
        className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-danger-soft"
        aria-label={`Remove ${track.title} from playlist`}
        title="Remove from playlist"
      >
        <Trash2 size={15} />
      </button>

      <button
        type="button"
        {...attributes}
        {...listeners}
        className="flex h-11 w-10 shrink-0 cursor-grab items-center justify-center rounded-lg text-[#A1A1AA] touch-none active:cursor-grabbing hover:text-white"
        aria-label={`Drag to reorder ${track.title}`}
      >
        <GripVertical size={17} />
      </button>
    </div>
  );
}

/**
 * Detail view for a single user-created playlist.
 *
 * Maintains a local copy of ordered `TrackRecord[]` fetched from SQLite so
 * optimistic removals and drag reorders update immediately before IPC settles.
 */
export function UserPlaylistView({
  playlist,
}: {
  playlist: UserPlaylistSummary;
}) {
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  const playlistMutationSeq = useMarcyStore((s) => s.playlistMutationSeq);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );
  const clearDrilldown = useMarcyStore((s) => s.clearDrilldown);
  const playContext = useMarcyStore((s) => s.playContext);
  const shuffleContext = useMarcyStore((s) => s.shuffleContext);
  const toggleFavorite = useMarcyStore((s) => s.toggleFavorite);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);
  const renameUserPlaylist = useMarcyStore((s) => s.renameUserPlaylist);
  const deleteUserPlaylist = useMarcyStore((s) => s.deleteUserPlaylist);
  const setUserPlaylistCover = useMarcyStore((s) => s.setUserPlaylistCover);
  const removeTrackFromUserPlaylist = useMarcyStore(
    (s) => s.removeTrackFromUserPlaylist
  );
  const reorderUserPlaylistTrack = useMarcyStore(
    (s) => s.reorderUserPlaylistTrack
  );
  const setError = useMarcyStore((s) => s.setError);

  const [tracks, setTracks] = useState<TrackRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [editingName, setEditingName] = useState(false);
  const [draftName, setDraftName] = useState(playlist.name);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [updatingCover, setUpdatingCover] = useState(false);
  const coverInputRef = useRef<HTMLInputElement | null>(null);

  // Activation constraints separate intentional drags from taps and scrolling:
  // pointer requires 6 px movement; touch requires a 90 ms press within 6 px.
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, {
      activationConstraint: { delay: 90, tolerance: 6 },
    }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates })
  );

  // Load ordered playlist tracks whenever `playlist.id` changes and reset
  // transient edit/delete UI flags. `cancelled` discards stale IPC responses
  // if the user switches playlists before the previous query resolves.
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setEditingName(false);
    setConfirmDelete(false);
    getUserPlaylistTracks(playlist.id)
      .then((rows) => {
        if (!cancelled) setTracks(rows);
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [playlist.id, setError]);

  // Keep the rename input synced with store updates while not actively editing.
  useEffect(() => {
    if (!editingName) {
      setDraftName(playlist.name);
    }
  }, [playlist.name, editingName]);

  // Silently re-sync track list after external mutations (e.g. TrackActionMenu
  // add/remove). `useMarcyStore` increments `playlistMutationSeq` on successful
  // add/remove (not on reorder). Skip initial 0 and discard stale fetches via
  // `cancelled`; background failures are intentionally non-fatal.
  useEffect(() => {
    if (playlistMutationSeq === 0) return;
    let cancelled = false;
    getUserPlaylistTracks(playlist.id)
      .then((rows) => {
        if (!cancelled) setTracks(rows);
      })
      .catch(() => {
        // non-fatal background sync
      });
    return () => {
      cancelled = true;
    };
  }, [playlist.id, playlistMutationSeq]);

  const totalDurMs = useMemo(
    () => tracks.reduce((sum, t) => sum + t.durationMs, 0),
    [tracks]
  );

  /**
   * Trims and persists the edited playlist name. Cancels silently if empty or
   * unchanged; stays in edit mode if `renameUserPlaylist` returns `false`.
   */
  const handleRenameSubmit = async () => {
    const clean = draftName.trim();
    if (!clean || clean === playlist.name) {
      setDraftName(playlist.name);
      setEditingName(false);
      return;
    }
    const ok = await renameUserPlaylist(playlist.id, clean);
    if (ok) {
      setEditingName(false);
    }
  };

  /**
   * Optimistically removes a track from local state and persists via
   * `removeTrackFromUserPlaylist`, rolling back to `prev` if persistence fails.
   */
  const handleRemoveTrack = async (trackId: number) => {
    const prev = tracks;
    setTracks((cur) => cur.filter((t) => t.id !== trackId));
    const ok = await removeTrackFromUserPlaylist(playlist.id, trackId);
    if (!ok) {
      setTracks(prev);
    }
  };

  /**
   * Handles `@dnd-kit` drop events by translating `pl-t-${track.id}` IDs to
   * list indices, optimistically splicing local state, and persisting the move
   * to SQLite via `reorderUserPlaylistTrack`. Rolls back to `prev` on failure.
   */
  const handleDragEnd = async (event: DragEndEvent) => {
    const { active, over } = event;
    if (!over || active.id === over.id) return;
    const fromIdx = tracks.findIndex((t) => `pl-t-${t.id}` === active.id);
    const toIdx = tracks.findIndex((t) => `pl-t-${t.id}` === over.id);
    if (fromIdx < 0 || toIdx < 0 || fromIdx === toIdx) return;

    const prev = tracks;
    const next = [...tracks];
    const [moved] = next.splice(fromIdx, 1);
    next.splice(toIdx, 0, moved);
    setTracks(next);
    const ok = await reorderUserPlaylistTrack(playlist.id, fromIdx, toIdx);
    if (!ok) {
      setTracks(prev);
    }
  };

  return (
    <div className="relative min-h-0 flex-1 overflow-y-auto bg-black marcy-scroll">
      <div className="sticky top-0 z-10 flex items-center gap-2 bg-[#1D070B]/90 px-3 py-2 backdrop-blur-md">
        <button
          type="button"
          onClick={clearDrilldown}
          className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-white transition hover:bg-white/10"
          aria-label="Back"
        >
          <ArrowLeft size={20} />
        </button>
        <span className="truncate text-sm font-semibold text-white/90">
          {playlist.name}
        </span>
      </div>

      <div className="bg-gradient-to-b from-[#2E0B11] via-[#120608] to-black px-5 pt-2 pb-5 md:px-8">
        <input
          ref={coverInputRef}
          type="file"
          accept="image/*"
          className="hidden"
          onChange={async (e) => {
            const file = e.target.files?.[0];
            // Reset input value so re-selecting the same file still fires onChange.
            e.target.value = "";
            if (!file) return;
            setUpdatingCover(true);
            try {
              // Center-crops to 512x512 JPEG bytes (falls back to raw file bytes).
              const bytes = await prepareSquareCoverJpeg(file, 512);
              await setUserPlaylistCover(playlist.id, bytes);
            } catch (err) {
              setError(err instanceof Error ? err.message : String(err));
            } finally {
              setUpdatingCover(false);
            }
          }}
        />

        <div className="relative mx-auto w-fit">
          <button
            type="button"
            disabled={updatingCover}
            onClick={() => coverInputRef.current?.click()}
            className="group relative block rounded-xl focus:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444] disabled:opacity-60"
            title="Choose custom playlist cover art"
            aria-label="Choose custom playlist cover art"
          >
            <PlaylistCoverGrid
              artHashes={playlist.artHashes}
              customArtHash={playlist.customArtHash}
              className="h-44 w-44 sm:h-52 sm:w-52 shadow-[0_20px_50px_rgba(0,0,0,0.75)]"
              iconSize={48}
              rounded="xl"
            />
            <span className="absolute bottom-2.5 right-2.5 flex h-9 items-center gap-1.5 rounded-full border border-white/20 bg-black/75 px-3 text-[11px] font-semibold text-white backdrop-blur-md transition group-hover:bg-[#B91C1C]">
              <Camera size={14} />
              <span>{updatingCover ? "Saving..." : "Cover"}</span>
            </span>
          </button>
        </div>

        <div className="mt-5">
          {editingName ? (
            <div className="flex items-center gap-2">
              <input
                type="text"
                value={draftName}
                onChange={(e) => setDraftName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void handleRenameSubmit();
                  if (e.key === "Escape") {
                    setDraftName(playlist.name);
                    setEditingName(false);
                  }
                }}
                aria-label="Playlist name"
                autoFocus
                className="min-h-[44px] flex-1 rounded-xl border border-[#EF4444] bg-[#161012] px-3 text-lg font-bold text-white outline-none"
              />
              <button
                type="button"
                onClick={() => void handleRenameSubmit()}
                className="flex h-11 w-11 items-center justify-center rounded-xl bg-[#B91C1C] text-white hover:bg-[#991B1B]"
                aria-label="Save playlist name"
              >
                <Check size={18} />
              </button>
              <button
                type="button"
                onClick={() => {
                  setDraftName(playlist.name);
                  setEditingName(false);
                }}
                className="flex h-11 w-11 items-center justify-center rounded-xl border border-[#2A1619] bg-[#161012] text-[#A1A1AA] hover:text-white"
                aria-label="Cancel rename"
              >
                <X size={18} />
              </button>
            </div>
          ) : (
            <div className="flex items-center gap-2">
              <h1 className="min-w-0 truncate text-2xl font-bold leading-tight tracking-tight text-white sm:text-3xl">
                {playlist.name}
              </h1>
              <button
                type="button"
                onClick={() => {
                  setDraftName(playlist.name);
                  setEditingName(true);
                }}
                className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
                aria-label="Rename playlist"
                title="Rename playlist"
              >
                <Pencil size={15} />
              </button>
            </div>
          )}
        </div>

        <div className="mt-2 flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs font-semibold text-[#F87171]">
                Custom Playlist
              </span>
              {playlist.customArtHash && (
                <button
                  type="button"
                  disabled={updatingCover}
                  onClick={async () => {
                    setUpdatingCover(true);
                    try {
                      await setUserPlaylistCover(playlist.id, null);
                    } finally {
                      setUpdatingCover(false);
                    }
                  }}
                  className="flex items-center gap-1 rounded-full border border-[#2A1619] bg-[#161012] px-2 py-0.5 text-[10px] font-semibold text-[#A1A1AA] hover:text-white disabled:opacity-40"
                >
                  <RotateCcw size={10} />
                  <span>Reset cover</span>
                </button>
              )}
            </div>
            <div className="mt-0.5 text-xs text-[#A1A1AA]">
              {pluralize(tracks.length, "song")} · {formatLongDuration(totalDurMs)}
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-2.5">
            <button
              type="button"
              onClick={() => setConfirmDelete((v) => !v)}
              className="flex h-11 items-center gap-1.5 rounded-full border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-[#A1A1AA] transition hover:border-danger/60 hover:text-danger-soft"
              aria-label="Delete playlist"
            >
              <Trash2 size={15} />
              <span className="hidden sm:inline">Delete</span>
            </button>

            <button
              type="button"
              disabled={tracks.length === 0}
              onClick={() => void shuffleContext(tracks, playlist.name)}
              className="flex h-11 w-11 items-center justify-center rounded-full bg-white/10 text-[#F87171] transition hover:bg-white/15 active:scale-95 disabled:opacity-40"
              aria-label={`Shuffle ${playlist.name}`}
            >
              <Shuffle size={19} />
            </button>

            <button
              type="button"
              disabled={tracks.length === 0}
              onClick={() => void playContext(tracks, 0, false, playlist.name)}
              className="flex h-12 w-12 items-center justify-center rounded-full bg-[#B91C1C] text-white shadow-lg transition hover:bg-[#991B1B] active:scale-95 disabled:opacity-40"
              aria-label={`Play ${playlist.name}`}
            >
              <Play size={22} className="ml-0.5 fill-white" />
            </button>
          </div>
        </div>

        {/* Two-step inline delete confirmation; library tracks are never deleted. */}
        {confirmDelete && (
          <div className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-danger/50 bg-[#1F0C0E] px-3.5 py-2.5 text-xs">
            <span className="text-danger-soft">
              Delete playlist &ldquo;{playlist.name}&rdquo;? Tracks stay in your
              library.
            </span>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => setConfirmDelete(false)}
                className="min-h-[36px] rounded-lg border border-[#2A1619] bg-[#161012] px-3 font-semibold text-[#A1A1AA] hover:text-white"
              >
                Cancel
              </button>
              <button
                type="button"
                onClick={() => void deleteUserPlaylist(playlist.id)}
                className="min-h-[36px] rounded-lg bg-danger px-3 font-bold text-white hover:bg-[#B91C1C]"
              >
                Confirm Delete
              </button>
            </div>
          </div>
        )}
      </div>

      <div className="px-4 pb-24 pt-2 md:px-8 md:pb-8">
        {loading ? (
          <div className="py-12 text-center text-sm text-[#A1A1AA]">
            Loading playlist tracks...
          </div>
        ) : tracks.length === 0 ? (
          <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center text-sm text-[#A1A1AA]">
            This playlist is empty. Add songs using the{" "}
            <strong className="text-white">•••</strong> menu on any track.
          </div>
        ) : (
          <DndContext
            sensors={sensors}
            collisionDetection={closestCenter}
            onDragEnd={(e) => void handleDragEnd(e)}
          >
            <SortableContext
              items={tracks.map((t) => `pl-t-${t.id}`)}
              strategy={verticalListSortingStrategy}
            >
              <div className="space-y-1.5">
                {tracks.map((track, idx) => (
                  <SortablePlaylistTrackRow
                    key={track.id}
                    track={track}
                    index={idx}
                    isCurrent={currentUri === track.uri}
                    isLiked={Boolean(favoriteTrackIds[track.id])}
                    onPlay={(i) => void playContext(tracks, i, false, playlist.name)}
                    onToggleLike={(tid) => void toggleFavorite(tid)}
                    // Pass `playlist.id` so TrackActionMenu offers removal from this playlist.
                    onOpenMenu={(t) => openTrackActionMenu(t, playlist.id)}
                    onRemove={(tid) => void handleRemoveTrack(tid)}
                  />
                ))}
              </div>
            </SortableContext>
          </DndContext>
        )}
      </div>
    </div>
  );
}
