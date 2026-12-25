import { create } from "zustand";
import { playerPause, playerSetVolume } from "../api/audio";
import { findActiveChapter } from "../utils/chapters";
import { useMarcyStore } from "./useMarcyStore";
import { usePlaybackClockStore } from "./usePlaybackClockStore";

export type SleepTimerMode =
  | "off"
  | "duration"
  | "end_of_track"
  | "end_of_chapter";

interface SleepTimerState {
  mode: SleepTimerMode;
  endsAtMs: number | null;
  remainingSec: number;
  modalOpen: boolean;
  targetTrackUri: string | null;
  targetChapterIndex: number | null;
  preFadeVolume: number | null;

  setModalOpen: (open: boolean) => void;
  startDuration: (minutes: number) => void;
  startEndOfTrack: () => void;
  startEndOfChapter: () => void;
  cancel: () => void;
}

const FADE_WINDOW_MS = 5000;
let restoreTimerId: number | null = null;
let pendingRestoreVolume: number | null = null;
let lastFadeVolSent: number | null = null;
let lastObservedPosMs = 0;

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

function restoreVolumeSafely(targetVol: number | null) {
  if (targetVol === null || targetVol <= 0.001) return;
  const clamped = Math.max(0.01, Math.min(1, targetVol));
  void playerSetVolume(clamped).catch(() => {
    // ignore background restore failures
  });
}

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
      // Respect already-muted playback and manual user volume overrides mid-fade
      if (timer.preFadeVolume === null) {
        if (playback.volume <= 0.001) {
          return;
        }
        useSleepTimerStore.setState({ preFadeVolume: playback.volume });
      } else if (
        lastFadeVolSent !== null &&
        Math.abs(playback.volume - lastFadeVolSent) > 0.04
      ) {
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
