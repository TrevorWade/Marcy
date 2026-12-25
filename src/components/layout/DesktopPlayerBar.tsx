/**
 * @file DesktopPlayerBar.tsx
 *
 * Desktop-only bottom transport bar (`hidden md:grid h-[88px]`) in Marcy's
 * responsive shell. Paired with `Sidebar` at `md+`; mobile replaces both
 * with `MiniPlayer` and `BottomNav`.
 *
 * Cross-layer connections:
 * - Reads structural playback state, chapters, queue counts, track metadata,
 *   and favorites from `useMarcyStore`.
 * - Subscribes to `displayPositionMs` from `usePlaybackClockStore` (updated on
 *   a 100 ms interval by `useMarcyStore.init()`) to isolate high-frequency
 *   scrubber/time ticks from the rest of the app shell.
 * - Reads `mode` / `remainingSec` and opens the sleep timer modal via
 *   `useSleepTimerStore`.
 * - Opens `TrackActionMenu`, `NowPlaying`, `LyricsDrawer`, `QueueDrawer`,
 *   `ChaptersBookmarksDrawer`, and `AudioSettingsModal` through store actions.
 *
 * Critical invariants:
 * - For audiobooks with an active chapter, the scrubber and elapsed/remaining
 *   readouts operate in chapter-relative milliseconds (`chStart`..`chEnd`),
 *   converting back to absolute track ms (`chStart + v`) when calling `seek()`.
 * - `--marcy-progress` CSS custom property drives the filled slider track
 *   percentage for both seek and volume sliders.
 */

import { type CSSProperties, useMemo } from "react";
import {
  BookOpen,
  Heart,
  ListOrdered,
  Maximize2,
  Mic2,
  Moon,
  MoreHorizontal,
  Pause,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  SlidersHorizontal,
  Volume2,
  VolumeX,
} from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import {
  formatSleepCountdown,
  useSleepTimerStore,
} from "../../store/useSleepTimerStore";
import { findActiveChapter, formatChapterDisplay } from "../../utils/chapters";
import { formatSpeed, formatTime } from "../../utils/format";
import { TrackArtwork } from "../common/TrackArtwork";

/**
 * Three-column desktop transport bar: active track info & actions (left),
 * shuffle/skip/play/repeat controls & scrubber (center), and chapters/lyrics/
 * queue/sleep/EQ/volume utilities (right).
 */
