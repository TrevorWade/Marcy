/**
 * Audiobook Chapters & Bookmarks drawer (`z-[60]`).
 *
 * Layering:
 * - Renders at `z-[60]` above `NowPlayingSheet` (`z-50`) and below
 *   `DiagnosticsModal` (`z-[70]`), `CarModeOverlay` (`z-[72]`), and
 *   `SleepTimerModal` (`z-[76]`).
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap`.
 *
 * Cross-layer callers/consumers:
 * - Driven by `useMarcyStore.chaptersTrack` (set via `openChaptersForTrack` /
 *   `openChaptersForCurrent`).
 * - Reads live playback position (`displayPositionMs`, ticked every 100ms) from
 *   `usePlaybackClockStore` when viewing the currently playing audiobook;
 *   otherwise falls back to saved `AudiobookProgress.positionMs`.
 * - Calls library IPC helpers `getTrackChapters`, `listBookmarks`,
 *   `getAudiobookProgress`, `addBookmark`, and `deleteBookmark`.
 * - Docks `SubSheetMiniTransport` at the bottom (in-flow `shrink-0` footer).
 *
 * Critical invariants:
 * - Keying `ChaptersBookmarksDrawerContent` by `track.id` resets tab/note/loading
 *   state cleanly when switching audiobooks.
 * - The async fetch effect guards state updates with a `cancelled` flag to
 *   prevent stale chapter/bookmark responses from clobbering a newer track.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Bookmark,
  BookOpen,
  ChevronDown,
  Play,
  Plus,
  RotateCcw,
  RotateCw,
  Trash2,
  X,
} from "lucide-react";
import {
  type AudiobookProgress,
  type BookmarkRecord,
  type ChapterRecord,
  addBookmark,
  deleteBookmark,
  getAudiobookProgress,
  getTrackChapters,
  listBookmarks,
} from "../../api/library";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import type { TrackRecord } from "../../api/library";
import { findActiveChapter, formatChapterNum } from "../../utils/chapters";
import { formatLongDuration, formatSpeed, formatTime } from "../../utils/format";
import { TrackArtwork } from "../common/TrackArtwork";
import { SubSheetMiniTransport } from "./SubSheetMiniTransport";

/**
 * Outer shell that mounts `ChaptersBookmarksDrawerContent` keyed by `track.id`
 * only when a target audiobook is selected.
 */
export function ChaptersBookmarksDrawer() {
  const track = useMarcyStore((s) => s.chaptersTrack);
  if (!track) return null;
  return <ChaptersBookmarksDrawerContent key={track.id} track={track} />;
}

/**
 * Active content for the Chapters & Bookmarks drawer (`z-[60]`). Supports both
 * the currently playing audiobook (live `seek` / `skipBy`) and inspecting an
 * inactive audiobook (launches playback at the chosen chapter/bookmark via
 * `playAudiobook`).
 */
