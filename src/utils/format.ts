/**
 * @file format.ts
 * Stateless display formatting helpers for durations, relative timestamps, greetings, and speed.
 *
 * Units contract:
 * - `formatTime` and `formatLongDuration` expect milliseconds (`ms`).
 * - `formatRelativeDate` expects a Unix epoch timestamp in seconds (`s`), not milliseconds.
 * - `formatSpeed` expects a playback rate multiplier (e.g., `1`, `1.25`, `2`).
 */

/**
 * Formats a duration in milliseconds (`ms`) as `M:SS`, or `H:MM:SS` when >= 1 hour.
 * Non-finite or negative inputs are clamped to `0:00`.
 */
export function formatTime(ms: number): string {
  const safeMs = Number.isFinite(ms) && ms > 0 ? ms : 0;
  const totalSecs = Math.floor(safeMs / 1000);
  const hours = Math.floor(totalSecs / 3600);
  const mins = Math.floor((totalSecs % 3600) / 60);
  const secs = totalSecs % 60;
  if (hours > 0) {
    return `${hours}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

/**
 * Formats a summary duration in milliseconds (`ms`) as compact human text (`45s`, `12m`, `2h`, `2h 15m`).
 * Durations under 1 minute round to the nearest second and clamp up to at least `1s`.
 */
export function formatLongDuration(ms: number): string {
  const safeMs = Number.isFinite(ms) && ms > 0 ? ms : 0;
  const totalMins = Math.round(safeMs / 60000);
  if (totalMins < 1) {
    const secs = Math.max(1, Math.round(safeMs / 1000));
    return `${secs}s`;
  }
  const hours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (hours > 0) {
    return mins > 0 ? `${hours}h ${mins}m` : `${hours}h`;
  }
  return `${mins}m`;
}

/**
 * Formats a nullable Unix timestamp in seconds (`s`) relative to `Date.now()`.
 * Returns `"Never"` for `null` or `0`; future timestamps clamp to `"Just now"`.
 */
export function formatRelativeDate(unixSecs: number | null): string {
  if (!unixSecs) return "Never";
  const nowSecs = Math.floor(Date.now() / 1000);
  const diff = Math.max(0, nowSecs - unixSecs);
  if (diff < 60) return "Just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

/** Returns a local-time greeting string for the Home page header. */
export function getGreeting(): string {
  const hour = new Date().getHours();
  if (hour < 12) return "Good morning";
  if (hour < 18) return "Good afternoon";
  return "Good evening";
}

/**
 * Formats a playback speed multiplier rounded to 2 decimal places (`1.0x`, `1.25x`, `2.0x`).
 * Integer values always include `.0x` for consistent pill/control width.
 */
export function formatSpeed(speed: number): string {
  const rounded = Math.round(speed * 100) / 100;
  if (Number.isInteger(rounded)) return `${rounded}.0x`;
  return `${rounded}x`;
}
