/**
 * @file useSleepTimerStore.ts
 * Sleep timer state machine supporting fixed durations, end-of-track, and end-of-chapter pause.
 *
 * Cross-layer callers/consumers:
 * - Drives IPC playback actions via `playerPause` and `playerSetVolume` (`src/api/audio.ts`).
 * - Reads active playback state and writes toast notices via `useMarcyStore`.
 * - Reads live playhead (`ms`) from `usePlaybackClockStore` and resolves chapter boundaries via
 *   `findActiveChapter` (`src/utils/chapters.ts`).
 * - Controlled by `SleepTimerModal` and dismissed by `useMarcyStore.handleBack` / `closeAllDrawers`.
 *
 * Critical invariants / volume-safety design:
 * - Duration mode performs a linear fade-out during the final `FADE_WINDOW_MS` (5000 ms).
 * - Module-level `restoreTimerId` / `pendingRestoreVolume` guard against restoring volume while
 *   playback is still winding down, and flush immediately if the user starts a new timer or cancels.
 * - `lastFadeVolSent` detects manual user volume changes (> 0.04 linear delta) mid-fade and aborts
 *   the fade so Marcy never fights the user's volume knob.
 * - End-of-track handles Repeat-One wrap-around detection because the track URI does not change.
 * - End-of-chapter triggers strictly forward (`active.index > targetChapterIndex`).
 */
import { create } from "zustand";
import { playerPause, playerSetVolume } from "../api/audio";
import { findActiveChapter } from "../utils/chapters";
import { useMarcyStore } from "./useMarcyStore";
import { usePlaybackClockStore } from "./usePlaybackClockStore";

/** Active sleep-timer termination strategy. */
export type SleepTimerMode =
  | "off"
  | "duration"
  | "end_of_track"
  | "end_of_chapter";

interface SleepTimerState {
  mode: SleepTimerMode;
  /** Wall-clock `Date.now()` deadline (`ms`) used only when `mode === "duration"`. */
  endsAtMs: number | null;
  /** Ceiled remaining countdown in seconds (`s`) for UI display in duration mode. */
  remainingSec: number;
  modalOpen: boolean;
  /** Track URI captured when starting `end_of_track` or `end_of_chapter`. */
  targetTrackUri: string | null;
  /** Chapter index captured when starting `end_of_chapter`. */
  targetChapterIndex: number | null;
  /** Linear volume `[0, 1]` captured at the start of the 5 s fade-out window for safe restore. */
  preFadeVolume: number | null;

  /** Shows or hides the sleep-timer picker modal. */
  setModalOpen: (open: boolean) => void;
  /**
   * Starts a countdown timer in minutes (`minutes` floored and clamped to `[1, 240]`).
   * Flushes any pending volume restore from a prior fade before arming the new deadline.
   */
  startDuration: (minutes: number) => void;
  /**
   * Arms end-of-track mode for the currently playing track URI. No-ops if no track is loaded.
   * Captures `lastObservedPosMs` immediately to detect Repeat-One wrap-around.
   */
  startEndOfTrack: () => void;
  /**
   * Arms end-of-chapter mode for the current track and active chapter index.
   * No-ops if no track is loaded or the track has no chapters.
   */
  startEndOfChapter: () => void;
  /** Cancels any active timer, flushes pending volume restore, and restores `preFadeVolume`. */
  cancel: () => void;
}

/** Linear fade-out window at the end of a duration timer, in milliseconds (`ms`). */
const FADE_WINDOW_MS = 5000;
/** Delayed post-pause restore timeout ID (120 ms) preventing an audible volume bump before pause settles. */
let restoreTimerId: number | null = null;
/** Linear volume `[0, 1]` waiting to be restored after pause completes or is cancelled/restarted. */
let pendingRestoreVolume: number | null = null;
/** Last linear fade volume sent via `playerSetVolume`, used to detect manual volume overrides mid-fade. */
let lastFadeVolSent: number | null = null;
/** Previously observed playhead (`ms`) for detecting Repeat-One wrap-around without a URI change. */
let lastObservedPosMs = 0;

/**
 * Clears any scheduled post-pause volume restore timer.
 * When `flush` is `true`, immediately applies `pendingRestoreVolume` instead of discarding it
 * (used when the user restarts or cancels the timer before the 120 ms delay finishes).
 */
function clearPendingRestore(flush: boolean) {
  if (restoreTimerId !== null) {
    window.clearTimeout(restoreTimerId);
    restoreTimerId = null;
  }
  const vol = pendingRestoreVolume;
  pendingRestoreVolume = null;
  if (flush && vol !== null) {
    restoreVolumeSafely(vol);
  }
}

