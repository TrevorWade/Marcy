/**
 * Audio & MediaSession diagnostics modal (`z-[70]`).
 *
 * Layering:
 * - Renders at `z-[70]` above `NowPlayingSheet` (`z-50`) and secondary `z-[60]`
 *   sheets/modals (`AudioSettingsModal`, `QueueDrawer`, `ChaptersBookmarksDrawer`,
 *   `LyricsDrawer`), and below `CarModeOverlay` (`z-[72]`) and `SleepTimerModal`
 *   (`z-[76]`).
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap`.
 *
 * Cross-layer callers/consumers:
 * - Controlled by `useMarcyStore.diagnosticsOpen` / `setDiagnosticsOpen`.
 * - Displays read-only runtime snapshot from `useMarcyStore`: `appInfo`
 *   (OS/arch/version), `playback` (`status` and active `crossfadeMs` in ms), and
 *   `eventLogs` (recent MediaSession / car / audio state event lines).
 */
import { useRef } from "react";
import { Activity, X } from "lucide-react";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";

/**
 * Read-only modal displaying target platform info, current playback/crossfade
 * engine state, and the recent `eventLogs` buffer. Returns `null` when closed.
 *
 * Calls `useDialogFocusTrap(open, dialogRef, ...)` unconditionally before the
 * early `if (!open)` return to satisfy React Rules of Hooks.
 */
export function DiagnosticsModal() {
  const open = useMarcyStore((s) => s.diagnosticsOpen);
  const setDiagnosticsOpen = useMarcyStore((s) => s.setDiagnosticsOpen);
  const appInfo = useMarcyStore((s) => s.appInfo);
  const playback = useMarcyStore((s) => s.playback);
  const eventLogs = useMarcyStore((s) => s.eventLogs);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(open, dialogRef, () => setDiagnosticsOpen(false));

  if (!open) return null;

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Audio Diagnostics"
      className="fixed inset-0 z-[70] flex items-center justify-center bg-black/85 p-4 backdrop-blur-md"
    >
      <div className="flex max-h-[85vh] w-full max-w-xl flex-col overflow-hidden rounded-3xl border border-[#2A1619] bg-[#0B0708] shadow-2xl">
        <header className="flex items-center justify-between border-b border-[#2A1619] px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Activity size={18} className="text-[#EF4444]" />
            <h2 className="text-base font-bold text-white">
              Audio & MediaSession Log
            </h2>
          </div>
          <button
            type="button"
            onClick={() => setDiagnosticsOpen(false)}
            className="flex h-9 w-9 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
            aria-label="Close Diagnostics"
          >
            <X size={18} />
          </button>
        </header>

        <div className="flex-1 overflow-y-auto p-5 space-y-4 marcy-scroll">
          <div className="grid grid-cols-2 gap-2.5 text-xs">
            <div className="rounded-xl border border-[#2A1619] bg-[#110C0D] p-3">
              <div className="text-[#A1A1AA]">Target Platform</div>
              <div className="mt-0.5 font-semibold text-white">
                {appInfo ? `${appInfo.os} (${appInfo.arch}) · v${appInfo.version}` : "—"}
              </div>
            </div>
            <div className="rounded-xl border border-[#2A1619] bg-[#110C0D] p-3">
              <div className="text-[#A1A1AA]">Engine State</div>
              <div className="mt-0.5 font-semibold text-[#F87171]">
                {playback?.status ?? "stopped"} · CF {playback?.crossfadeMs ?? 0}ms
              </div>
            </div>
          </div>

          <div>
            <div className="mb-2 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
              Recent Events ({eventLogs.length})
            </div>
            {eventLogs.length === 0 ? (
              <div className="rounded-xl border border-[#2A1619] bg-[#110C0D] p-4 text-xs text-[#A1A1AA]">
                No remote car/MediaSession or audio state events logged yet.
              </div>
            ) : (
              <div className="space-y-1 rounded-xl border border-[#2A1619] bg-black p-3 font-mono text-[11px] text-[#A1A1AA]">
                {eventLogs.map((line, idx) => (
                  <div key={idx} className="break-all">
                    {line}
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
