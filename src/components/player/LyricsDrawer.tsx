/**
 * Time-synced and plain lyrics drawer (`z-[60]`).
 *
 * Layering:
 * - Renders at `z-[60]` above `NowPlayingSheet` (`z-50`) and below
 *   `DiagnosticsModal` (`z-[70]`), `CarModeOverlay` (`z-[72]`), and
 *   `SleepTimerModal` (`z-[76]`).
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap`.
 *
 * Cross-layer callers/consumers:
 * - Opened via `useMarcyStore.setLyricsOpen(true)` (from `NowPlayingSheet`
 *   music utility bar).
 * - Resolves lyrics via `getTrackLyrics` IPC (local `.lrc`, embedded tags,
 *   LRCLIB online, or cached LRCLIB offline).
 * - Reads live playback position (`displayPositionMs`, ticked every 100ms) from
 *   `usePlaybackClockStore` and seeks on line tap via `useMarcyStore.seek`.
 * - Docks `SubSheetMiniTransport` at the bottom (in-flow `shrink-0` footer).
 *
 * Critical invariants:
 * - `fetchSeqRef` is a monotonically increasing sequence guard preventing stale
 *   async lyric fetches from overwriting a newer track or manual refresh.
 * - `programmaticScrollRef` suppresses `onWheel` / `onTouchMove` from clearing
 *   `autoScroll` during the 350ms smooth-scroll window triggered by line changes.
 * - `activeLineIdx` uses a linear scan with early `break` (timestamps are
 *   pre-adjusted for LRC `offsetMs` in `lrc.rs`) and a +150ms lookahead buffer.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  Loader2,
  Mic2,
  RefreshCw,
  Sparkles,
  X,
} from "lucide-react";
import {
  type LyricsResult,
  type LyricsSource,
  getTrackLyrics,
} from "../../api/lyrics";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { usePlaybackClockStore } from "../../store/usePlaybackClockStore";
import { SubSheetMiniTransport } from "./SubSheetMiniTransport";

/** Maps the backend `LyricsSource` discriminant to its compact header badge label. */
function sourceBadgeLabel(source: LyricsSource): string {
  switch (source) {
    case "localLrc":
      return "Local .lrc";
    case "embedded":
      return "Embedded Tag";
    case "lrclib":
      return "LRCLIB";
    case "lrclibCached":
      return "LRCLIB (Offline Cache)";
    default:
      return "No Lyrics";
  }
}

/**
 * Outer shell that mounts `LyricsDrawerContent` only while `lyricsOpen` is true.
 */
export function LyricsDrawer() {
  const open = useMarcyStore((s) => s.lyricsOpen);
  if (!open) return null;
  return <LyricsDrawerContent />;
}

/**
 * Active content for the Lyrics drawer (`z-[60]`). Handles synced line lookup,
 * tap-to-seek, auto-scroll pause/resume on user scrolling, and force-refresh.
 */
