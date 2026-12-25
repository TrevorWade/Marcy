/**
 * Sleep Timer modal (`z-[76]`) and always-mounted timer ticker driver.
 *
 * Layering:
 * - Renders at the top of the player modal/sheet stack (`z-[76]`), above
 *   `NowPlayingSheet` (`z-50`), all `z-[60]` sheets/modals (`AudioSettingsModal`,
 *   `QueueDrawer`, `ChaptersBookmarksDrawer`, `LyricsDrawer`),
 *   `DiagnosticsModal` (`z-[70]`), and `CarModeOverlay` (`z-[72]`).
 * - Clicking the backdrop dismisses the modal; inner card stops click propagation.
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap` inside `SleepTimerModalContent`.
 *
 * Cross-layer callers/consumers:
 * - Reads/writes `mode`, `remainingSec`, `modalOpen`, `startDuration`,
 *   `startEndOfTrack`, `startEndOfChapter`, and `cancel` from `useSleepTimerStore`.
 * - Drives `tickSleepTimer()` every `500` ms while `mode !== "off"` even when
 *   the modal itself is closed (so the timer continues counting down in the
 *   background).
 * - Checks `useMarcyStore` for current track presence and audiobook chapters to
 *   gate the "End of current chapter" option.
 */
import { useEffect, useRef } from "react";
import { BookOpen, Clock, Moon, Music, X } from "lucide-react";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import {
  formatSleepCountdown,
  tickSleepTimer,
  useSleepTimerStore,
} from "../../store/useSleepTimerStore";

/** Quick duration sleep-timer presets in minutes. */
const DURATION_PRESETS = [5, 10, 15, 30, 45, 60];

/**
 * Always-mounted host for the sleep timer interval and modal portal.
 * Runs the 500ms `tickSleepTimer` loop whenever `mode !== "off"`, and mounts
 * `SleepTimerModalContent` only while `modalOpen` is true.
 */
export function SleepTimerModal() {
  const mode = useSleepTimerStore((s) => s.mode);
  const modalOpen = useSleepTimerStore((s) => s.modalOpen);

  // Run the lightweight timer tick only while a sleep timer is active
  useEffect(() => {
    if (mode === "off") return;
    tickSleepTimer();
    const id = window.setInterval(tickSleepTimer, 500);
    return () => window.clearInterval(id);
  }, [mode]);

  if (!modalOpen) return null;
  return <SleepTimerModalContent />;
}

/**
 * Dialog body for selecting or cancelling a sleep timer (`z-[76]`).
 * Renders bottom-sheet style on mobile and centered modal card on `md+`.
 */
function SleepTimerModalContent() {
  const mode = useSleepTimerStore((s) => s.mode);
  const remainingSec = useSleepTimerStore((s) => s.remainingSec);
  const setModalOpen = useSleepTimerStore((s) => s.setModalOpen);
  const startDuration = useSleepTimerStore((s) => s.startDuration);
  const startEndOfTrack = useSleepTimerStore((s) => s.startEndOfTrack);
  const startEndOfChapter = useSleepTimerStore((s) => s.startEndOfChapter);
  const cancel = useSleepTimerStore((s) => s.cancel);

  const track = useMarcyStore((s) => s.playback?.currentTrack ?? null);
  const currentChapters = useMarcyStore((s) => s.currentChapters);

  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(true, dialogRef, () => setModalOpen(false));

  const isBookWithChapters =
    track?.mediaType === "audiobook" && currentChapters.length > 0;

  return (
    <div
      className="fixed inset-0 z-[76] flex items-end justify-center bg-black/75 backdrop-blur-sm md:items-center md:p-6"
      onClick={() => setModalOpen(false)}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label="Sleep Timer"
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-sm overflow-hidden rounded-t-3xl border border-[#2A1619] bg-[#0B0708] pb-safe text-white shadow-2xl md:rounded-3xl md:pb-0"
      >
        <div className="mx-auto mt-2.5 h-1 w-10 rounded-full bg-white/20 md:hidden" />

        <div className="flex items-center justify-between border-b border-[#2A1619] px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Moon
              size={18}
              className={mode !== "off" ? "text-warning-soft" : "text-[#EF4444]"}
            />
            <h2 className="text-base font-bold text-white">Sleep Timer</h2>
          </div>
          <button
            type="button"
            onClick={() => setModalOpen(false)}
            className="flex h-10 w-10 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
            aria-label="Close Sleep Timer"
          >
            <X size={19} />
          </button>
        </div>

        <div className="space-y-3 p-4">
          {mode !== "off" && (
            <div className="flex items-center justify-between rounded-2xl border border-warning/40 bg-[#1B1408] px-4 py-3 text-xs">
              <span className="font-semibold text-warning-soft">
                {mode === "duration"
                  ? `Fading out in ${formatSleepCountdown(remainingSec)}`
                  : mode === "end_of_chapter"
                    ? "Pausing at end of chapter"
                    : "Pausing at end of track"}
              </span>
              <button
                type="button"
                onClick={cancel}
                className="min-h-[34px] rounded-lg bg-white/10 px-3 font-bold text-white hover:bg-white/20"
              >
                Turn Off
              </button>
            </div>
          )}

          <div className="grid grid-cols-3 gap-2">
            {DURATION_PRESETS.map((mins) => (
              <button
                key={mins}
                type="button"
                onClick={() => startDuration(mins)}
                className="flex min-h-[48px] items-center justify-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#110C0D] text-sm font-semibold text-white transition hover:border-warning/60 hover:bg-[#19130C]"
              >
                <Clock size={14} className="text-warning-soft" />
                <span>{mins}m</span>
              </button>
            ))}
          </div>

          <div className="space-y-2 pt-1">
            <button
              type="button"
              disabled={!track}
              onClick={startEndOfTrack}
              className="flex min-h-[48px] w-full items-center gap-3 rounded-xl border border-[#2A1619] bg-[#110C0D] px-4 text-sm font-semibold text-white transition hover:bg-[#161012] disabled:opacity-40"
            >
              <Music size={17} className="text-[#F87171]" />
              <span>End of current track</span>
            </button>

            {isBookWithChapters && (
              <button
                type="button"
                onClick={startEndOfChapter}
                className="flex min-h-[48px] w-full items-center gap-3 rounded-xl border border-[#2A1619] bg-[#110C0D] px-4 text-sm font-semibold text-white transition hover:bg-[#161012]"
              >
                <BookOpen size={17} className="text-[#F87171]" />
                <span>End of current chapter</span>
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
