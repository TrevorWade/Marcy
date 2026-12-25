import { create } from "zustand";

interface PlaybackClockState {
  displayPositionMs: number;
  positionAnchorMs: number;
  positionAnchorPerf: number;
  seekGuardUntilPerf: number;
  setAnchor: (posMs: number, nowPerf?: number, force?: boolean) => void;
  setOptimisticSeek: (posMs: number, guardMs?: number) => void;
  tick: (isPlaying: boolean, speed: number, durationMs: number) => void;
}

export const usePlaybackClockStore = create<PlaybackClockState>((set, get) => ({
  displayPositionMs: 0,
  positionAnchorMs: 0,
  positionAnchorPerf: 0,
  seekGuardUntilPerf: 0,

  setAnchor: (posMs, nowPerf = performance.now(), force = false) => {
    const safePos = Math.max(0, Math.floor(Number.isFinite(posMs) ? posMs : 0));
    if (!force && nowPerf < get().seekGuardUntilPerf) {
      return;
    }
    set({
      displayPositionMs: safePos,
      positionAnchorMs: safePos,
      positionAnchorPerf: nowPerf,
      ...(force ? { seekGuardUntilPerf: 0 } : {}),
    });
  },

  setOptimisticSeek: (posMs, guardMs = 450) => {
    const safePos = Math.max(0, Math.floor(Number.isFinite(posMs) ? posMs : 0));
    const now = performance.now();
    set({
      displayPositionMs: safePos,
      positionAnchorMs: safePos,
      positionAnchorPerf: now,
      seekGuardUntilPerf: now + guardMs,
    });
  },

  tick: (isPlaying, speed, durationMs) => {
    if (!isPlaying) return;
    const s = get();
    const elapsed = Math.max(0, performance.now() - s.positionAnchorPerf);
    const safeSpeed = Number.isFinite(speed) && speed > 0 ? speed : 1;
    const raw = s.positionAnchorMs + elapsed * safeSpeed;
    const clamped = durationMs > 0 ? Math.min(raw, durationMs) : raw;
    const nextMs = Math.max(0, Math.floor(clamped));
    if (nextMs !== s.displayPositionMs) {
      set({ displayPositionMs: nextMs });
    }
  },
}));
