import { useEffect, useState } from "react";
import { AlertCircle, CheckCircle2, Loader2, X } from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";

export function ToastBanner() {
  const scanProgress = useMarcyStore((s) => s.scanProgress);
  const notice = useMarcyStore((s) => s.notice);
  const noticeAction = useMarcyStore((s) => s.noticeAction);
  const queueOpen = useMarcyStore((s) => s.queueOpen);
  const error = useMarcyStore((s) => s.error);
  const clearBanner = useMarcyStore((s) => s.clearBanner);
  const [paused, setPaused] = useState(false);

  useEffect(() => {
    if (!notice || error || scanProgress) {
      setPaused(false);
      return;
    }
    if (paused) return;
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