export function DesktopPlayerBar() {
  const playback = useMarcyStore((s) => s.playback);
  const currentChapters = useMarcyStore((s) => s.currentChapters);
  const queue = useMarcyStore((s) => s.queue);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  // Subscribe to the isolated clock store so 100 ms position ticks only
  // re-render clock consumers instead of the full useMarcyStore tree.
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);
  const sleepMode = useSleepTimerStore((s) => s.mode);
  const sleepRemainingSec = useSleepTimerStore((s) => s.remainingSec);
  const setSleepModalOpen = useSleepTimerStore((s) => s.setModalOpen);

  const togglePlayPause = useMarcyStore((s) => s.togglePlayPause);
  const toggleFavorite = useMarcyStore((s) => s.toggleFavorite);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);
  const nextChapter = useMarcyStore((s) => s.nextChapter);
  const previousChapter = useMarcyStore((s) => s.previousChapter);
  const seek = useMarcyStore((s) => s.seek);
  const toggleShuffle = useMarcyStore((s) => s.toggleShuffle);
  const cycleRepeat = useMarcyStore((s) => s.cycleRepeat);
  const setVolume = useMarcyStore((s) => s.setVolume);
  const toggleMute = useMarcyStore((s) => s.toggleMute);

  const setNowPlayingOpen = useMarcyStore((s) => s.setNowPlayingOpen);
  const setQueueOpen = useMarcyStore((s) => s.setQueueOpen);
  const setLyricsOpen = useMarcyStore((s) => s.setLyricsOpen);
  const setAudioSettingsOpen = useMarcyStore((s) => s.setAudioSettingsOpen);
  const openChaptersForCurrent = useMarcyStore((s) => s.openChaptersForCurrent);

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
  // Prefer live playback snapshot duration; fall back to indexed track metadata
  // before the backend reports a duration for the newly loaded file.
  const dur =
    (playback?.durationMs ?? 0) > 0
      ? playback!.durationMs
      : track?.durationMs ?? 0;
  const upNextCount =
    (queue?.userQueue.length ?? 0) + (queue?.contextQueue.length ?? 0);
  const trackRecord = track ? tracksByUri[track.uri] ?? null : null;
  const artHash = trackRecord?.artHash ?? null;
  const isLiked = trackRecord ? Boolean(favoriteTrackIds[trackRecord.id]) : false;
  const speed = playback?.speed ?? 1;
  const eqEnabled = Boolean(playback?.eq.enabled);
  const volume = playback?.volume ?? 1;

  // When an audiobook has chapters, scope the scrubber to the active chapter
  // (0..chDur) and display remaining chapter time as a negative countdown.
  // onChange maps the slider value back to track-absolute ms via `chStart + v`.
  const usingChapterScrub = Boolean(isBook && activeChapter);
  const chStart = activeChapter?.startMs ?? 0;
  const chEnd =
    activeChapter && activeChapter.endMs > chStart ? activeChapter.endMs : dur;
  const chDur = Math.max(1, chEnd - chStart);
  const chPos = Math.min(chDur, Math.max(0, displayPositionMs - chStart));
  const chRem = Math.max(0, chDur - chPos);

  const sliderMax = usingChapterScrub ? chDur : Math.max(1, dur);
  const sliderVal = usingChapterScrub ? chPos : Math.min(displayPositionMs, Math.max(1, dur));
  const progressPct = Math.min(100, Math.max(0, (sliderVal / sliderMax) * 100));

  return (
    <footer className="hidden md:grid h-[88px] shrink-0 grid-cols-[minmax(220px,1fr)_minmax(340px,1.4fr)_minmax(240px,1fr)] items-center gap-4 border-t border-[#2A1619] bg-[#0B0708] px-5">
      {/* Left: Now Playing Info */}
      <div className="flex min-w-0 items-center gap-3">
        {track ? (
          <>
            <button
              type="button"
              onClick={() => setNowPlayingOpen(true)}
              className="group relative shrink-0"
              title="Open full-screen Now Playing"
              aria-label="Open full-screen Now Playing"
            >
              <TrackArtwork
                artHash={artHash}
                mediaType={track.mediaType}
                className="h-14 w-14"
                rounded="lg"
                isPlaying={isPlaying}
              />
              <span className="absolute inset-0 flex items-center justify-center rounded-lg bg-black/55 opacity-0 transition group-hover:opacity-100">
                <Maximize2 size={16} className="text-white" />
              </span>
            </button>
            <div className="min-w-0 flex-1">
              <button
                type="button"
                onClick={() => setNowPlayingOpen(true)}
                className="block w-full truncate text-left text-sm font-semibold text-white hover:text-[#F87171]"
              >
                {track.title}
              </button>
              <div className="truncate text-xs text-[#A1A1AA]">
                {activeChapter
                  ? formatChapterDisplay(activeChapter)
                  : track.artist || track.album || "Unknown Artist"}
              </div>
            </div>
            {trackRecord && (
              <>
                <button
                  type="button"
                  onClick={() => void toggleFavorite(trackRecord.id)}
                  className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-full transition hover:bg-white/10 ${
                    isLiked ? "text-[#EF4444]" : "text-[#A1A1AA] hover:text-white"
                  }`}
                  aria-label={isLiked ? "Remove from Liked Songs" : "Add to Liked Songs"}
                  aria-pressed={isLiked}
                  title={isLiked ? "Unlike" : "Like"}
                >
                  <Heart size={17} className={isLiked ? "fill-[#EF4444]" : ""} />
                </button>
                <button
                  type="button"
                  onClick={() => openTrackActionMenu(trackRecord)}
                  className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
                  aria-label={`More options for ${trackRecord.title}`}
                  title="More options"
                >
                  <MoreHorizontal size={17} />
                </button>
              </>
            )}
          </>
        ) : (
          <div className="text-xs text-[#A1A1AA]">
            Nothing playing yet — pick a song or hit True Shuffle All.
          </div>
        )}
      </div>

      {/* Center: Transport + Scrubber */}
      <div className="flex flex-col items-center gap-1.5">
        <div className="flex items-center gap-3">
          <button
            type="button"
            onClick={() => void toggleShuffle()}
            className={`relative flex h-9 w-9 items-center justify-center rounded-full transition ${
              shuffleEnabled
                ? "text-[#EF4444] bg-[#991B1B]/20"
                : "text-[#A1A1AA] hover:text-white"
            }`}
            title="Toggle Fisher-Yates Shuffle"
            aria-label="Shuffle"
            aria-pressed={shuffleEnabled}
          >
            <Shuffle size={17} />
            {shuffleEnabled && (
              <span
                aria-hidden="true"
                className="absolute bottom-1 h-1 w-1 rounded-full bg-[#EF4444]"
              />
            )}
          </button>

          <button
            type="button"
            disabled={!track}
            onClick={() => void previousChapter()}
            className="flex h-10 w-10 items-center justify-center rounded-full text-white transition hover:bg-white/10 disabled:opacity-40"
            aria-label={isBook ? "Previous chapter" : "Previous track"}
          >
            <SkipBack size={20} className="fill-current" />
          </button>

          <button
            type="button"
            disabled={!track}
            onClick={() => void togglePlayPause()}
            className="flex h-11 w-11 items-center justify-center rounded-full bg-white text-black shadow-md transition hover:scale-105 active:scale-95 disabled:opacity-40"
            aria-label={isPlaying ? "Pause" : "Play"}
          >
            {isPlaying ? (
              <Pause size={20} className="fill-black" />
            ) : (
              <Play size={20} className="ml-0.5 fill-black" />
            )}
          </button>

          <button
            type="button"
            disabled={!track}
            onClick={() => void nextChapter()}
            className="flex h-10 w-10 items-center justify-center rounded-full text-white transition hover:bg-white/10 disabled:opacity-40"
            aria-label={isBook ? "Next chapter" : "Next track"}
          >
            <SkipForward size={20} className="fill-current" />
          </button>

          <button
            type="button"
            onClick={() => void cycleRepeat()}
            className={`relative flex h-9 w-9 items-center justify-center rounded-full transition ${
              repeatMode !== "off"
                ? "text-[#EF4444] bg-[#991B1B]/20"
                : "text-[#A1A1AA] hover:text-white"
            }`}
            title={`Repeat: ${repeatMode}`}
            aria-label={`Repeat ${repeatMode}`}
          >
            {repeatMode === "one" ? <Repeat1 size={17} /> : <Repeat size={17} />}
            {repeatMode !== "off" && (
              <span
                aria-hidden="true"
                className="absolute bottom-1 h-1 w-1 rounded-full bg-[#EF4444]"
              />
            )}
          </button>
        </div>

        <div className="flex w-full max-w-xl items-center gap-2.5 text-[11px] tabular-nums text-[#A1A1AA]">
          <span className="w-12 text-right">
            {formatTime(usingChapterScrub ? chPos : displayPositionMs)}
          </span>
          <input
            type="range"
            min={0}
            max={sliderMax}
            value={sliderVal}
            disabled={!track || sliderMax <= 1}
            onChange={(e) => {
              const v = Number(e.target.value);
              void seek(usingChapterScrub ? chStart + v : v);
            }}
            style={{ "--marcy-progress": `${progressPct}%` } as CSSProperties}
            className="marcy-slider flex-1"
            aria-label="Seek position"
          />
          <span className="w-12">
            {usingChapterScrub ? `-${formatTime(chRem)}` : formatTime(dur)}
          </span>
        </div>
      </div>

      {/* Right: Chapters, Lyrics, Queue, EQ/Speed, Volume */}
      <div className="flex items-center justify-end gap-1.5">
        {isBook && (
          <button
            type="button"
            onClick={openChaptersForCurrent}
            className="flex h-10 items-center gap-1.5 rounded-lg border border-[#2A1619] bg-[#161012] px-2.5 text-xs font-semibold text-[#F87171] transition hover:bg-[#231417]"
            title="Chapters & Bookmarks"
            aria-label="Audiobook chapters and bookmarks"
          >
            <BookOpen size={16} />
            <span className="hidden lg:inline">Chapters</span>
          </button>
        )}

        <button
          type="button"
          disabled={!track}
          onClick={() => setLyricsOpen(true)}
          className="flex h-10 w-10 items-center justify-center rounded-lg text-[#A1A1AA] transition hover:bg-[#161012] hover:text-white disabled:opacity-40"
          title="Time-Synced Lyrics"
          aria-label="Lyrics"
        >
          <Mic2 size={18} />
        </button>

        <button
          type="button"
          onClick={() => setQueueOpen(true)}
          className="relative flex h-10 w-10 items-center justify-center rounded-lg text-[#A1A1AA] transition hover:bg-[#161012] hover:text-white"
          title="Up Next Queue"
          aria-label="Queue"
        >
          <ListOrdered size={18} />
          {upNextCount > 0 && (
            <span className="absolute -top-0.5 -right-0.5 rounded-full bg-[#B91C1C] px-1 text-[9px] font-bold text-white">
              {upNextCount > 99 ? "99+" : upNextCount}
            </span>
          )}
        </button>

        <button
          type="button"
          onClick={() => setSleepModalOpen(true)}
          className={`flex h-10 items-center gap-1 rounded-lg px-2 text-xs font-semibold transition hover:bg-[#161012] ${
            sleepMode !== "off"
              ? "text-warning-soft"
              : "text-[#A1A1AA] hover:text-white"
          }`}
          title="Sleep Timer"
          aria-label="Sleep Timer"
        >
          <Moon size={16} />
          {sleepMode === "duration" && (
            <span className="tabular-nums">
              {formatSleepCountdown(sleepRemainingSec)}
            </span>
          )}
        </button>

        <button
          type="button"
          onClick={() => setAudioSettingsOpen(true)}
          className={`relative flex h-10 items-center gap-1 rounded-lg px-2 text-xs font-semibold transition hover:bg-[#161012] ${
            eqEnabled || Math.abs(speed - 1) > 0.01
              ? "text-[#F87171]"
              : "text-[#A1A1AA] hover:text-white"
          }`}
          title="10-Band EQ, Crossfade & Speed"
          aria-label="EQ and Speed"
        >
          <SlidersHorizontal size={17} />
          {Math.abs(speed - 1) > 0.01 && (
            <span className="tabular-nums">{formatSpeed(speed)}</span>
          )}
        </button>

        <div className="ml-1 hidden lg:flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => void toggleMute()}
            className="flex h-9 w-9 items-center justify-center rounded-lg text-[#A1A1AA] transition hover:bg-[#161012] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
            aria-label={volume <= 0.001 ? "Unmute" : "Mute"}
            title={volume <= 0.001 ? "Unmute (M)" : "Mute (M)"}
          >
            {volume <= 0.001 ? <VolumeX size={16} /> : <Volume2 size={16} />}
          </button>
          <input
            type="range"
            min={0}
            max={1}
            step={0.02}
            value={volume}
            onChange={(e) => void setVolume(Number(e.target.value))}
            style={{ "--marcy-progress": `${Math.round(volume * 100)}%` } as CSSProperties}
            className="marcy-slider w-20"
            aria-label="Volume"
          />
        </div>
      </div>
    </footer>
  );
}
