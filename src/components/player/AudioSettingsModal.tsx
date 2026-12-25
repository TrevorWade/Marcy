/**
 * Audio Settings modal (`z-[60]`) providing the 10-band graphic EQ, preamp gain,
 * custom preset CRUD, crossfade duration, pitch-preserved playback speed, queue
 * swipe gesture toggles, and (on Android) foreground-service battery reliability
 * guidance.
 *
 * Layering:
 * - Renders at `z-[60]` above `NowPlayingSheet` (`z-50`) and below
 *   `DiagnosticsModal` (`z-[70]`), `CarModeOverlay` (`z-[72]`), and
 *   `SleepTimerModal` (`z-[76]`).
 * - Focus trapping and capture-phase `Escape` dismissal are wired via
 *   `useDialogFocusTrap`.
 *
 * Cross-layer callers/consumers:
 * - Opened from `NowPlayingSheet` (music utility bar EQ button and audiobook
 *   speed popover) and settings entry points via `useMarcyStore.setAudioSettingsOpen`.
 * - Reads/writes `playback`, `eqPresets`, `isAndroid`, `batteryOptimizationIgnored`,
 *   `queueSwipeRightEnabled`, and `queueSwipeLeftEnabled` in `useMarcyStore`,
 *   delegating persistence/DSP updates to `applyEq`, `savePreset`, `deletePreset`,
 *   `setCrossfade`, `setSpeed`, `refreshBatteryOptimization`, and
 *   `openBatterySettings`.
 *
 * Critical invariants:
 * - While the user is actively dragging an EQ slider or preamp range
 *   (`isDraggingEqRef.current === true`), incoming `playback.eq` store updates
 *   must NOT overwrite `draftEq` to avoid thumb snap-back.
 * - Intermediate slider moves are debounced by 55ms (`scheduleEqSync`), while
 *   pointer up/cancel and keyboard steps flush immediately (`commitLatestEq`).
 * - Built-in EQ presets (`preset.isBuiltin`) cannot be deleted; custom preset
 *   deletion requires a two-step inline confirmation (`confirmDeletePreset`).
 */
import { useEffect, useMemo, useRef, useState } from "react";
import {
  BatteryCharging,
  CheckCircle2,
  ChevronDown,
  RotateCcw,
  Save,
  SlidersHorizontal,
  Trash2,
  X,
} from "lucide-react";
import { EQ_BAND_LABELS, type EqConfig, type EqPreset } from "../../api/audio";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { formatSpeed } from "../../utils/format";

/** Neutral fallback EQ configuration before `playback` state is hydrated (all gains in dB). */
const DEFAULT_EQ: EqConfig = {
  enabled: false,
  preampDb: 0,
  bandsDb: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
};

/**
 * Single vertical graphic-EQ band slider supporting pointer drag capture and
 * keyboard nudging.
 *
 * Units & hit target:
 * - `valueDb` spans `-12` to `+12` dB, snapped to `0.5` dB steps.
 * - Uses `min-w-[44px]` and `w-11` (44px) on mobile for accessible touch targets,
 *   narrowing to `md:min-w-0 md:w-8` on desktop grid layout.
 * - `touch-none` prevents vertical page scrolling from stealing pointer drags.
 */
