import { type CSSProperties, useMemo, useRef } from "react";
import {
  BookOpen,
  ChevronDown,
  ChevronRight,
  Gauge,
  Heart,
  ListOrdered,
  Mic2,
  MoreHorizontal,
  Pause,
  Play,
  Repeat,
  Repeat1,
  RotateCcw,
  RotateCw,
  Shuffle,
  SkipBack,
  SkipForward,
  SlidersHorizontal,
} from "lucide-react";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import { findActiveChapter, formatChapterDisplay } from "../../utils/chapters";
import { formatSpeed, formatTime } from "../../utils/format";
import { TrackArtwork } from "../common/TrackArtwork";

export function NowPlayingSheet() {
  const open = useMarcyStore((s) => s.nowPlayingOpen);
  if (!open) return null;
  return <NowPlayingSheetContent />;
}

function NowPlayingSheetContent() {
  const playback = useMarcyStore((s) => s.playback);
  const currentChapters = useMarcyStore((s) => s.currentChapters);
  const queue = useMarcyStore((s) => s.queue);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);

  const setNowPlayingOpen = useMarcyStore((s) => s.setNowPlayingOpen);
  const setQueueOpen = useMarcyStore((s) => s.setQueueOpen);
  const setLyricsOpen = useMarcyStore((s) => s.setLyricsOpen);
  const setAudioSettingsOpen = useMarcyStore((s) => s.setAudioSettingsOpen);
  const openChaptersForCurrent = useMarcyStore((s) => s.openChaptersForCurrent);
  const toggleFavorite = useMarcyStore((s) => s.toggleFavorite);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);

  const togglePlayPause = useMarcyStore((s) => s.togglePlayPause);
  const next = useMarcyStore((s) => s.next);
  const previous = useMarcyStore((s) => s.previous);
  const nextChapter = useMarcyStore((s) => s.nextChapter);
  const previousChapter = useMarcyStore((s) => s.previousChapter);
  const seek = useMarcyStore((s) => s.seek);
  const skipBy = useMarcyStore((s) => s.skipBy);
  const toggleShuffle = useMarcyStore((s) => s.toggleShuffle);
  const cycleRepeat = useMarcyStore((s) => s.cycleRepeat);

  const touchStartY = useRef<number | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, () => setNowPlayingOpen(false));

  const track = playback?.currentTrack ?? null;
  const isBook = track?.mediaType === "audiobook";

  const activeChapter = useMemo(() => {
    if (!isBook || currentChapters.length === 0) return null;
    return findActiveChapter(currentChapters, displayPositionMs);
  }, [isBook, currentChapters, displayPositionMs]);

  const isPlaying = playback?.status === "playing";
  const shuffleEnabled =
    queue?.shuffleEnabled ?? playback?.shuffleEnabled ?? false;
  const repeatMode = queue?.repeatMode ?? playback?.repeatMode ?? "off";
  const totalBookDur =
    (playback?.durationMs ?? 0) > 0
      ? playback!.durationMs
      : track?.durationMs ?? 0;
  const trackRecord = track ? tracksByUri[track.uri] ?? null : null;
  const artHash = trackRecord?.artHash ?? null;
  const isLiked = trackRecord ? Boolean(favoriteTrackIds[trackRecord.id]) : false;
  const upNextCount =
    (queue?.userQueue.length ?? 0) + (queue?.contextQueue.length ?? 0);
  const speed = playback?.speed ?? 1;

  // Per-chapter scrubber bounds when playing an audiobook with chapters
  const usingChapterScrub = Boolean(isBook && activeChapter);
  const chapterStartMs = activeChapter?.startMs ?? 0;
  const rawChapterEndMs =
    activeChapter && activeChapter.endMs > chapterStartMs
      ? activeChapter.endMs
      : totalBookDur;
  const chapterDurMs = Math.max(1, rawChapterEndMs - chapterStartMs);
  const chapterPosMs = Math.min(
    chapterDurMs,
    Math.max(0, displayPositionMs - chapterStartMs)
  );
  const chapterRemMs = Math.max(0, chapterDurMs - chapterPosMs);

  const sliderMax = usingChapterScrub ? chapterDurMs : Math.max(1, totalBookDur);
  const sliderVal = usingChapterScrub
    ? chapterPosMs
    : Math.min(displayPositionMs, Math.max(1, totalBookDur));
  const progressPct = Math.min(100, Math.max(0, (sliderVal / sliderMax) * 100));

  const subtitle = track
    ? track.album && track.album !== track.title
      ? `${track.artist} · ${track.album}`
      : track.artist || "Unknown Artist"
    : "Pick a song from Home or Library";

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Now Playing"
      onTouchStart={(e) => {
        const target = e.target as HTMLElement | null;
        if (target?.tagName === "INPUT") {
          touchStartY.current = null;
          return;
        }
        touchStartY.current = e.touches[0]?.clientY ?? null;
      }}
      onTouchEnd={(e) => {
        if (touchStartY.current === null) return;
        const endY = e.changedTouches[0]?.clientY ?? touchStartY.current;
        if (endY - touchStartY.current > 76) {
          setNowPlayingOpen(false);
        }
        touchStartY.current = null;
      }}
      className="fixed inset-0 z-50 flex flex-col bg-gradient-to-b from-[#280B10] via-[#100608] to-[#000000] px-5 pt-safe pb-safe text-white"
    >
      {/* Drag Handle & Header */}
      <div className="mx-auto mt-2 h-1 w-9 rounded-full bg-white/25 md:hidden" />
      <header className="mt-1 flex shrink-0 items-center justify-between gap-2 py-1.5">
        <button
          type="button"
          onClick={() => setNowPlayingOpen(false)}
          className="flex h-11 w-11 items-center justify-center rounded-full text-white transition hover:bg-white/10"
          aria-label="Close Now Playing"
        >
          <ChevronDown size={26} />
        </button>

        <div className="min-w-0 text-center">
          <div className="text-[10px] font-bold uppercase tracking-widest text-white/60">
            Playing From
          </div>
          <div className="truncate text-xs font-bold text-white">
            {queue?.contextLabel || "Library"}
          </div>
        </div>

        {trackRecord ? (
          <button
            type="button"
            onClick={() => openTrackActionMenu(trackRecord)}
            className="flex h-11 w-11 shrink-0 items-center justify-center rounded-full text-white transition hover:bg-white/10"
            aria-label={`More options for ${trackRecord.title}`}
            title="More options"
          >
            <MoreHorizontal size={22} />
          </button>
        ) : (
          <div className="h-11 w-11 shrink-0" aria-hidden="true" />
        )}
      </header>

      {/* Main Content */}
      <div className="mx-auto flex w-full max-w-md flex-1 flex-col justify-between py-2 overflow-y-auto no-scrollbar">
        {/* Artwork */}
        <div className="flex flex-1 items-center justify-center py-2">
          <TrackArtwork
            artHash={artHash}
            mediaType={track?.mediaType ?? "music"}
            className="w-full max-w-[330px] aspect-square border-0 shadow-[0_24px_70px_rgba(0,0,0,0.75)]"
            iconSize={72}
            rounded="xl"
          />
        </div>

        {/* Full-Width Spotify Metadata + Controls */}
        <div className="space-y-4 pb-2">
          {/* Title, Subtitle & Favorite */}
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <h2 className="line-clamp-2 text-[22px] font-bold leading-snug tracking-tight text-white">
                {track?.title ?? "Nothing Playing"}
              </h2>
              <p className="mt-0.5 truncate text-sm font-medium text-[#A1A1AA]">
                {subtitle}
              </p>
            </div>
            {trackRecord && (
              <button
                type="button"
                onClick={() => void toggleFavorite(trackRecord.id)}
                className={`flex h-11 w-11 shrink-0 items-center justify-center rounded-full transition hover:bg-white/10 active:scale-95 ${
                  isLiked ? "text-[#EF4444]" : "text-[#A1A1AA] hover:text-white"
                }`}
                aria-label={isLiked ? "Remove from Liked Songs" : "Add to Liked Songs"}
                aria-pressed={isLiked}
              >
                <Heart size={22} className={isLiked ? "fill-[#EF4444]" : ""} />
              </button>
            )}
          </div>

          {/* Scrubber + Optional Chapter Bar */}
          <div>
            {usingChapterScrub && activeChapter && (
              <button
                type="button"
                onClick={openChaptersForCurrent}
                className="mb-1.5 flex w-full items-center justify-between gap-2 text-left"
              >
                <span className="flex min-w-0 items-center gap-1 text-xs font-semibold text-[#F87171]">
                  <span className="truncate">
                    {formatChapterDisplay(activeChapter)}
                  </span>
                  <ChevronRight size={14} className="shrink-0" />
                </span>
                <span className="shrink-0 text-[11px] tabular-nums text-[#A1A1AA]">
                  {formatTime(displayPositionMs)} / {formatTime(totalBookDur)}
                </span>
              </button>
            )}

            <input
              type="range"
              min={0}
              max={sliderMax}
              value={sliderVal}
              disabled={!track || sliderMax <= 1}
              onChange={(e) => {
                const v = Number(e.target.value);
                void seek(usingChapterScrub ? chapterStartMs + v : v);
              }}
              style={{ "--marcy-progress": `${progressPct}%` } as CSSProperties}
              className="marcy-slider min-h-[44px] w-full"
              aria-label={
                usingChapterScrub ? "Seek chapter position" : "Seek track position"
              }
            />

            <div className="flex justify-between text-[11px] font-medium tabular-nums text-[#A1A1AA]">
              <span>
                {formatTime(usingChapterScrub ? chapterPosMs : displayPositionMs)}
              </span>
              <span>
                {usingChapterScrub
                  ? `-${formatTime(chapterRemMs)}`
                  : formatTime(totalBookDur)}
              </span>
            </div>
          </div>

          {/* Primary Transport Bar */}
          <div className="flex items-center justify-between">
            {isBook ? (
              <>
                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void skipBy(-15_000)}
                  className="flex h-12 w-12 flex-col items-center justify-center rounded-full text-white/85 transition hover:bg-white/10 active:scale-95 disabled:opacity-40"
                  aria-label="Rewind 15 seconds"
                >
                  <RotateCcw size={21} />
                  <span className="text-[9px] font-bold">15</span>
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void previousChapter()}
                  className="flex h-14 w-14 items-center justify-center rounded-full text-white transition hover:bg-white/10 active:scale-95 disabled:opacity-40"
                  aria-label="Previous chapter"
                >
                  <SkipBack size={28} className="fill-current" />
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void togglePlayPause()}
                  className="flex h-16 w-16 items-center justify-center rounded-full bg-white text-black shadow-[0_8px_28px_rgba(0,0,0,0.5)] transition hover:scale-[1.03] active:scale-95 disabled:opacity-40"
                  aria-label={isPlaying ? "Pause" : "Play"}
                >
                  {isPlaying ? (
                    <Pause size={28} className="fill-black" />
                  ) : (
                    <Play size={28} className="ml-0.5 fill-black" />
                  )}
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void nextChapter()}
                  className="flex h-14 w-14 items-center justify-center rounded-full text-white transition hover:bg-white/10 active:scale-95 disabled:opacity-40"
                  aria-label="Next chapter"
                >
                  <SkipForward size={28} className="fill-current" />
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void skipBy(30_000)}
                  className="flex h-12 w-12 flex-col items-center justify-center rounded-full text-white/85 transition hover:bg-white/10 active:scale-95 disabled:opacity-40"
                  aria-label="Forward 30 seconds"
                >
                  <RotateCw size={21} />
                  <span className="text-[9px] font-bold">30</span>
                </button>
              </>
            ) : (
              <>
                <button
                  type="button"
                  onClick={() => void toggleShuffle()}
                  className={`relative flex h-12 w-12 items-center justify-center rounded-full transition ${
                    shuffleEnabled
                      ? "text-[#EF4444]"
                      : "text-[#A1A1AA] hover:text-white"
                  }`}
                  aria-label="Shuffle"
                  aria-pressed={shuffleEnabled}
                >
                  <Shuffle size={20} />
                  {shuffleEnabled && (
                    <span
                      aria-hidden="true"
                      className="absolute bottom-1.5 h-1 w-1 rounded-full bg-[#EF4444]"
                    />
                  )}
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void previous()}
                  className="flex h-14 w-14 items-center justify-center rounded-full text-white transition hover:bg-white/10 active:scale-95 disabled:opacity-40"
                  aria-label="Previous"
                >
                  <SkipBack size={28} className="fill-current" />
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void togglePlayPause()}
                  className="flex h-16 w-16 items-center justify-center rounded-full bg-white text-black shadow-[0_8px_28px_rgba(0,0,0,0.5)] transition hover:scale-[1.03] active:scale-95 disabled:opacity-40"
                  aria-label={isPlaying ? "Pause" : "Play"}
                >
                  {isPlaying ? (
                    <Pause size={28} className="fill-black" />
                  ) : (
                    <Play size={28} className="ml-0.5 fill-black" />
                  )}
                </button>

                <button
                  type="button"
                  disabled={!track}
                  onClick={() => void next()}
                  className="flex h-14 w-14 items-center justify-center rounded-full text-white transition hover:bg-white/10 active:scale-95 disabled:opacity-40"
                  aria-label="Next"
                >
                  <SkipForward size={28} className="fill-current" />
                </button>

                <button
                  type="button"
                  onClick={() => void cycleRepeat()}
                  className={`relative flex h-12 w-12 items-center justify-center rounded-full transition ${
                    repeatMode !== "off"
                      ? "text-[#EF4444]"
                      : "text-[#A1A1AA] hover:text-white"
                  }`}
                  aria-label={`Repeat ${repeatMode}`}
                >
                  {repeatMode === "one" ? (
                    <Repeat1 size={20} />
                  ) : (
                    <Repeat size={20} />
                  )}
                  {repeatMode !== "off" && (
                    <span
                      aria-hidden="true"
                      className="absolute bottom-1.5 h-1 w-1 rounded-full bg-[#EF4444]"
                    />
                  )}
                </button>
              </>
            )}
          </div>

          {/* Clean Single-Line Utility Bar */}
          {isBook ? (
            <div className="flex items-center justify-between pt-1">
              <button
                type="button"
                onClick={() => setAudioSettingsOpen(true)}
                className="flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#F87171] transition hover:bg-white/10"
              >
                <Gauge size={16} />
                <span>{formatSpeed(speed)}</span>
              </button>

              <button
                type="button"
                onClick={openChaptersForCurrent}
                className="flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
              >
                <BookOpen size={16} />
                <span>Chapters</span>
              </button>

              <button
                type="button"
                onClick={() => setAudioSettingsOpen(true)}
                className="flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
              >
                <SlidersHorizontal size={16} />
                <span>EQ</span>
              </button>

              <button
                type="button"
                onClick={() => setQueueOpen(true)}
                className="flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
              >
                <ListOrdered size={16} />
                <span>Queue{upNextCount > 0 ? ` (${upNextCount})` : ""}</span>
              </button>
            </div>
          ) : (
            <div className="grid grid-cols-3 items-center pt-1">
              <button
                type="button"
                onClick={() => setAudioSettingsOpen(true)}
                className="justify-self-start flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
              >
                <SlidersHorizontal size={16} />
                <span>EQ</span>
              </button>

              <button
                type="button"
                onClick={() => setQueueOpen(true)}
                className="justify-self-center flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
              >
                <ListOrdered size={16} />
                <span>Queue{upNextCount > 0 ? ` (${upNextCount})` : ""}</span>
              </button>

              <button
                type="button"
                disabled={!track}
                onClick={() => setLyricsOpen(true)}
                className="justify-self-end flex h-10 items-center gap-1.5 rounded-full px-3 text-xs font-semibold whitespace-nowrap text-[#A1A1AA] transition hover:bg-white/10 hover:text-white disabled:opacity-40"
              >
                <Mic2 size={16} />
                <span>Lyrics</span>
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
