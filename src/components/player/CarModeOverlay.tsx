/**
 * High-contrast, pure-black OLED Night-Time Car Mode overlay (`z-[72]`).
 *
 * Layering:
 * - Renders at `z-[72]` above `NowPlayingSheet` (`z-50`), all `z-[60]` drawers/
 *   modals (`AudioSettingsModal`, `QueueDrawer`, `ChaptersBookmarksDrawer`,
 *   `LyricsDrawer`), and `DiagnosticsModal` (`z-[70]`), and below
 *   `SleepTimerModal` (`z-[76]`) so the Sleep Timer can open over Car Mode.
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap`.
 *
 * Cross-layer callers/consumers:
 * - Opened via `useMarcyStore.setCarModeOpen(true)` (e.g., from `NowPlayingSheet`
 *   or keyboard shortcut `C`).
 * - Reads live playback position (`displayPositionMs`, ticked every 100ms) from
 *   `usePlaybackClockStore` and sleep timer status from `useSleepTimerStore`.
 * - Quick-bookmark persists via `addBookmark` IPC helper.
 *
 * OLED & safety design:
 * - Uses true black (`bg-black`) for minimal night glare and OLED pixel power,
 *   paired with oversized transport targets (`h-16 w-16` / `sm:h-20 sm:w-20`
 *   and `h-24 w-24` Play/Pause) and zero destructive actions.
 * - Progress bar animates GPU-composited `transform: scaleX(...)` instead of
 *   layout width.
 *
 * Critical invariants:
 * - Screen Wake Lock acquisition handles unmount and visibility race conditions
 *   with an `active` guard: if `navigator.wakeLock.request("screen")` resolves
 *   after cleanup, the returned sentinel is immediately released.
 */
import { useEffect, useMemo, useRef } from "react";
import {
  BookmarkPlus,
  Car,
  Heart,
  Moon,
  Pause,
  Play,
  RotateCcw,
  RotateCw,
  SkipBack,
  SkipForward,
  X,
} from "lucide-react";
import { addBookmark } from "../../api/library";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import {
  formatSleepCountdown,
  useSleepTimerStore,
} from "../../store/useSleepTimerStore";
import { findActiveChapter, formatChapterDisplay, formatChapterNum } from "../../utils/chapters";
import { formatTime } from "../../utils/format";

/** Minimal structural typing for `WakeLockSentinel` across WebView TS targets. */
interface WakeLockSentinelLike {
  release: () => Promise<void>;
}

/**
 * Outer shell that mounts `CarModeOverlayContent` only while `carModeOpen` is
 * true, ensuring Screen Wake Lock and 100ms clock subscriptions are released on close.
 */
export function CarModeOverlay() {
  const open = useMarcyStore((s) => s.carModeOpen);
  if (!open) return null;
  return <CarModeOverlayContent />;
}

/**
 * Active content for the OLED Night-Time Car Mode overlay (`z-[72]`).
 * Switches secondary transport controls between audiobook skip (`-15s/+30s`)
 * and music track navigation (`Prev/Next`), plus safe one-tap Like, Bookmark
 * (audiobooks only), and Sleep Timer controls.
 */