function VerticalBandSlider({
  label,
  valueDb,
  disabled,
  onChange,
  onDragChange,
  onCommit,
}: {
  label: string;
  valueDb: number;
  disabled: boolean;
  onChange: (nextDb: number) => void;
  onDragChange: (dragging: boolean) => void;
  onCommit: () => void;
}) {
  const trackRef = useRef<HTMLDivElement | null>(null);

  const updateFromClientY = (clientY: number) => {
    const el = trackRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    // Invert Y (top = +12 dB, bottom = -12 dB) and quantize to 0.5 dB increments.
    const ratio = 1 - Math.min(1, Math.max(0, (clientY - rect.top) / rect.height));
    const rawDb = ratio * 24 - 12;
    const snapped = Math.round(rawDb * 2) / 2;
    onChange(Math.max(-12, Math.min(12, snapped)));
  };

  const pctFromBottom = ((valueDb + 12) / 24) * 100;

  return (
    <div className="flex min-w-[44px] flex-1 flex-col items-center gap-1.5 select-none md:min-w-0">
      <span className="text-[10px] font-semibold tabular-nums text-[#F87171]">
        {valueDb > 0 ? `+${valueDb.toFixed(0)}` : valueDb.toFixed(0)}
      </span>

      <div
        ref={trackRef}
        role="slider"
        tabIndex={0}
        aria-label={`${label} Hz gain`}
        aria-valuemin={-12}
        aria-valuemax={12}
        aria-valuenow={valueDb}
        onPointerDown={(e) => {
          onDragChange(true);
          e.currentTarget.setPointerCapture(e.pointerId);
          updateFromClientY(e.clientY);
        }}
        onPointerMove={(e) => {
          if (e.buttons === 0 && e.pointerType === "mouse") return;
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            updateFromClientY(e.clientY);
          }
        }}
        onPointerUp={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            e.currentTarget.releasePointerCapture(e.pointerId);
          }
          onDragChange(false);
          onCommit();
        }}
        onPointerCancel={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            e.currentTarget.releasePointerCapture(e.pointerId);
          }
          onDragChange(false);
          onCommit();
        }}
        onBlur={() => onDragChange(false)}
        onKeyDown={(e) => {
          if (e.key === "ArrowUp") {
            e.preventDefault();
            onChange(Math.min(12, valueDb + 0.5));
            onCommit();
          } else if (e.key === "ArrowDown") {
            e.preventDefault();
            onChange(Math.max(-12, valueDb - 0.5));
            onCommit();
          }
        }}
        className={`relative flex h-36 w-11 cursor-ns-resize touch-none items-center justify-center rounded-full md:w-8 ${
          disabled ? "opacity-55" : ""
        }`}
      >
        <div className="relative h-full w-1.5 overflow-hidden rounded-full bg-white/12">
          {/* 0 dB center mark */}
          <div className="absolute inset-x-0 top-1/2 h-[1px] bg-white/30" />
          {/* Fill from center (0 dB) to current gain */}
          {valueDb >= 0 ? (
            <div
              className="absolute inset-x-0 bottom-1/2 rounded-t-full bg-gradient-to-t from-[#B91C1C] to-[#EF4444]"
              style={{ height: `${(valueDb / 12) * 50}%` }}
            />
          ) : (
            <div
              className="absolute inset-x-0 top-1/2 rounded-b-full bg-gradient-to-b from-[#B91C1C] to-[#EF4444]"
              style={{ height: `${(Math.abs(valueDb) / 12) * 50}%` }}
            />
          )}
        </div>

        {/* Interactive Node */}
        <div
          className="pointer-events-none absolute left-1/2 h-4 w-4 -translate-x-1/2 translate-y-1/2 rounded-full border-2 border-white bg-[#EF4444] shadow-[0_0_10px_rgba(239,68,68,0.8)]"
          style={{ bottom: `${pctFromBottom}%` }}
        />
      </div>

      <span className="text-[10px] font-medium text-[#A1A1AA]">{label}</span>
    </div>
  );
}

/**
 * Modal dialog for equalizer, crossfade, playback speed, queue swipe preferences,
 * and Android battery optimization status.
 *
 * Returns `null` when `audioSettingsOpen` is `false`. Uses a local draft copy of
 * EQ state (`draftEq` + `latestDraftEqRef`) so rapid pointer drags stay responsive
 * without racing async store/IPC round-trips.
 */
