import {
  Pause,
  Play,
  RotateCcw,
  RotateCw,
  SkipBack,
  SkipForward,
} from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import { formatTime } from "../../utils/format";
import { TrackArtwork } from "../common/TrackArtwork";

export function SubSheetMiniTransport() {
  const playback = useMarcyStore((s) => s.playback);
  const tracksByUri = useMarcyStore((s) => s.tracksByUri);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);

  const togglePlayPause = useMarcyStore((s) => s.togglePlayPause);
  const next = useMarcyStore((s) => s.next);
  const previous = useMarcyStore((s) => s.previous);
  const skipBy = useMarcyStore((s) => s.skipBy);

  const track = playback?.currentTrack ?? null;
  if (!track) return null;

  const isBook = track.mediaType === "audiobook";
  const isPlaying = playback?.status === "playing";
  const dur =
    (playback?.durationMs ?? 0) > 0
      ? playback!.durationMs
      : track.durationMs ?? 0;
  const pct = dur > 0 ? Math.min(1, Math.max(0, displayPositionMs / dur)) : 0;
  const artHash = tracksByUri[track.uri]?.artHash ?? null;

  return (
    <div className="relative shrink-0 border-t border-[#2A1619] bg-[#0B0708]/95 backdrop-blur-md">
      {/* GPU-accelerated thin progress line */}
      <div className="h-[2px] w-full overflow-hidden bg-white/10">
        <div
          className="h-full w-full origin-left bg-[#EF4444]"
          style={{ transform: `scaleX(${pct})` }}
        />
      </div>

      <div className="flex min-h-[60px] items-center gap-3 px-4 py-2">
        <TrackArtwork
          artHash={artHash}
          mediaType={track.mediaType}
          className="h-10 w-10 shrink-0"
          rounded="md"
          isPlaying={isPlaying}
        />

        <div className="min-w-0 flex-1">
          <div className="truncate text-xs font-bold text-white">
            {track.title}
          </div>
          <div className="truncate text-[11px] tabular-nums text-[#A1A1AA]">
            {track.artist || "Unknown Artist"} · {formatTime(displayPositionMs)}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {isBook ? (
            <button
              type="button"
              onClick={() => void skipBy(-15_000)}
              className="flex h-11 w-11 items-center justify-center rounded-full text-white/85 transition hover:bg-white/10"
              aria-label="Rewind 15 seconds"
            >
              <RotateCcw size={18} />
            </button>
          ) : (
            <button
              type="button"
              onClick={() => void previous()}
              className="flex h-11 w-11 items-center justify-center rounded-full text-white/85 transition hover:bg-white/10"
              aria-label="Previous track"
            >
              <SkipBack size={18} className="fill-current" />
            </button>
          )}

          <button
            type="button"
            onClick={() => void togglePlayPause()}
            className="flex h-11 w-11 items-center justify-center rounded-full bg-white text-black shadow transition hover:scale-105 active:scale-95"
            aria-label={isPlaying ? "Pause" : "Play"}
          >
            {isPlaying ? (
              <Pause size={18} className="fill-black" />
            ) : (
              <Play size={18} className="ml-0.5 fill-black" />
            )}
          </button>

          {isBook ? (
            <button
              type="button"
              onClick={() => void skipBy(30_000)}
              className="flex h-11 w-11 items-center justify-center rounded-full text-white/85 transition hover:bg-white/10"
              aria-label="Forward 30 seconds"
            >
              <RotateCw size={18} />
            </button>
          ) : (
            <button
              type="button"
              onClick={() => void next()}
              className="flex h-11 w-11 items-center justify-center rounded-full text-white/85 transition hover:bg-white/10"
              aria-label="Next track"
            >
              <SkipForward size={18} className="fill-current" />
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