function ChaptersBookmarksDrawerContent({ track }: { track: TrackRecord }) {
  const playback = useMarcyStore((s) => s.playback);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);

  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const seek = useMarcyStore((s) => s.seek);
  const skipBy = useMarcyStore((s) => s.skipBy);
  const setError = useMarcyStore((s) => s.setError);

  const [tab, setTab] = useState<"chapters" | "bookmarks">("chapters");
  const [chapters, setChapters] = useState<ChapterRecord[]>([]);
  const [bookmarks, setBookmarks] = useState<BookmarkRecord[]>([]);
  const [progress, setProgress] = useState<AudiobookProgress | null>(null);
  const [noteInput, setNoteInput] = useState("");
  const [loading, setLoading] = useState(false);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, () => openChaptersForTrack(null));

  const isPlayingThisBook = playback?.currentTrack?.uri === track.uri;

  // Load chapters, bookmarks, and saved progress in parallel; ignore stale
  // resolutions if `track.id` changes or the drawer closes mid-request.
  useEffect(() => {
    let cancelled = false;
    setChapters([]);
    setBookmarks([]);
    setProgress(null);
    setNoteInput("");
    setLoading(true);
    Promise.all([
      getTrackChapters(track.id),
      listBookmarks(track.id),
      getAudiobookProgress(track.id),
    ])
      .then(([ch, bm, prog]) => {
        if (cancelled) return;
        setChapters(ch);
        setBookmarks(bm);
        setProgress(prog);
      })
      .catch((err) => {
        if (!cancelled) {
          setChapters([]);
          setBookmarks([]);
          setError(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [track.id, setError]);

  // Live clock applies only to the currently playing book; speed-adjusted
  // remaining duration divides raw ms by playback speed (clamped >= 0.5x).
  const currentPosMs = isPlayingThisBook
    ? displayPositionMs
    : progress?.positionMs ?? 0;
  const effectiveSpeed = isPlayingThisBook
    ? playback?.speed ?? 1
    : progress?.playbackSpeed ?? 1;
  const bookDurationMs =
    isPlayingThisBook && (playback?.durationMs ?? 0) > 0
      ? playback!.durationMs
      : track.durationMs;
  const remainingAdjustedMs =
    Math.max(0, bookDurationMs - currentPosMs) / Math.max(0.5, effectiveSpeed);

  const activeChapter = useMemo(
    () => findActiveChapter(chapters, currentPosMs),
    [chapters, currentPosMs]
  );
  const activeChapterIdx = activeChapter
    ? activeChapter.index
    : progress?.chapterIndex ?? 0;
  const activeChapterPct = useMemo(() => {
    if (!activeChapter || activeChapter.endMs <= activeChapter.startMs) return 0;
    return Math.min(
      100,
      Math.max(
        0,
        Math.round(
          ((currentPosMs - activeChapter.startMs) /
            (activeChapter.endMs - activeChapter.startMs)) *
            100
        )
      )
    );
  }, [activeChapter, currentPosMs]);

  /** Seeks within the active audiobook, or starts playback at `ms` for another book. */
  const jumpToPosition = async (ms: number) => {
    if (isPlayingThisBook) {
      await seek(ms);
    } else {
      await playAudiobook(track, ms);
    }
  };

  /** Persists a new bookmark at `currentPosMs` (ms) and keeps the list sorted ascending. */
  const handleCreateBookmark = async () => {
    const note =
      noteInput.trim() ||
      `Ch. ${formatChapterNum(activeChapterIdx)} · ${formatTime(currentPosMs)}`;
    try {
      const created = await addBookmark(track.id, currentPosMs, note);
      setBookmarks((prev) =>
        [...prev, created].sort((a, b) => a.positionMs - b.positionMs)
      );
      setNoteInput("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  /** Deletes a persisted bookmark by ID and removes it from local list state. */
  const handleDeleteBookmark = async (bookmarkId: number) => {
    try {
      await deleteBookmark(bookmarkId);
      setBookmarks((prev) => prev.filter((b) => b.id !== bookmarkId));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Audiobook Chapters and Bookmarks"
      className="fixed inset-0 z-[60] flex flex-col bg-black/95 pt-safe pb-safe backdrop-blur-md md:items-center md:justify-center md:bg-black/80 md:p-6"
    >
      <div className="flex h-full w-full flex-col overflow-hidden bg-[#090607] md:h-[85vh] md:max-w-2xl md:rounded-3xl md:border md:border-[#2A1619] md:shadow-2xl">
        {/* Header */}
        <header className="shrink-0 border-b border-[#2A1619] p-4 space-y-3">
          <div className="flex items-start justify-between gap-3">
            <button
              type="button"
              onClick={() => openChaptersForTrack(null)}
              className="flex h-11 w-11 shrink-0 items-center justify-center rounded-full text-white hover:bg-white/10 md:hidden"
              aria-label="Close Chapters Drawer"
            >
              <ChevronDown size={24} />
            </button>

            <div className="flex min-w-0 flex-1 items-center gap-3">
              <TrackArtwork
                artHash={track.artHash}
                mediaType="audiobook"
                className="h-14 w-14"
                rounded="xl"
                isPlaying={isPlayingThisBook}
              />
              <div className="min-w-0 flex-1">
                <h2 className="truncate text-base font-bold text-white">
                  {track.title}
                </h2>
                <div className="truncate text-xs text-[#A1A1AA]">
                  {track.artist || "Unknown Author"}
                </div>
                <div className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[11px] text-[#A1A1AA]">
                  <span>{formatSpeed(effectiveSpeed)}</span>
                  <span>·</span>
                  <span className="text-[#F87171]">
                    {formatLongDuration(remainingAdjustedMs)} left
                  </span>
                  {activeChapter && (
                    <>
                      <span>·</span>
                      <span className="tabular-nums">
                        Ch. {formatChapterNum(activeChapterIdx)} ({activeChapterPct}%)
                      </span>
                    </>
                  )}
                </div>
              </div>
            </div>

            <button
              type="button"
              onClick={() => openChaptersForTrack(null)}
              className="hidden md:flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
              aria-label="Close Chapters Drawer"
            >
              <X size={20} />
            </button>
          </div>

          {isPlayingThisBook && (
            <div className="flex items-center justify-center gap-2.5">
              <button
                type="button"
                onClick={() => void skipBy(-30_000)}
                className="flex min-h-[42px] items-center gap-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-white hover:bg-[#22171B]"
              >
                <RotateCcw size={14} />
                <span>30s</span>
              </button>
              <button
                type="button"
                onClick={() => void skipBy(-15_000)}
                className="flex min-h-[42px] items-center gap-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-white hover:bg-[#22171B]"
              >
                <RotateCcw size={14} />
                <span>15s</span>
              </button>
              <button
                type="button"
                onClick={() => void skipBy(15_000)}
                className="flex min-h-[42px] items-center gap-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-white hover:bg-[#22171B]"
              >
                <span>15s</span>
                <RotateCw size={14} />
              </button>
              <button
                type="button"
                onClick={() => void skipBy(30_000)}
                className="flex min-h-[42px] items-center gap-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-white hover:bg-[#22171B]"
              >
                <span>30s</span>
                <RotateCw size={14} />
              </button>
            </div>
          )}

          <div className="grid grid-cols-2 gap-2">
            <button
              type="button"
              onClick={() => setTab("chapters")}
              className={`flex min-h-[42px] items-center justify-center gap-2 rounded-xl text-xs font-bold transition ${
                tab === "chapters"
                  ? "bg-[#B91C1C] text-white"
                  : "border border-[#2A1619] bg-[#110C0D] text-[#A1A1AA] hover:text-white"
              }`}
            >
              <BookOpen size={15} />
              <span>Chapters ({chapters.length})</span>
            </button>
            <button
              type="button"
              onClick={() => setTab("bookmarks")}
              className={`flex min-h-[42px] items-center justify-center gap-2 rounded-xl text-xs font-bold transition ${
                tab === "bookmarks"
                  ? "bg-[#B91C1C] text-white"
                  : "border border-[#2A1619] bg-[#110C0D] text-[#A1A1AA] hover:text-white"
              }`}
            >
              <Bookmark size={15} />
              <span>Bookmarks ({bookmarks.length})</span>
            </button>
          </div>
        </header>

        {/* Body */}
        <div className="flex-1 overflow-y-auto px-4 py-4 marcy-scroll">
          {loading ? (
            <div className="py-12 text-center text-sm text-[#A1A1AA]">
              Loading chapters & bookmarks...
            </div>
          ) : tab === "chapters" ? (
            chapters.length === 0 ? (
              <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-5 text-center text-sm text-[#A1A1AA]">
                No embedded chapter markers found in this file.
              </div>
            ) : (
              <div className="space-y-1.5">
                {chapters.map((ch) => {
                  const active = ch.index === activeChapterIdx;
                  const lenMs = Math.max(0, ch.endMs - ch.startMs);
                  return (
                    <button
                      key={ch.id}
                      type="button"
                      onClick={() => void jumpToPosition(ch.startMs)}
                      className={`flex min-h-[58px] w-full items-center justify-between gap-3 rounded-xl border px-3.5 py-2 text-left transition ${
                        active
                          ? "border-[#EF4444]/60 bg-[#220E12] text-white"
                          : "border-[#2A1619]/70 bg-[#110C0D] text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                      }`}
                    >
                      <span
                        className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-xs font-bold tabular-nums ${
                          active
                            ? "bg-[#B91C1C] text-white"
                            : "bg-white/5 text-[#A1A1AA]"
                        }`}
                      >
                        {formatChapterNum(ch.index)}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div
                          className={`truncate text-sm font-semibold ${
                            active ? "text-[#F87171]" : "text-white"
                          }`}
                        >
                          {ch.title || `Chapter ${formatChapterNum(ch.index)}`}
                        </div>
                        <div className="mt-0.5 text-xs tabular-nums text-[#A1A1AA]">
                          Starts at {formatTime(ch.startMs)}
                          {lenMs > 0 ? ` · ${formatLongDuration(lenMs)}` : ""}
                        </div>
                      </div>
                      <Play
                        size={16}
                        className={active ? "fill-[#EF4444] text-[#EF4444]" : ""}
                      />
                    </button>
                  );
                })}
              </div>
            )
          ) : (
            <div className="space-y-4">
              <div className="flex gap-2">
                <input
                  type="text"
                  value={noteInput}
                  onChange={(e) => setNoteInput(e.target.value)}
                  placeholder={`Note at ${formatTime(currentPosMs)}...`}
                  aria-label="Bookmark note"
                  className="min-h-[46px] flex-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3.5 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444] focus-visible:ring-2 focus-visible:ring-[#EF4444]/40"
                />
                <button
                  type="button"
                  onClick={() => void handleCreateBookmark()}
                  className="flex min-h-[46px] items-center gap-1.5 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B]"
                >
                  <Plus size={15} />
                  <span>Add</span>
                </button>
              </div>

              {bookmarks.length === 0 ? (
                <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-5 text-center text-sm text-[#A1A1AA]">
                  No bookmarks yet. Tap Add to mark {formatTime(currentPosMs)}.
                </div>
              ) : (
                <div className="space-y-1.5">
                  {bookmarks.map((bm) => (
                    <div
                      key={bm.id}
                      className="flex min-h-[58px] items-center gap-2 rounded-xl border border-[#2A1619]/70 bg-[#110C0D] px-3 py-2"
                    >
                      <button
                        type="button"
                        onClick={() => void jumpToPosition(bm.positionMs)}
                        className="flex min-w-0 flex-1 items-center gap-3 text-left"
                      >
                        <span className="shrink-0 rounded-lg bg-[#991B1B]/30 px-2.5 py-1 text-xs font-bold tabular-nums text-[#F87171]">
                          {formatTime(bm.positionMs)}
                        </span>
                        <span className="truncate text-sm font-medium text-white">
                          {bm.note}
                        </span>
                      </button>

                      <button
                        type="button"
                        onClick={() => void handleDeleteBookmark(bm.id)}
                        className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-white/10 hover:text-[#F87171]"
                        aria-label="Delete bookmark"
                      >
                        <Trash2 size={15} />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>

        <SubSheetMiniTransport />
      </div>
    </div>
  );
}