export function AudioSettingsModal() {
  const open = useMarcyStore((s) => s.audioSettingsOpen);
  const isAndroid = useMarcyStore((s) => s.isAndroid);
  const playback = useMarcyStore((s) => s.playback);
  const eqPresets = useMarcyStore((s) => s.eqPresets);
  const batteryOptimizationIgnored = useMarcyStore(
    (s) => s.batteryOptimizationIgnored
  );
  const queueSwipeRightEnabled = useMarcyStore(
    (s) => s.queueSwipeRightEnabled
  );
  const queueSwipeLeftEnabled = useMarcyStore((s) => s.queueSwipeLeftEnabled);

  const setAudioSettingsOpen = useMarcyStore((s) => s.setAudioSettingsOpen);
  const applyEq = useMarcyStore((s) => s.applyEq);
  const savePreset = useMarcyStore((s) => s.savePreset);
  const deletePreset = useMarcyStore((s) => s.deletePreset);
  const setCrossfade = useMarcyStore((s) => s.setCrossfade);
  const setSpeed = useMarcyStore((s) => s.setSpeed);
  const refreshBatteryOptimization = useMarcyStore(
    (s) => s.refreshBatteryOptimization
  );
  const openBatterySettings = useMarcyStore((s) => s.openBatterySettings);
  const setQueueSwipeRightEnabled = useMarcyStore(
    (s) => s.setQueueSwipeRightEnabled
  );
  const setQueueSwipeLeftEnabled = useMarcyStore(
    (s) => s.setQueueSwipeLeftEnabled
  );

  const [draftEq, setDraftEq] = useState<EqConfig>(DEFAULT_EQ);
  const [activePresetName, setActivePresetName] = useState<string | null>(null);
  const [newPresetName, setNewPresetName] = useState("");
  const [confirmDeletePreset, setConfirmDeletePreset] = useState<string | null>(
    null
  );

  // Refs mirror latest draft/preset synchronously so debounced timers and
  // pointer-up commits never read stale React closure values.
  const eqSyncTimer = useRef<number | null>(null);
  const isDraggingEqRef = useRef(false);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(open, dialogRef, () => setAudioSettingsOpen(false));
  const latestDraftEqRef = useRef<EqConfig>(DEFAULT_EQ);
  const latestPresetRef = useRef<string | null>(null);

  const clearPendingEqSync = () => {
    if (eqSyncTimer.current !== null) {
      window.clearTimeout(eqSyncTimer.current);
      eqSyncTimer.current = null;
    }
  };

  useEffect(() => {
    return () => {
      clearPendingEqSync();
      isDraggingEqRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!open) {
      clearPendingEqSync();
      isDraggingEqRef.current = false;
      setConfirmDeletePreset(null);
    }
    if (open && isAndroid) {
      void refreshBatteryOptimization();
    }
  }, [open, isAndroid, refreshBatteryOptimization]);

  // Re-hydrate local draft from backend playback state whenever the modal is
  // open and the user is not mid-drag. Joining bandsDb keeps deps primitive.
  const eqBandsKey = playback?.eq.bandsDb.join(",") ?? "";
  useEffect(() => {
    if (!open || !playback || isDraggingEqRef.current) return;
    const synced: EqConfig = {
      enabled: playback.eq.enabled,
      preampDb: playback.eq.preampDb,
      bandsDb: [...playback.eq.bandsDb],
    };
    latestDraftEqRef.current = synced;
    latestPresetRef.current = playback.activeEqPreset;
    setDraftEq(synced);
    setActivePresetName(playback.activeEqPreset);
  }, [open, playback?.activeEqPreset, playback?.eq.enabled, playback?.eq.preampDb, eqBandsKey]);

  // Throttle backend EQ IPC updates during continuous drags; flush immediately
  // on release/toggle/preset selection via commitLatestEq.
  const scheduleEqSync = (nextEq: EqConfig, presetName: string | null) => {
    clearPendingEqSync();
    eqSyncTimer.current = window.setTimeout(() => {
      eqSyncTimer.current = null;
      void applyEq(nextEq, presetName);
    }, 55);
  };

  const commitLatestEq = () => {
    clearPendingEqSync();
    void applyEq(latestDraftEqRef.current, latestPresetRef.current);
  };

  // Build SVG polyline/area path across the 10 EQ bands
  const svgCurve = useMemo(() => {
    const w = 360;
    const h = 86;
    const padX = 14;
    const padY = 12;
    const innerW = w - padX * 2;
    const innerH = h - padY * 2;
    const pts = draftEq.bandsDb.map((db, idx) => {
      const x = padX + (idx / 9) * innerW;
      const y = padY + ((12 - db) / 24) * innerH;
      return { x, y };
    });
    const linePath = pts
      .map((p, i) => `${i === 0 ? "M" : "L"} ${p.x.toFixed(1)} ${p.y.toFixed(1)}`)
      .join(" ");
    const areaPath = `${linePath} L ${pts[pts.length - 1].x.toFixed(1)} ${h} L ${pts[0].x.toFixed(1)} ${h} Z`;
    return { w, h, pts, linePath, areaPath };
  }, [draftEq.bandsDb]);

  if (!open) return null;

  const isBook = playback?.currentTrack?.mediaType === "audiobook";
  const requestedCf = playback?.requestedCrossfadeMs ?? 0;
  const speed = playback?.speed ?? 1;

  const handleBandChange = (idx: number, db: number) => {
    setConfirmDeletePreset(null);
    const prev = latestDraftEqRef.current;
    const bandsDb = [...prev.bandsDb];
    bandsDb[idx] = db;
    const next: EqConfig = { ...prev, enabled: true, bandsDb };
    latestDraftEqRef.current = next;
    latestPresetRef.current = null;
    setDraftEq(next);
    setActivePresetName(null);
    scheduleEqSync(next, null);
  };

  const handleToggleEnabled = () => {
    clearPendingEqSync();
    const prev = latestDraftEqRef.current;
    const next = { ...prev, enabled: !prev.enabled };
    latestDraftEqRef.current = next;
    setDraftEq(next);
    void applyEq(next, latestPresetRef.current);
  };

  const handleResetFlat = () => {
    clearPendingEqSync();
    setConfirmDeletePreset(null);
    const next: EqConfig = {
      enabled: true,
      preampDb: 0,
      bandsDb: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    };
    latestDraftEqRef.current = next;
    latestPresetRef.current = "Flat";
    setDraftEq(next);
    setActivePresetName("Flat");
    void applyEq(next, "Flat");
  };

  const handleSelectPreset = (preset: EqPreset) => {
    clearPendingEqSync();
    setConfirmDeletePreset(null);
    const next: EqConfig = {
      enabled: true,
      preampDb: preset.preampDb,
      bandsDb: [...preset.bandsDb],
    };
    latestDraftEqRef.current = next;
    latestPresetRef.current = preset.name;
    setDraftEq(next);
    setActivePresetName(preset.name);
    void applyEq(next, preset.name);
  };

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Audio Settings and 10-Band EQ"
      className="fixed inset-0 z-[60] flex flex-col bg-black/95 pt-safe pb-safe backdrop-blur-md md:items-center md:justify-center md:bg-black/80 md:p-6"
    >
      <div className="flex h-full w-full flex-col overflow-hidden bg-[#090607] md:h-auto md:max-h-[90vh] md:max-w-2xl md:rounded-3xl md:border md:border-[#2A1619] md:shadow-2xl">
        {/* Header */}
        <header className="flex shrink-0 items-center justify-between border-b border-[#2A1619] px-4 py-3">
          <button
            type="button"
            onClick={() => setAudioSettingsOpen(false)}
            className="flex h-11 w-11 items-center justify-center rounded-full text-white hover:bg-white/10 md:hidden"
            aria-label="Close Audio Settings"
          >
            <ChevronDown size={24} />
          </button>

          <div className="flex items-center gap-2">
            <SlidersHorizontal size={18} className="text-[#EF4444]" />
            <h2 className="text-lg font-bold text-white">EQ, Crossfade & Speed</h2>
          </div>

          <button
            type="button"
            onClick={() => setAudioSettingsOpen(false)}
            className="hidden md:flex h-10 w-10 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
            aria-label="Close Audio Settings"
          >
            <X size={20} />
          </button>
        </header>

        <div className="flex-1 overflow-y-auto px-4 py-4 space-y-5 marcy-scroll">
          {/* EQ Section */}
          <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <h3 className="text-sm font-bold text-white">
                  10-Band Graphic Equalizer
                </h3>
                <p className="text-xs text-[#A1A1AA]">
                  {draftEq.enabled
                    ? activePresetName || "Custom Curve"
                    : "Bypassed"}
                </p>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={handleResetFlat}
                  className="flex min-h-[38px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-[#A1A1AA] hover:text-white"
                >
                  <RotateCcw size={13} />
                  <span>Flat</span>
                </button>
                <button
                  type="button"
                  onClick={handleToggleEnabled}
                  className={`min-h-[38px] rounded-xl px-3.5 text-xs font-bold transition ${
                    draftEq.enabled
                      ? "bg-[#B91C1C] text-white"
                      : "border border-[#2A1619] bg-[#161012] text-[#A1A1AA]"
                  }`}
                >
                  {draftEq.enabled ? "EQ On" : "EQ Off"}
                </button>
              </div>
            </div>

            {/* Live SVG Curve */}
            <div className="relative flex items-stretch gap-2 overflow-hidden rounded-xl border border-[#2A1619] bg-black/70 p-2">
              <div
                aria-hidden="true"
                className="flex w-7 shrink-0 flex-col justify-between py-1 text-right text-[9px] font-medium tabular-nums text-[#A1A1AA]"
              >
                <span>+12</span>
                <span>0</span>
                <span>-12</span>
              </div>
              <svg
                viewBox={`0 0 ${svgCurve.w} ${svgCurve.h}`}
                className="h-20 flex-1"
                aria-hidden="true"
              >
                <defs>
                  <linearGradient id="marcyEqFill" x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stopColor="#EF4444" stopOpacity="0.4" />
                    <stop offset="100%" stopColor="#991B1B" stopOpacity="0.02" />
                  </linearGradient>
                </defs>
                <line
                  x1="0"
                  y1={svgCurve.h / 2}
                  x2={svgCurve.w}
                  y2={svgCurve.h / 2}
                  stroke="rgba(255,255,255,0.14)"
                  strokeDasharray="4 4"
                />
                <path d={svgCurve.areaPath} fill="url(#marcyEqFill)" />
                <path
                  d={svgCurve.linePath}
                  fill="none"
                  stroke={draftEq.enabled ? "#EF4444" : "#A1A1AA"}
                  strokeWidth="2.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
                {svgCurve.pts.map((pt, i) => (
                  <circle
                    key={i}
                    cx={pt.x}
                    cy={pt.y}
                    r="3.5"
                    fill={draftEq.enabled ? "#F87171" : "#A1A1AA"}
                    stroke="#FFFFFF"
                    strokeWidth="1.2"
                  />
                ))}
              </svg>
            </div>

            {/* 10 Vertical Crimson Sliders */}
            <div className="flex gap-1.5 overflow-x-auto pb-1 pt-1 no-scrollbar md:grid md:grid-cols-10 md:gap-1 md:overflow-visible">
              {EQ_BAND_LABELS.map((label, idx) => (
                <VerticalBandSlider
                  key={label}
                  label={label}
                  valueDb={draftEq.bandsDb[idx] ?? 0}
                  disabled={!draftEq.enabled}
                  onChange={(db) => handleBandChange(idx, db)}
                  onDragChange={(dragging) => {
                    isDraggingEqRef.current = dragging;
                  }}
                  onCommit={commitLatestEq}
                />
              ))}
            </div>

            {/* Preamp gain (-12 to +12 dB, 0.5 dB step); positive values warn about headroom */}
            <div className="space-y-1 pt-1">
              <div className="flex items-center justify-between text-xs">
                <span className="font-semibold text-[#A1A1AA]">Preamp</span>
                <span
                  className={`font-semibold tabular-nums ${
                    draftEq.preampDb > 0 ? "text-warning-soft" : "text-white"
                  }`}
                >
                  {draftEq.preampDb > 0
                    ? `+${draftEq.preampDb.toFixed(1)} dB · Headroom`
                    : `${draftEq.preampDb.toFixed(1)} dB`}
                </span>
              </div>
              <input
                type="range"
                min={-12}
                max={12}
                step={0.5}
                value={draftEq.preampDb}
                onPointerDown={() => {
                  isDraggingEqRef.current = true;
                }}
                onChange={(e) => {
                  const preampDb = Number(e.target.value);
                  const next = { ...latestDraftEqRef.current, preampDb };
                  latestDraftEqRef.current = next;
                  setDraftEq(next);
                  scheduleEqSync(next, latestPresetRef.current);
                }}
                onPointerUp={() => {
                  isDraggingEqRef.current = false;
                  commitLatestEq();
                }}
                onPointerCancel={() => {
                  isDraggingEqRef.current = false;
                  commitLatestEq();
                }}
                onBlur={() => {
                  isDraggingEqRef.current = false;
                }}
                className="marcy-slider min-h-[32px] w-full"
                aria-label="Preamp gain"
              />
            </div>

            {/* Presets */}
            <div className="space-y-2 pt-1">
              <div className="flex flex-wrap gap-1.5">
                {eqPresets.map((preset) => {
                  const selected = activePresetName === preset.name;
                  return (
                    <button
                      key={preset.name}
                      type="button"
                      onClick={() => handleSelectPreset(preset)}
                      className={`min-h-[38px] rounded-full border px-3.5 text-xs font-semibold transition ${
                        selected
                          ? "border-[#EF4444] bg-[#B91C1C] text-white"
                          : "border-[#2A1619] bg-[#161012] text-[#A1A1AA] hover:text-white"
                      }`}
                    >
                      {preset.name}
                    </button>
                  );
                })}
              </div>

              {/* Built-in preset protection + two-step inline delete confirmation for custom presets */}
              {(() => {
                const selectedCustom = eqPresets.find(
                  (p) => p.name === activePresetName && !p.isBuiltin
                );
                if (!selectedCustom) return null;
                return confirmDeletePreset === selectedCustom.name ? (
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-danger/50 bg-[#1F0C0E] px-3 py-2 text-xs">
                    <span className="text-danger-soft">
                      Delete preset &ldquo;{selectedCustom.name}&rdquo;?
                    </span>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => setConfirmDeletePreset(null)}
                        className="min-h-[34px] rounded-lg border border-[#2A1619] bg-[#161012] px-3 font-semibold text-[#A1A1AA] hover:text-white"
                      >
                        Cancel
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          setConfirmDeletePreset(null);
                          void deletePreset(selectedCustom.name);
                        }}
                        className="min-h-[34px] rounded-lg bg-danger px-3 font-bold text-white hover:bg-[#B91C1C]"
                      >
                        Confirm Delete
                      </button>
                    </div>
                  </div>
                ) : (
                  <div className="flex justify-end">
                    <button
                      type="button"
                      onClick={() => setConfirmDeletePreset(selectedCustom.name)}
                      className="flex min-h-[34px] items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium text-[#A1A1AA] transition hover:bg-white/5 hover:text-danger-soft"
                    >
                      <Trash2 size={13} />
                      <span>Delete &ldquo;{selectedCustom.name}&rdquo;</span>
                    </button>
                  </div>
                );
              })()}

              <div className="flex gap-2">
                <input
                  type="text"
                  value={newPresetName}
                  onChange={(e) => setNewPresetName(e.target.value)}
                  placeholder="Save custom preset name..."
                  aria-label="Custom EQ preset name"
                  className="min-h-[42px] flex-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444] focus-visible:ring-2 focus-visible:ring-[#EF4444]/40"
                />
                <button
                  type="button"
                  disabled={!newPresetName.trim()}
                  onClick={async () => {
                    const name = newPresetName.trim();
                    if (!name) return;
                    const ok = await savePreset(
                      name,
                      latestDraftEqRef.current.preampDb,
                      latestDraftEqRef.current.bandsDb
                    );
                    if (ok) {
                      setConfirmDeletePreset(null);
                      latestPresetRef.current = name;
                      setActivePresetName(name);
                      setNewPresetName("");
                    }
                  }}
                  className="flex min-h-[42px] items-center gap-1.5 rounded-xl bg-[#B91C1C] px-3.5 text-xs font-bold text-white hover:bg-[#991B1B] disabled:opacity-40"
                >
                  <Save size={14} />
                  <span>Save</span>
                </button>
              </div>
            </div>
          </section>

          {/* Crossfade */}
          <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div>
                <h3 className="text-sm font-bold text-white">Crossfade</h3>
                <p className="text-xs text-[#A1A1AA]">
                  Smooth overlap between consecutive songs
                </p>
              </div>
              <span className="text-sm font-bold tabular-nums text-[#F87171]">
                {requestedCf === 0 ? "Off" : `${(requestedCf / 1000).toFixed(1)}s`}
              </span>
            </div>

            {isBook && (
              <div className="rounded-xl border border-[#991B1B]/50 bg-[#991B1B]/20 px-3 py-2 text-xs font-medium text-[#F87171]">
                Automatically disabled while playing audiobooks.
              </div>
            )}

            <input
              type="range"
              min={0}
              max={12000}
              step={500}
              value={requestedCf}
              onChange={(e) => void setCrossfade(Number(e.target.value))}
              className="marcy-slider min-h-[34px] w-full"
              aria-label="Crossfade duration"
            />
            <div className="flex justify-between text-[11px] text-[#A1A1AA]">
              <span>Off</span>
              <span>6s</span>
              <span>12s</span>
            </div>
          </section>

          {/* Playback Speed */}
          <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
            <div className="flex items-center justify-between gap-2">
              <div>
                <h3 className="text-sm font-bold text-white">
                  Playback Speed (Pitch-Preserved)
                </h3>
                <p className="text-xs text-[#A1A1AA]">
                  {isBook
                    ? "Saved specifically for this audiobook"
                    : "Applies to music playback"}
                </p>
              </div>
              <span className="text-sm font-bold tabular-nums text-[#F87171]">
                {formatSpeed(speed)}
              </span>
            </div>

            <input
              type="range"
              min={0.5}
              max={3.0}
              step={0.05}
              value={speed}
              onChange={(e) => void setSpeed(Number(e.target.value))}
              className="marcy-slider min-h-[34px] w-full"
              aria-label="Playback speed"
            />

            <div className="flex flex-wrap gap-1.5">
              {[0.75, 1, 1.25, 1.5, 1.75, 2, 2.5].map((presetSpeed) => {
                const active = Math.abs(speed - presetSpeed) < 0.02;
                return (
                  <button
                    key={presetSpeed}
                    type="button"
                    onClick={() => void setSpeed(presetSpeed)}
                    className={`min-h-[38px] rounded-full px-3.5 text-xs font-bold tabular-nums transition ${
                      active
                        ? "bg-[#B91C1C] text-white"
                        : "border border-[#2A1619] bg-[#161012] text-[#A1A1AA] hover:text-white"
                    }`}
                  >
                    {formatSpeed(presetSpeed)}
                  </button>
                );
              })}
            </div>
          </section>

          {/* Queue Swipe Gestures Settings */}
          <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
            <div>
              <h3 className="text-sm font-bold text-white">Queue Gestures</h3>
              <p className="text-xs text-[#A1A1AA]">
                Customize swipe actions inside the Queue screen
              </p>
            </div>

            <div className="flex items-center justify-between gap-3 pt-1">
              <div className="min-w-0">
                <div className="text-xs font-semibold text-white">
                  Swipe right to queue next
                </div>
                <div className="text-[11px] text-[#A1A1AA]">
                  Stacks swiped songs underneath each other
                </div>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={queueSwipeRightEnabled}
                aria-label="Swipe right to queue next"
                onClick={() =>
                  setQueueSwipeRightEnabled(!queueSwipeRightEnabled)
                }
                className={`relative h-7 w-12 shrink-0 rounded-full transition ${
                  queueSwipeRightEnabled ? "bg-[#B91C1C]" : "bg-white/15"
                }`}
              >
                <span
                  className={`block h-5 w-5 rounded-full bg-white transition-transform ${
                    queueSwipeRightEnabled ? "translate-x-6" : "translate-x-1"
                  }`}
                />
              </button>
            </div>

            <div className="flex items-center justify-between gap-3 border-t border-[#2A1619]/70 pt-3">
              <div className="min-w-0">
                <div className="text-xs font-semibold text-white">
                  Swipe left to remove from queue
                </div>
                <div className="text-[11px] text-[#A1A1AA]">
                  Swipe right-to-left on a song to delete it
                </div>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={queueSwipeLeftEnabled}
                aria-label="Swipe left to remove from queue"
                onClick={() => setQueueSwipeLeftEnabled(!queueSwipeLeftEnabled)}
                className={`relative h-7 w-12 shrink-0 rounded-full transition ${
                  queueSwipeLeftEnabled ? "bg-[#B91C1C]" : "bg-white/15"
                }`}
              >
                <span
                  className={`block h-5 w-5 rounded-full bg-white transition-transform ${
                    queueSwipeLeftEnabled ? "translate-x-6" : "translate-x-1"
                  }`}
                />
              </button>
            </div>
          </section>

          {/* Android foreground-service battery reliability banner (hidden on desktop) */}
          {isAndroid && (
            <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
              <div className="flex items-start justify-between gap-3">
                <div className="flex items-start gap-2.5 min-w-0">
                  {batteryOptimizationIgnored ? (
                    <CheckCircle2
                      size={18}
                      className="mt-0.5 shrink-0 text-emerald-400"
                    />
                  ) : (
                    <BatteryCharging
                      size={18}
                      className="mt-0.5 shrink-0 text-[#F87171]"
                    />
                  )}
                  <div className="min-w-0">
                    <h3 className="text-sm font-bold text-white">
                      Car &amp; Background Reliability
                    </h3>
                    <p className="mt-0.5 text-[11px] leading-relaxed text-[#A1A1AA]">
                      {batteryOptimizationIgnored
                        ? "Unrestricted battery access active. Playback stays alive with screen off and Bluetooth car controls."
                        : "Marcy uses Android's foreground media service for screen-off and car playback. If your device's battery saver still interrupts audio, open Battery Optimization Settings to set Marcy to Unrestricted."}
                    </p>
                  </div>
                </div>
                <span
                  className={`shrink-0 rounded-full px-2.5 py-0.5 text-[10px] font-bold uppercase tracking-wide ${
                    batteryOptimizationIgnored
                      ? "bg-emerald-500/15 text-emerald-300 border border-emerald-500/30"
                      : "bg-[#B91C1C]/20 text-[#F87171] border border-[#EF4444]/40"
                  }`}
                >
                  {batteryOptimizationIgnored ? "Unrestricted" : "Optimized"}
                </span>
              </div>

              {!batteryOptimizationIgnored && (
                <button
                  type="button"
                  onClick={() => void openBatterySettings()}
                  className="flex min-h-[44px] w-full items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white transition hover:bg-[#991B1B]"
                >
                  <BatteryCharging size={15} />
                  <span>Open Battery Optimization Settings</span>
                </button>
              )}
            </section>
          )}
        </div>
      </div>
    </div>
  );
}