function LyricsDrawerContent() {
  const playback = useMarcyStore((s) => s.playback);
  const displayPositionMs = usePlaybackClockStore((s) => s.displayPositionMs);
  const setLyricsOpen = useMarcyStore((s) => s.setLyricsOpen);
  const seek = useMarcyStore((s) => s.seek);

  const [lyrics, setLyrics] = useState<LyricsResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [errMsg, setErrMsg] = useState<string | null>(null);
  const [autoScroll, setAutoScroll] = useState(true);

  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const lineRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const programmaticScrollRef = useRef(false);
  const fetchSeqRef = useRef(0);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, () => setLyricsOpen(false));

  const track = playback?.currentTrack ?? null;

  /**
   * Fetches lyrics for the current track, guarded by `fetchSeqRef` so slow
   * responses from an earlier track or superseded request are discarded.
   */
  const fetchLyrics = async (forceRefresh = false) => {
    if (!track) return;
    const seq = ++fetchSeqRef.current;
    setLoading(true);
    setErrMsg(null);
    try {
      const res = await getTrackLyrics({
        trackUri: track.uri,
        title: track.title,
        artist: track.artist,
        album: track.album,
        durationMs: track.durationMs,
        mediaType: track.mediaType,
        forceRefresh,
      });
      if (seq !== fetchSeqRef.current) return;
      lineRefs.current.length = res.lines.length;
      setLyrics(res);
      setAutoScroll(true);
    } catch (err) {
      if (seq !== fetchSeqRef.current) return;
      setErrMsg(err instanceof Error ? err.message : String(err));
    } finally {
      if (seq === fetchSeqRef.current) {
        setLoading(false);
      }
    }
  };

  // Cancel any in-flight fetch on track change or unmount by bumping fetchSeqRef.
  useEffect(() => {
    if (!track?.uri) return;
    setLyrics(null);
    lineRefs.current.length = 0;
    void fetchLyrics(false);
    return () => {
      fetchSeqRef.current += 1;
    };
  }, [track?.uri]);

  // Linear scan with early break over ordered lyric timestamps (ms) to find
  // the last line at or before playback position + 150ms lookahead.
  const activeLineIdx = useMemo(() => {
    if (!lyrics?.synced || lyrics.lines.length === 0) return -1;
    // lrc.rs already adjusts every line.timeMs by offsetMs during parsing.
    const effectiveMs = displayPositionMs;
    let active = -1;
    for (let i = 0; i < lyrics.lines.length; i += 1) {
      if (lyrics.lines[i].timeMs <= effectiveMs + 150) {
        active = i;
      } else {
        break;
      }
    }
    return active;
  }, [lyrics, displayPositionMs]);

  // Smooth-scroll the active synced line to vertical center while temporarily
  // shielding onWheel/onTouchMove from treating this scroll as manual input.
  useEffect(() => {
    if (!autoScroll || activeLineIdx < 0) return;
    const el = lineRefs.current[activeLineIdx];
    const container = scrollContainerRef.current;
    if (!el || !container) return;

    programmaticScrollRef.current = true;
    const top =
      el.offsetTop - container.clientHeight / 2 + el.clientHeight / 2;
    container.scrollTo({
      top: Math.max(0, top),
      behavior: "smooth",
    });
    const timer = window.setTimeout(() => {
      programmaticScrollRef.current = false;
    }, 350);
    return () => window.clearTimeout(timer);
  }, [autoScroll, activeLineIdx]);

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Time-Synced Lyrics"
      className="fixed inset-0 z-[60] flex flex-col bg-gradient-to-b from-[#2A090D] via-[#0B0405] to-[#000000] pt-safe pb-safe text-white"
    >
      {/* Header */}
      <header className="flex shrink-0 items-center justify-between gap-3 border-b border-[#2A1619]/70 px-4 py-3 md:px-8">
        <button
          type="button"
          onClick={() => setLyricsOpen(false)}
          className="flex h-11 w-11 items-center justify-center rounded-full text-white hover:bg-white/10"
          aria-label="Close Lyrics"
        >
          <ChevronDown size={24} className="md:hidden" />
          <X size={20} className="hidden md:block" />
        </button>

        <div className="min-w-0 flex-1 text-center">
          <div className="truncate text-sm font-bold text-white">
            {track?.title ?? "Lyrics"}
          </div>
          <div className="flex items-center justify-center gap-2 text-xs text-[#A1A1AA]">
            <span className="truncate">{track?.artist}</span>
            {lyrics && (
              <span className="rounded-full border border-[#2A1619] bg-[#161012] px-2 py-0.5 text-[10px] font-semibold text-[#F87171]">
                {sourceBadgeLabel(lyrics.source)}
              </span>
            )}
          </div>
        </div>

        <button
          type="button"
          disabled={!track || loading}
          onClick={() => void fetchLyrics(true)}
          className="flex h-11 w-11 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white disabled:opacity-40"
          title="Reload lyrics from local .lrc or LRCLIB"
          aria-label="Reload lyrics"
        >
          <RefreshCw size={18} className={loading ? "animate-spin text-[#EF4444]" : ""} />
        </button>
      </header>

      {/* Body */}
      <div className="relative flex-1 overflow-hidden">
        <div
          ref={scrollContainerRef}
          onWheel={() => {
            if (!programmaticScrollRef.current && autoScroll) {
              setAutoScroll(false);
            }
          }}
          onTouchMove={() => {
            if (!programmaticScrollRef.current && autoScroll) {
              setAutoScroll(false);
            }
          }}
          className="mx-auto h-full max-w-3xl overflow-y-auto px-5 py-12 marcy-scroll"
        >
          {!track && (
            <div className="py-16 text-center text-sm text-[#A1A1AA]">
              Start playing a song to view time-synced lyrics.
            </div>
          )}

          {track && loading && (
            <div className="flex flex-col items-center justify-center gap-3 py-20 text-sm text-[#A1A1AA]">
              <Loader2 size={28} className="animate-spin text-[#EF4444]" />
              <span>Resolving lyrics (.lrc · embedded · LRCLIB)...</span>
            </div>
          )}

          {track && !loading && errMsg && (
            <div className="rounded-2xl border border-[#EF4444]/50 bg-[#1B0B0E] p-5 text-center text-sm text-[#F87171]">
              {errMsg}
            </div>
          )}

          {track && !loading && !errMsg && lyrics && (
            <>
              {lyrics.instrumental ? (
                <div className="flex flex-col items-center gap-3 py-20 text-center">
                  <Sparkles size={32} className="text-[#EF4444]" />
                  <div className="text-lg font-bold text-white">
                    Instrumental Track
                  </div>
                  <p className="text-xs text-[#A1A1AA]">
                    Enjoy the music — no vocals indexed for this track.
                  </p>
                </div>
              ) : lyrics.synced && lyrics.lines.length > 0 ? (
                <div className="space-y-5 pb-32 pt-10">
                  {lyrics.lines.map((line, idx) => {
                    const isActive = idx === activeLineIdx;
                    const isPast = activeLineIdx > idx;
                    return (
                      <button
                        key={`${idx}-${line.timeMs}`}
                        ref={(el) => {
                          lineRefs.current[idx] = el;
                        }}
                        type="button"
                        onClick={() => {
                          setAutoScroll(true);
                          void seek(line.timeMs);
                        }}
                        className={`block w-full rounded-xl px-2 py-1 text-left transition-all duration-200 ${
                          isActive
                            ? "scale-[1.01] text-2xl font-bold text-[#F87171] drop-shadow-[0_0_14px_rgba(239,68,68,0.35)] sm:text-3xl"
                            : isPast
                              ? "text-xl font-semibold text-white/55 hover:text-white/85 sm:text-2xl"
                              : "text-xl font-semibold text-white/75 hover:text-white sm:text-2xl"
                        }`}
                      >
                        {line.text || "♪"}
                      </button>
                    );
                  })}
                </div>
              ) : lyrics.plainLyrics ? (
                <div className="whitespace-pre-line text-lg leading-relaxed text-white/85">
                  {lyrics.plainLyrics}
                </div>
              ) : (
                <div className="flex flex-col items-center gap-3 py-20 text-center">
                  <Mic2 size={32} className="text-[#A1A1AA]" />
                  <div className="text-base font-bold text-white">
                    No Lyrics Found
                  </div>
                  <p className="max-w-sm text-xs text-[#A1A1AA]">
                    {track.mediaType === "audiobook"
                      ? "LRCLIB lookups are skipped for audiobooks unless an `.lrc` sidecar file exists."
                      : "Place a matching `.lrc` file beside this track or tap Refresh when online."}
                  </p>
                </div>
              )}
            </>
          )}
        </div>

        {!autoScroll && lyrics?.synced && (
          <div className="pointer-events-none absolute inset-x-0 bottom-6 flex justify-center">
            <button
              type="button"
              onClick={() => setAutoScroll(true)}
              className="pointer-events-auto min-h-[44px] rounded-full bg-[#B91C1C] px-5 text-xs font-bold text-white shadow-[0_8px_24px_rgba(185,28,28,0.55)] transition hover:bg-[#991B1B]"
            >
              Sync to Current Line
            </button>
          </div>
        )}
      </div>

      <SubSheetMiniTransport />
    </div>
  );
}
