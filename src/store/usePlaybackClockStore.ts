/**
 * @file usePlaybackClockStore.ts
 * Isolated high-frequency playback clock store (ticked every 100 ms by `useMarcyStore.init`).
 *
 * Role & isolation invariant:
 * Keeping `displayPositionMs` out of `useMarcyStore` prevents the 100 ms interpolation tick
 * from triggering re-renders across heavy library/queue/navigation subscribers that do not
 * display the live playhead. Only scrubbers, lyrics sync, chapter progress, and sleep-timer
 * ticks should read from this store.
 *
 * Interpolation model:
 * Rather than accumulating delta increments each tick (which drifts under JS timer jitter),
 * `tick()` derives position from a monotonic anchor pair (`positionAnchorMs` + `positionAnchorPerf`)
 * using `performance.now()`. All positions and guard durations are in milliseconds (`ms`).
 *
 * Callers:
 * - Writers: `useMarcyStore` (`init` 100 ms interval, `applyPlaybackSnapshot`, `handleAudioEvent`,
 *   `seek`).
 * - Readers: player scrubbers, synced lyrics, `useSleepTimerStore`, `nextChapter`/`previousChapter`.
 */
import { create } from "zustand";

interface PlaybackClockState {
  /** Current interpolated playback position in milliseconds (`ms`) rendered by UI scrubbers. */
  displayPositionMs: number;
  /** Last authoritative or optimistically set position anchor in milliseconds (`ms`). */
  positionAnchorMs: number;
  /** Monotonic `performance.now()` timestamp (`ms`) corresponding to `positionAnchorMs`. */
  positionAnchorPerf: number;
  /**
   * Monotonic `performance.now()` deadline (`ms`) until which non-forced `setAnchor` updates
   * (e.g., delayed `positionTick` events from the backend) are suppressed after an optimistic seek.
   */
  seekGuardUntilPerf: number;
  /**
   * Updates the anchor position (`posMs`, in `ms`) and display clock.
   *
   * @param posMs Target position in milliseconds (clamped to >= 0, non-finite treated as 0).
   * @param nowPerf Optional `performance.now()` sample (`ms`) for when `posMs` was observed.
   * @param force When `true`, bypasses and clears `seekGuardUntilPerf` (used for authoritative
   *   snapshots, `playbackStateChanged`, and error rollback). When `false`, updates arriving
   *   before `seekGuardUntilPerf` are ignored to prevent the scrubber snapping back mid-seek.
   */
  setAnchor: (posMs: number, nowPerf?: number, force?: boolean) => void;
  /**
   * Immediately moves the displayed playhead to `posMs` (`ms`) and arms the seek guard window
   * so stale backend ticks cannot revert the scrubber while `player_seek` is in flight.
   *
   * @param posMs Optimistic seek destination in milliseconds (`ms`).
   * @param guardMs Guard duration in milliseconds (`ms`); defaults to `450` ms.
   */
  setOptimisticSeek: (posMs: number, guardMs?: number) => void;
  /**
   * Advances `displayPositionMs` from the monotonic anchor while playback is active.
   * No-ops when `isPlaying` is `false` or when the floored millisecond value is unchanged.
   *
   * @param isPlaying Whether audio is currently playing.
   * @param speed Playback rate multiplier (non-positive or non-finite values fall back to `1`).
   * @param durationMs Track duration clamp in milliseconds (`ms`); `<= 0` disables clamping.
   */
  tick: (isPlaying: boolean, speed: number, durationMs: number) => void;
}

export const usePlaybackClockStore = create<PlaybackClockState>((set, get) => ({
  displayPositionMs: 0,
  positionAnchorMs: 0,
  positionAnchorPerf: 0,
  seekGuardUntilPerf: 0,

  setAnchor: (posMs, nowPerf = performance.now(), force = false) => {
    const safePos = Math.max(0, Math.floor(Number.isFinite(posMs) ? posMs : 0));
    // Drop late backend ticks during the optimistic seek guard window unless explicitly forced.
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
    // Avoid notifying subscribers if the integer millisecond position did not advance.
    if (nextMs !== s.displayPositionMs) {
      set({ displayPositionMs: nextMs });
    }
  },
}));