/**
 * Restores linear volume `[0.01, 1]` in the background, skipping null or near-zero muted levels.
 * IPC errors are intentionally swallowed because volume restore is best-effort cleanup.
 */
function restoreVolumeSafely(targetVol: number | null) {
  if (targetVol === null || targetVol <= 0.001) return;
  const clamped = Math.max(0.01, Math.min(1, targetVol));
  void playerSetVolume(clamped).catch(() => {
    // ignore background restore failures
  });
}

/**
 * Formats a sleep-timer countdown in seconds (`s`) as `M:SS` using ceiling rounding so the
 * displayed value does not show `0:00` until the timer actually expires.
 */
export function formatSleepCountdown(remainingSec: number): string {
  const s = Math.max(0, Math.ceil(remainingSec));
  const mins = Math.floor(s / 60);
  const secs = s % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export const useSleepTimerStore = create<SleepTimerState>((set, get) => ({
  mode: "off",
  endsAtMs: null,
  remainingSec: 0,
  modalOpen: false,
  targetTrackUri: null,
  targetChapterIndex: null,
  preFadeVolume: null,

  setModalOpen: (open) => set({ modalOpen: open }),

  startDuration: (minutes) => {
    const prevFade = get().preFadeVolume;
    clearPendingRestore(true);
    lastFadeVolSent = null;
    if (prevFade !== null) {
      restoreVolumeSafely(prevFade);
    }
    const clampedMins = Math.max(1, Math.min(240, Math.floor(minutes)));
    set({
      mode: "duration",
      endsAtMs: Date.now() + clampedMins * 60_000,
      remainingSec: clampedMins * 60,
      targetTrackUri: null,
      targetChapterIndex: null,
      preFadeVolume: null,
      modalOpen: false,
    });
    useMarcyStore
      .getState()
      .setNotice(`Sleep timer set for ${clampedMins} min.`);
  },

  startEndOfTrack: () => {
    const uri = useMarcyStore.getState().playback?.currentTrack?.uri ?? null;
    if (!uri) return;
    const prevFade = get().preFadeVolume;
    clearPendingRestore(true);
    lastFadeVolSent = null;
    lastObservedPosMs = usePlaybackClockStore.getState().displayPositionMs;
    if (prevFade !== null) restoreVolumeSafely(prevFade);
    set({
      mode: "end_of_track",
      endsAtMs: null,
      remainingSec: 0,
      targetTrackUri: uri,
      targetChapterIndex: null,
      preFadeVolume: null,
      modalOpen: false,
    });
    useMarcyStore.getState().setNotice("Sleep timer: end of current track.");
  },

  startEndOfChapter: () => {
    const s = useMarcyStore.getState();
    const uri = s.playback?.currentTrack?.uri ?? null;
    if (!uri || s.currentChapters.length === 0) return;
    const pos = usePlaybackClockStore.getState().displayPositionMs;
    const active = findActiveChapter(s.currentChapters, pos);
    const chapterIndex = active?.index ?? s.currentChapters[0].index;
    const prevFade = get().preFadeVolume;
    clearPendingRestore(true);
    lastFadeVolSent = null;
    if (prevFade !== null) restoreVolumeSafely(prevFade);
    set({
      mode: "end_of_chapter",
      endsAtMs: null,
      remainingSec: 0,
      targetTrackUri: uri,
      targetChapterIndex: chapterIndex,
      preFadeVolume: null,
      modalOpen: false,
    });
    useMarcyStore.getState().setNotice("Sleep timer: end of current chapter.");
  },

  cancel: () => {
    const prevFade = get().preFadeVolume;
    clearPendingRestore(true);
    lastFadeVolSent = null;
    set({
      mode: "off",
      endsAtMs: null,
      remainingSec: 0,
      targetTrackUri: null,
      targetChapterIndex: null,
      preFadeVolume: null,
      modalOpen: false,
    });
    if (prevFade !== null) {
      restoreVolumeSafely(prevFade);
    }
    useMarcyStore.getState().setNotice("Sleep timer turned off.");
  },
}));

/**
 * Advances the sleep timer state machine by one poll tick.
 * Evaluates end-of-track (including Repeat-One wrap-around), forward-only end-of-chapter
 * boundaries, and duration countdown/fade-out logic. Safe to call when `mode === "off"` (no-op).
 */
export function tickSleepTimer() {
  const timer = useSleepTimerStore.getState();
  if (timer.mode === "off") return;

  const appState = useMarcyStore.getState();
  const playback = appState.playback;
  const currentUri = playback?.currentTrack?.uri ?? null;
  const pos = usePlaybackClockStore.getState().displayPositionMs;

  const fireAndReset = (reason: string, savedVolume: number | null) => {
    lastFadeVolSent = null;
    useSleepTimerStore.setState({
      mode: "off",
      endsAtMs: null,
      remainingSec: 0,
      targetTrackUri: null,
      targetChapterIndex: null,
      preFadeVolume: null,
    });
    const wasPlaying = playback?.status === "playing";
    appState.setNotice(reason);
    if (wasPlaying) {
      if (savedVolume !== null && savedVolume > 0.001) {
        pendingRestoreVolume = savedVolume;
      }
      void playerPause()
        .catch(() => {
          // ignore pause failures
        })
        .finally(() => {
          if (pendingRestoreVolume !== null) {
            const vol = pendingRestoreVolume;
            clearPendingRestore(false);
            pendingRestoreVolume = vol;
            // Delay restore by 120 ms so the audio backend fully pauses before volume snaps back;
            // skip restoring if the user already resumed playback during that window.
            restoreTimerId = window.setTimeout(() => {
              restoreTimerId = null;
              pendingRestoreVolume = null;
              if (useMarcyStore.getState().playback?.status !== "playing") {
                restoreVolumeSafely(vol);
              }
            }, 120);
          }
        });
    } else if (savedVolume !== null && savedVolume > 0.001) {
      restoreVolumeSafely(savedVolume);
    }
  };

  if (timer.mode === "end_of_track") {
    const repeatMode = appState.queue?.repeatMode ?? playback?.repeatMode ?? "off";
    // On Repeat-One the track URI stays identical across loop boundaries, so detect a jump
    // from past 5 s back near 0 s (< 2 s with a > 3 s drop).
    const wrappedOnRepeatOne =
      repeatMode === "one" &&
      currentUri === timer.targetTrackUri &&
      lastObservedPosMs > 5000 &&
      pos < 2000 &&
      pos + 3000 < lastObservedPosMs;
    lastObservedPosMs = pos;
    if (!currentUri || currentUri !== timer.targetTrackUri || wrappedOnRepeatOne) {
      fireAndReset("Sleep timer paused playback.", null);
    }
    return;
  }

  if (timer.mode === "end_of_chapter") {
    if (!currentUri || currentUri !== timer.targetTrackUri) {
      fireAndReset("Sleep timer paused playback.", null);
      return;
    }
    const active = findActiveChapter(appState.currentChapters, pos);
    // Forward-only boundary: seeking backward into an earlier chapter will not fire the timer.
    if (
      active &&
      timer.targetChapterIndex !== null &&
      active.index > timer.targetChapterIndex
    ) {
      fireAndReset("Sleep timer paused at end of chapter.", null);
    }
    return;
  }

  if (timer.mode === "duration" && timer.endsAtMs !== null) {
    const remainingMs = timer.endsAtMs - Date.now();
    if (remainingMs <= 0) {
      fireAndReset("Sleep timer finished — paused playback.", timer.preFadeVolume);
      return;
    }

    const nextSec = Math.ceil(remainingMs / 1000);
    if (nextSec !== timer.remainingSec) {
      useSleepTimerStore.setState({ remainingSec: nextSec });
    }

    if (remainingMs <= FADE_WINDOW_MS && playback?.status === "playing") {
      // Respect already-muted playback and manual user volume overrides mid-fade.
      if (timer.preFadeVolume === null) {
        if (playback.volume <= 0.001) {
          return;
        }
        useSleepTimerStore.setState({ preFadeVolume: playback.volume });
      } else if (
        lastFadeVolSent !== null &&
        Math.abs(playback.volume - lastFadeVolSent) > 0.04
      ) {
        // User changed volume manually (> 0.04 linear delta from last fade step); cancel fade
        // and drop preFadeVolume so timer expiry will not overwrite the user's new level.
        lastFadeVolSent = null;
        useSleepTimerStore.setState({ preFadeVolume: null });
        return;
      }
      const baseVol = timer.preFadeVolume ?? playback.volume;
      const factor = Math.max(0, Math.min(1, remainingMs / FADE_WINDOW_MS));
      const nextVol = baseVol * factor;
      lastFadeVolSent = nextVol;
      void playerSetVolume(nextVol).catch(() => {
        // ignore fade step error
      });
    }
  }
}
