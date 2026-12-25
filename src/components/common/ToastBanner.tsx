/**
 * @file ToastBanner.tsx
 *
 * Floating status, error, and scan-progress toast stack rendered at the root of
 * `App.tsx` above all drawers and modals.
 *
 * Cross-layer connections:
 * - Reads `scanProgress`, `notice`, `noticeAction`, `queueOpen`, `error`, and
 *   `clearBanner` from `useMarcyStore`.
 * - `QueueDrawer` renders its own inline Undo banner when `notice && noticeAction`,
 *   so this component suppresses the duplicate notice row while `queueOpen && noticeAction`.
 * - `noticeAction` is populated by store actions such as queue removal ("Undo")
 *   and carries `{ label, onAction }`.
 *
 * Critical invariants / z-index stack:
 * - Positioned at `z-[80]`, above all overlays/modals (`z-[60]` drawers,
 *   `z-[70]` `SpotifyImportModal` / `DiagnosticsModal`, `z-[72]` `CarModeOverlay`,
 *   `z-[75]` `TrackActionMenu`, `z-[76]` `SleepTimerModal`).
 * - Outer container uses `pointer-events-none` so only visible toast cards
 *   intercept taps/clicks; each card restores `pointer-events-auto`.
 * - Bottom offsets clear the mobile `MiniPlayer` + `BottomNav` (`bottom-[152px]`)
 *   and the desktop `DesktopPlayerBar` (`md:bottom-[104px]`).
 */

import { useEffect, useState } from "react";
import { AlertCircle, CheckCircle2, Loader2, X } from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";

/**
 * Displays library scan progress, persistent errors, and auto-dismissing
 * notices (with optional action button such as Undo).
 *
 * Auto-dismiss timing:
 * - Errors and active scan progress banners do NOT auto-dismiss.
 * - Notices auto-dismiss after `4500 ms`, or `6000 ms` when `noticeAction`
 *   is present to give the user extra time to click Undo.
 * - Hovering or focusing inside the banner pauses the dismiss timer.
 */
export function ToastBanner() {
  const scanProgress = useMarcyStore((s) => s.scanProgress);
  const notice = useMarcyStore((s) => s.notice);
  const noticeAction = useMarcyStore((s) => s.noticeAction);
  const queueOpen = useMarcyStore((s) => s.queueOpen);
  const error = useMarcyStore((s) => s.error);
  const clearBanner = useMarcyStore((s) => s.clearBanner);
  const [paused, setPaused] = useState(false);

  // Reset pause state and skip scheduling whenever a notice is absent or
  // shadowed by a higher-priority error or active scan progress card.
  useEffect(() => {
    if (!notice || error || scanProgress) {
      setPaused(false);
      return;
    }
    if (paused) return;
    // Give actionable notices (e.g., queue removal Undo) a longer window.
    const delay = noticeAction ? 6000 : 4500;
    const t = window.setTimeout(() => {
      clearBanner();
    }, delay);
    return () => window.clearTimeout(t);
  }, [notice, noticeAction, error, scanProgress, paused, clearBanner]);

  if (!scanProgress && !notice && !error) return null;

  const pct =
    scanProgress && scanProgress.total > 0
      ? Math.min(
          100,
          Math.round((scanProgress.scanned / scanProgress.total) * 100)
        )
      : 0;

  // z-[80] keeps toasts above all modals/drawers (max z-[76]); pointer-events-none
  // on the outer stack avoids blocking taps underneath visible toast cards.
  return (
    <div
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocusCapture={() => setPaused(true)}
      onBlurCapture={() => setPaused(false)}
      className="pointer-events-none fixed inset-x-3 bottom-[152px] z-[80] flex flex-col gap-2 md:inset-x-auto md:right-6 md:bottom-[104px] md:w-[380px]"
    >
      {scanProgress && (
        <div
          role="status"
          aria-live="polite"
          className="pointer-events-auto rounded-xl border border-[#2A1619] bg-[#161012]/95 px-3.5 py-2.5 shadow-2xl backdrop-blur-md"
        >
          <div className="flex items-center justify-between gap-2 text-xs font-medium text-white">
            <span className="flex items-center gap-2 truncate">
              <Loader2 size={14} className="shrink-0 animate-spin text-[#EF4444]" />
              <span className="truncate">
                Scanning {scanProgress.folderName} ({scanProgress.phase})
              </span>
            </span>
            <span className="shrink-0 tabular-nums text-[#F87171]">
              {scanProgress.total > 0
                ? `${scanProgress.scanned}/${scanProgress.total}`
                : "..."}
            </span>
          </div>
          <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-white/10">
            <div
              className="h-full rounded-full bg-gradient-to-r from-[#991B1B] to-[#EF4444] transition-all duration-150"
              style={{ width: `${scanProgress.total > 0 ? pct : 30}%` }}
            />
          </div>
        </div>
      )}

      {error && (
        <div
          role="alert"
          aria-live="assertive"
          className="pointer-events-auto flex items-start justify-between gap-2 rounded-xl border border-[#EF4444]/60 bg-[#1F0C0E]/95 px-3.5 py-2 text-xs text-white shadow-2xl backdrop-blur-md"
        >
          <div className="flex items-start gap-2 py-1">
            <AlertCircle
              size={16}
              className="mt-0.5 shrink-0 text-[#F87171]"
            />
            <span className="leading-snug">{error}</span>
          </div>
          <button
            type="button"
            onClick={clearBanner}
            className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg text-[#A1A1AA] hover:bg-white/10 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
            aria-label="Dismiss error"
          >
            <X size={15} />
          </button>
        </div>
      )}

      {/* Suppress notice toast while QueueDrawer is open with an action, since QueueDrawer renders its own inline Undo banner */}
      {!error && notice && !scanProgress && !(queueOpen && noticeAction) && (
        <div
          role="status"
          aria-live="polite"
          className="pointer-events-auto flex items-center justify-between gap-2 rounded-xl border border-[#2A1619] bg-[#161012]/95 px-3.5 py-1.5 text-xs text-white shadow-2xl backdrop-blur-md"
        >
          <div className="flex min-w-0 items-center gap-2">
            <CheckCircle2 size={15} className="shrink-0 text-success" />
            <span className="truncate">{notice}</span>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {noticeAction && (
              <button
                type="button"
                onClick={() => {
                  // Snapshot the callback before clearBanner() clears noticeAction and unmounts this button.
                  const action = noticeAction.onAction;
                  setPaused(false);
                  clearBanner();
                  action();
                }}
                className="min-h-[36px] rounded-lg px-2.5 text-xs font-bold text-[#F87171] hover:bg-white/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
              >
                {noticeAction.label}
              </button>
            )}
            <button
              type="button"
              onClick={() => {
                setPaused(false);
                clearBanner();
              }}
              className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg text-[#A1A1AA] hover:bg-white/10 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
              aria-label="Dismiss notice"
            >
              <X size={15} />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
