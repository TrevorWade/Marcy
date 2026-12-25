import { useMemo, useRef } from "react";
import { Pause, Play, SkipForward } from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import { findActiveChapter, formatChapterDisplay } from "../../utils/chapters";
import { TrackArtwork } from "../common/TrackArtwork";

export function MiniPlayer() {
  const playback = useMarcyStore((s) => s.playback);
  const currentChapters = useMarcyStore((s) => s.currentChapters);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const setNowPlayingOpen = useMarcyStore((s) => s.setNowPlayingOpen);
  const togglePlayPause = useMarcyStore((s) => s.togglePlayPause);
  const nextChapter = useMarcyStore((s) => s.nextChapter);
  const previousChapter = useMarcyStore((s) => s.previousChapter);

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