function CarModeOverlayContent() {
  const playback = useMarcyStore((s) => s.playback);
  const currentChapters = useMarcyStore((s) => s.currentChapters);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);

  const sleepMode = useSleepTimerStore((s) => s.mode);
  const sleepRemainingSec = useSleepTimerStore((s) => s.remainingSec);
  const setSleepModalOpen = useSleepTimerStore((s) => s.setModalOpen);

  const setCarModeOpen = useMarcyStore((s) => s.setCarModeOpen);
  const togglePlayPause = useMarcyStore((s) => s.togglePlayPause);
  const next = useMarcyStore((s) => s.next);
  const previous = useMarcyStore((s) => s.previous);
  const skipBy = useMarcyStore((s) => s.skipBy);
  const toggleFavorite = useMarcyStore((s) => s.toggleFavorite);
  const setNotice = useMarcyStore((s) => s.setNotice);
  const setError = useMarcyStore((s) => s.setError);

  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, () => setCarModeOpen(false));

  // Best-effort Screen Wake Lock lifecycle while Car Mode is mounted:
  // - Re-acquires on `visibilitychange` back to "visible" (browsers auto-release
  //   screen locks when backgrounded).
  // - Uses `active` to release any sentinel that resolves after unmount.
  useEffect(() => {
    let sentinel: WakeLockSentinelLike | null = null;
    let active = true;

    const acquire = async () => {
      try {
        const nav = navigator as Navigator & {
          wakeLock?: { request: (type: "screen") => Promise<WakeLockSentinelLike> };
        };
        if (nav.wakeLock && active && document.visibilityState === "visible") {
          if (sentinel) {
            void sentinel.release().catch(() => {});
            sentinel = null;
          }
          const acquired = await nav.wakeLock.request("screen");
          if (!active) {
            // Unmounted while wakeLock.request() was pending — release immediately.
            void acquired.release().catch(() => {});
            return;
          }
          sentinel = acquired;
        }
      } catch {
        // Wake lock unsupported or denied — safe no-op
      }
    };

    void acquire();
    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        void acquire();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      active = false;
      document.removeEventListener("visibilitychange", onVisibility);
      if (sentinel) {
        void sentinel.release().catch(() => {
          // ignore release errors
        });
      }
    };
  }, []);

  const track = playback?.currentTrack ?? null;
  const trackRecord = track ? tracksByUri[track.uri] ?? null : null;
  const isBook = track?.mediaType === "audiobook";
  const isPlaying = playback?.status === "playing";
  const isLiked = trackRecord ? Boolean(favoriteTrackIds[trackRecord.id]) : false;

  const activeChapter = useMemo(() => {
    if (!isBook || currentChapters.length === 0) return null;
    return findActiveChapter(currentChapters, displayPositionMs);
  }, [isBook, currentChapters, displayPositionMs]);

  const dur =
    (playback?.durationMs ?? 0) > 0
      ? playback!.durationMs
      : track?.durationMs ?? 0;
  const progressPct = dur > 0 ? Math.min(1, Math.max(0, displayPositionMs / dur)) : 0;

  /** Persists a bookmark at the floored `displayPositionMs` (ms) with chapter label context. */
  const handleQuickBookmark = async () => {
    if (!trackRecord) return;
    const chLabel = activeChapter
      ? `Ch. ${formatChapterNum(activeChapter.index)}`
      : "Bookmark";
    const note = `${chLabel} · ${formatTime(displayPositionMs)}`;
    try {
      await addBookmark(trackRecord.id, Math.floor(displayPositionMs), note);
      setNotice(`Bookmarked ${formatTime(displayPositionMs)}.`);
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
      aria-label="Night-Time Car Mode"
      className="fixed inset-0 z-[72] flex flex-col justify-between bg-black px-6 pt-safe pb-safe text-white select-none"
    >
      {/* Top Bar */}
      <header className="flex shrink-0 items-center justify-between pt-3">
        <div className="flex items-center gap-2 text-sm font-bold uppercase tracking-widest text-[#F87171]">
          <Car size={20} className="text-[#EF4444]" />
          <span>Car Mode</span>
        </div>
        <button
          type="button"
          onClick={() => setCarModeOpen(false)}
          className="flex min-h-[48px] items-center gap-2 rounded-full border border-[#2A1619] bg-[#110C0D] px-5 text-sm font-bold text-white transition hover:bg-[#1C1215]"
          aria-label="Exit Car Mode"
        >
          <X size={18} />
          <span>Exit</span>
        </button>
      </header>

      {/* Center Glanceable Track Info */}
      <div className="mx-auto flex w-full max-w-xl flex-1 flex-col items-center justify-center text-center">
        <h1 className="line-clamp-3 text-3xl font-extrabold leading-tight tracking-tight text-white sm:text-4xl">
          {track?.title ?? "Nothing Playing"}
        </h1>
        <p className="mt-3 max-w-md truncate text-lg font-medium text-[#A1A1AA] sm:text-xl">
          {activeChapter
            ? formatChapterDisplay(activeChapter)
            : track?.artist || "Unknown Artist"}
        </p>

        {/* High-Contrast OLED Progress Bar */}
        <div className="mt-8 w-full max-w-md space-y-2">
          <div className="h-2.5 w-full overflow-hidden rounded-full bg-white/15">
            <div
              className="h-full w-full origin-left bg-[#EF4444]"
              style={{ transform: `scaleX(${progressPct})` }}
            />
          </div>
          <div className="flex justify-between text-sm font-semibold tabular-nums text-[#A1A1AA]">
            <span>{formatTime(displayPositionMs)}</span>
            <span>{formatTime(dur)}</span>
          </div>
        </div>
      </div>

      {/* Oversized Safe Driving Transport */}
      <div className="mx-auto w-full max-w-lg space-y-6 pb-6">
        <div className="flex items-center justify-center gap-6 sm:gap-10">
          {isBook ? (
            <button
              type="button"
              disabled={!track}
              onClick={() => void skipBy(-15_000)}
              className="flex h-16 w-16 flex-col items-center justify-center rounded-full border border-[#2A1619] bg-[#110C0D] text-white transition active:scale-95 disabled:opacity-40 sm:h-20 sm:w-20"
              aria-label="Rewind 15 seconds"
            >
              <RotateCcw size={28} />
              <span className="text-[11px] font-bold">15s</span>
            </button>
          ) : (
            <button
              type="button"
              disabled={!track}
              onClick={() => void previous()}
              className="flex h-16 w-16 items-center justify-center rounded-full border border-[#2A1619] bg-[#110C0D] text-white transition active:scale-95 disabled:opacity-40 sm:h-20 sm:w-20"
              aria-label="Previous track"
            >
              <SkipBack size={32} className="fill-current" />
            </button>
          )}

          <button
            type="button"
            disabled={!track}
            onClick={() => void togglePlayPause()}
            className="flex h-24 w-24 items-center justify-center rounded-full bg-white text-black shadow-[0_0_40px_rgba(239,68,68,0.25)] transition active:scale-95 disabled:opacity-40"
            aria-label={isPlaying ? "Pause" : "Play"}
          >
            {isPlaying ? (
              <Pause size={40} className="fill-black" />
            ) : (
              <Play size={40} className="ml-1 fill-black" />
            )}
          </button>

          {isBook ? (
            <button
              type="button"
              disabled={!track}
              onClick={() => void skipBy(30_000)}
              className="flex h-16 w-16 flex-col items-center justify-center rounded-full border border-[#2A1619] bg-[#110C0D] text-white transition active:scale-95 disabled:opacity-40 sm:h-20 sm:w-20"
              aria-label="Forward 30 seconds"
            >
              <RotateCw size={28} />
              <span className="text-[11px] font-bold">30s</span>
            </button>
          ) : (
            <button
              type="button"
              disabled={!track}
              onClick={() => void next()}
              className="flex h-16 w-16 items-center justify-center rounded-full border border-[#2A1619] bg-[#110C0D] text-white transition active:scale-95 disabled:opacity-40 sm:h-20 sm:w-20"
              aria-label="Next track"
            >
              <SkipForward size={32} className="fill-current" />
            </button>
          )}
        </div>

        {/* Secondary Driving Controls — Zero Destructive Actions */}
        <div className="flex items-center justify-center gap-3">
          {trackRecord && (
            <button
              type="button"
              onClick={() => void toggleFavorite(trackRecord.id)}
              className={`flex min-h-[56px] flex-1 items-center justify-center gap-2 rounded-2xl border text-sm font-bold transition ${
                isLiked
                  ? "border-[#EF4444]/60 bg-[#220E12] text-[#F87171]"
                  : "border-[#2A1619] bg-[#110C0D] text-white hover:bg-[#161012]"
              }`}
              aria-pressed={isLiked}
              aria-label={isLiked ? "Remove from Liked Songs" : "Add to Liked Songs"}
            >
              <Heart size={20} className={isLiked ? "fill-[#EF4444] text-[#EF4444]" : ""} />
              <span>{isLiked ? "Liked" : "Like"}</span>
            </button>
          )}

          {isBook && trackRecord && (
            <button
              type="button"
              onClick={() => void handleQuickBookmark()}
              className="flex min-h-[56px] flex-1 items-center justify-center gap-2 rounded-2xl border border-[#2A1619] bg-[#110C0D] text-sm font-bold text-white transition hover:bg-[#161012]"
              aria-label="Add quick bookmark"
            >
              <BookmarkPlus size={20} className="text-[#F87171]" />
              <span>Bookmark</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => setSleepModalOpen(true)}
            className={`flex min-h-[56px] flex-1 items-center justify-center gap-2 rounded-2xl border text-sm font-bold transition ${
              sleepMode !== "off"
                ? "border-warning/50 bg-[#1B1408] text-warning-soft"
                : "border-[#2A1619] bg-[#110C0D] text-white hover:bg-[#161012]"
            }`}
            aria-label="Sleep Timer"
          >
            <Moon size={20} />
            <span>
              {sleepMode === "duration"
                ? formatSleepCountdown(sleepRemainingSec)
                : sleepMode === "end_of_chapter"
                  ? "End Ch."
                  : sleepMode === "end_of_track"
                    ? "End Track"
                    : "Timer"}
            </span>
          </button>
        </div>
      </div>
    </div>
  );
}
