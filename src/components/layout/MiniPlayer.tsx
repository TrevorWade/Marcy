/**
 * @file MiniPlayer.tsx
 *
 * Mobile-only compact now-playing bar (`md:hidden`) anchored immediately above
 * `BottomNav`. Desktop (`md+`) renders `DesktopPlayerBar` instead.
 *
 * Cross-layer connections:
 * - Reads structural playback state (`playback`, `currentChapters`, `tracksByUri`)
 *   and actions (`setNowPlayingOpen`, `togglePlayPause`, `nextChapter`,
 *   `previousChapter`) from `useMarcyStore`.
 * - Subscribes to `displayPositionMs` from `usePlaybackClockStore` (driven on a
 *   100 ms interval by `useMarcyStore.init()`) so high-frequency progress ticks
 *   do not trigger re-renders across the rest of the app shell.
 * - Uses `findActiveChapter` / `formatChapterDisplay` for audiobook progress
 *   and subtitle formatting.
 *
 * Critical invariants:
 * - Horizontal swipe (> 40 px, dominant axis) skips track/chapter; upward swipe
 *   (< -28 px) opens full-screen Now Playing.
 * - `swipedRef` suppresses the trailing synthetic button click after a swipe
 *   gesture so a skip swipe does not also open the Now Playing sheet.
 */

import { useMemo, useRef } from "react";
import { Pause, Play, SkipForward } from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import { findActiveChapter, formatChapterDisplay } from "../../utils/chapters";
import { TrackArtwork } from "../common/TrackArtwork";

/**
 * Compact mobile transport bar showing active track/chapter artwork, title,
 * play/pause, next skip, swipe gestures, and a chapter- or track-scoped
 * progress hairline. Returns `null` when nothing is loaded.
 */
export function MiniPlayer() {
  const playback = useMarcyStore((s) => s.playback);
  const currentChapters = useMarcyStore((s) => s.currentChapters);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const setNowPlayingOpen = useMarcyStore((s) => s.setNowPlayingOpen);
  const togglePlayPause = useMarcyStore((s) => s.togglePlayPause);
  const nextChapter = useMarcyStore((s) => s.nextChapter);
  const previousChapter = useMarcyStore((s) => s.previousChapter);

  // Touch gesture origin and suppression flag to prevent a swipe from also
  // firing the main button's onClick handler on release.
  const touchStartX = useRef<number | null>(null);
  const touchStartY = useRef<number | null>(null);
  const swipedRef = useRef(false);

  const track = playback?.currentTrack ?? null;
  const isBook = track?.mediaType === "audiobook";

  const activeChapter = useMemo(() => {
    if (!isBook || currentChapters.length === 0) return null;
    return findActiveChapter(currentChapters, displayPositionMs);
  }, [isBook, currentChapters, displayPositionMs]);

  if (!track || !playback) return null;

  const isPlaying = playback.status === "playing";
  const artHash = tracksByUri[track.uri]?.artHash ?? null;
  const totalDur = playback.durationMs > 0 ? playback.durationMs : track.durationMs;

  // For audiobooks with chapter markers, progress tracks the current chapter
  // rather than the entire multi-hour file.
  let pct = 0;
  if (isBook && activeChapter && activeChapter.endMs > activeChapter.startMs) {
    const chLen = activeChapter.endMs - activeChapter.startMs;
    const chPos = Math.max(0, displayPositionMs - activeChapter.startMs);
    pct = Math.min(100, (chPos / chLen) * 100);
  } else if (totalDur > 0) {
    pct = Math.min(100, (displayPositionMs / totalDur) * 100);
  }

  const subtitle = activeChapter
    ? formatChapterDisplay(activeChapter)
    : track.artist || track.album || "Unknown Artist";

  return (
    <div
      className="md:hidden shrink-0 px-2 pb-1 pt-0.5 bg-gradient-to-t from-black via-black/90 to-transparent"
      onTouchStart={(e) => {
        swipedRef.current = false;
        touchStartX.current = e.touches[0]?.clientX ?? null;
        touchStartY.current = e.touches[0]?.clientY ?? null;
      }}
      onTouchEnd={(e) => {
        if (touchStartX.current === null || touchStartY.current === null) return;
        const endX = e.changedTouches[0]?.clientX ?? touchStartX.current;
        const endY = e.changedTouches[0]?.clientY ?? touchStartY.current;
        const dx = endX - touchStartX.current;
        const dy = endY - touchStartY.current;
        touchStartX.current = null;
        touchStartY.current = null;

        if (Math.abs(dx) > Math.abs(dy) && Math.abs(dx) > 40) {
          swipedRef.current = true;
          if (dx < 0) {
            void nextChapter();
          } else {
            void previousChapter();
          }
        } else if (dy < -28) {
          swipedRef.current = true;
          setNowPlayingOpen(true);
        }
      }}
    >
      <div className="relative overflow-hidden rounded-xl bg-[#221215] shadow-[0_10px_28px_rgba(0,0,0,0.85)]">
        <div className="flex h-[58px] items-center justify-between gap-2 px-2.5">
          <button
            type="button"
            onClick={() => {
              if (swipedRef.current) {
                swipedRef.current = false;
                return;
              }
              setNowPlayingOpen(true);
            }}
            className="flex min-w-0 flex-1 items-center gap-2.5 text-left"
          >
            <TrackArtwork
              artHash={artHash}
              mediaType={track.mediaType}
              className="h-10 w-10 border-0"
              rounded="md"
              isPlaying={isPlaying}
            />
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13px] font-bold text-white leading-tight">
                {track.title}
              </div>
              <div className="truncate text-[11px] font-medium text-white/70 leading-tight mt-0.5">
                {subtitle}
              </div>
            </div>
          </button>

          <div className="flex shrink-0 items-center">
            <button
              type="button"
              onClick={() => void togglePlayPause()}
              className="flex h-11 w-11 items-center justify-center rounded-full text-white transition active:scale-95"
              aria-label={isPlaying ? "Pause" : "Play"}
            >
              {isPlaying ? (
                <Pause size={21} className="fill-white" />
              ) : (
                <Play size={21} className="ml-0.5 fill-white" />
              )}
            </button>
            <button
              type="button"
              onClick={() => void nextChapter()}
              className="flex h-11 w-11 items-center justify-center rounded-full text-white/85 transition active:scale-95"
              aria-label={isBook ? "Next chapter" : "Next track"}
            >
              <SkipForward size={19} />
            </button>
          </div>
        </div>

        {/* GPU-composited scaleX avoids layout thrashing on 100 ms playback clock ticks */}
        <div className="h-[2px] w-full bg-white/15">
          <div
            className="h-full w-full origin-left bg-[#EF4444] transition-transform duration-100"
            style={{ transform: `scaleX(${Math.min(1, Math.max(0, pct / 100))})` }}
          />
        </div>
      </div>
    </div>
  );
}
