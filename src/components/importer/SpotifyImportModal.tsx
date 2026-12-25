/**
 * @file SpotifyImportModal.tsx
 *
 * Modal dialog for importing and resyncing Spotify playlists, albums, and
 * tracks via `spotDL`. Adapts to platform:
 * - Android (`isAndroid === true`): displays a 3-step guide explaining how to
 *   download playlists on desktop (Marcy Desktop or spotDL) and import the
 *   transferred folder via `addFolder("music")`.
 * - Desktop (`isAndroid === false`): provides one-click spotDL/FFmpeg setup,
 *   clipboard-first `Paste & Import`, debounced oEmbed URL preview, live
 *   progress/log/filterable track activity UI, previously imported playlist
 *   resync, format/folder/API settings, and clean spotDL uninstall.
 *
 * Cross-layer connections & Tauri events:
 * - Invokes IPC helpers in `src/api/importer.ts` (`checkImporterStatus`,
 *   `installImporterTools`, `uninstallImporterTools`, `saveImporterSettings`,
 *   `previewSpotifyUrl`, `startSpotifyImport`, `cancelSpotifyImport`,
 *   `readClipboardText`) and `pickFolder` from `src/api/audio.ts`.
 * - Live progress events are NOT subscribed directly inside this modal:
 *   `useMarcyStore.init()` attaches `onSpotifySetupProgress`
 *   (`marcy://spotify-setup-progress`) and `onSpotifyImportProgress`
 *   (`marcy://spotify-import-progress`) with a `cancelled` cleanup flag for
 *   React StrictMode / async teardown safety, then streams events into
 *   `spotifySetupProgress`, `spotifyImportProgress`, `spotifyImportEvents`
 *   (newest-first, capped at 1000), and `spotifyImportLogs` (capped at 150).
 * - Uses `useDialogFocusTrap` for keyboard Tab trapping and Escape dismissal.
 *
 * Critical invariants:
 * - Mounted at `z-[70]` — above `z-[60]` drawers, below `CarModeOverlay`
 *   (`z-[72]`), `TrackActionMenu` (`z-[75]`), `SleepTimerModal` (`z-[76]`),
 *   and `ToastBanner` (`z-[80]`).
 * - `previewSeqRef` monotonic sequence guard + `clearTimeout` cleanup prevent
 *   stale debounced `previewSpotifyUrl` responses from overwriting newer input
 *   or updating state after close/re-run under React StrictMode.
 */

import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertCircle,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  ClipboardPaste,
  Copy,
  Download,
  ExternalLink,
  FolderOpen,
  FolderPlus,
  Loader2,
  Music,
  Play,
  RefreshCw,
  Settings2,
  SkipForward,
  SlidersHorizontal,
  Smartphone,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { pickFolder } from "../../api/audio";
import {
  type ImporterAudioFormat,
  type ImporterSettings,
  type SpotifyUrlPreview,
  cancelSpotifyImport,
  checkImporterStatus,
  installImporterTools,
  previewSpotifyUrl,
  readClipboardText,
  saveImporterSettings,
  startSpotifyImport,
  uninstallImporterTools,
} from "../../api/importer";
import { useDialogFocusTrap } from "../../hooks/useDialogFocusTrap";
import { useMarcyStore } from "../../store/useMarcyStore";
import { formatRelativeDate } from "../../utils/format";

const MARCY_RELEASES_URL =
  "https://github.com/TrevorWade/Marcy/releases/latest";
const SPOTDL_GITHUB_URL = "https://github.com/spotDL/spotify-downloader";
const AUDIO_FORMATS: ImporterAudioFormat[] = ["mp3", "m4a", "flac", "ogg"];
type EventFilter = "all" | "downloaded" | "skipped" | "failed";

/**
 * Fast client-side check for supported Spotify HTTP(S) share links, short
 * links (`spotify.link`, `spoti.fi`), and `spotify:` URIs before invoking
 * the backend oEmbed preview IPC.
 */
function looksLikeSpotifyInput(raw: string): boolean {
  const s = raw.trim().toLowerCase();
  return (
    s.startsWith("https://open.spotify.com/") ||
    s.startsWith("http://open.spotify.com/") ||
    s.startsWith("https://play.spotify.com/") ||
    s.startsWith("https://spotify.link/") ||
    s.startsWith("https://spoti.fi/") ||
    s.startsWith("spotify:")
  );
}

/**
 * Renders the Spotify Importer modal (`z-[70]`). Returns `null` when
 * `spotifyImportOpen` is false; live import state persists in `useMarcyStore`
 * so closing the modal does not cancel an active download job.
 */
export function SpotifyImportModal() {
  const open = useMarcyStore((s) => s.spotifyImportOpen);
  const isAndroid = useMarcyStore((s) => s.isAndroid);
  const tracks = useMarcyStore((s) => s.tracks);
  const importerStatus = useMarcyStore((s) => s.importerStatus);
  const importerSettings = useMarcyStore((s) => s.importerSettings);
  const spotifyImports = useMarcyStore((s) => s.spotifyImports);
  const spotifyImportProgress = useMarcyStore((s) => s.spotifyImportProgress);
  const spotifyImportEvents = useMarcyStore((s) => s.spotifyImportEvents);
  const spotifyImportLogs = useMarcyStore((s) => s.spotifyImportLogs);
  const spotifySetupProgress = useMarcyStore((s) => s.spotifySetupProgress);

  const setSpotifyImportOpen = useMarcyStore((s) => s.setSpotifyImportOpen);
  const refreshImporterState = useMarcyStore((s) => s.refreshImporterState);
  const setImporterSettingsState = useMarcyStore(
    (s) => s.setImporterSettingsState
  );
  const setImporterStatusState = useMarcyStore((s) => s.setImporterStatusState);
  const syncSpotifyPlaylist = useMarcyStore((s) => s.syncSpotifyPlaylist);
  const clearSpotifyImportProgress = useMarcyStore(
    (s) => s.clearSpotifyImportProgress
  );
  const addFolder = useMarcyStore((s) => s.addFolder);
  const openPlaylist = useMarcyStore((s) => s.openPlaylist);
  const playContext = useMarcyStore((s) => s.playContext);
  const setNotice = useMarcyStore((s) => s.setNotice);

  const [urlInput, setUrlInput] = useState("");
  const [preview, setPreview] = useState<SpotifyUrlPreview | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [installingTools, setInstallingTools] = useState(false);
  const [uninstallingTools, setUninstallingTools] = useState(false);
  const [confirmUninstall, setConfirmUninstall] = useState(false);
  const [uninstallSummary, setUninstallSummary] = useState<string | null>(null);
  const [startingImport, setStartingImport] = useState(false);

  const [guideExpanded, setGuideExpanded] = useState(true);
  const [settingsExpanded, setSettingsExpanded] = useState(false);
  const [logsExpanded, setLogsExpanded] = useState(false);
  const [eventFilter, setEventFilter] = useState<EventFilter>("all");
  const [visibleEventsCount, setVisibleEventsCount] = useState(100);
  const [copiedWhich, setCopiedWhich] = useState<"marcy" | "spotdl" | null>(
    null
  );

  // Local editable copy of settings
  const [draftSettings, setDraftSettings] = useState<ImporterSettings>({
    downloadRoot: "",
    audioFormat: "mp3",
    spotifyClientId: "",
    spotifyClientSecret: "",
  });
  const [savingSettings, setSavingSettings] = useState(false);

  // Monotonic token guarding async oEmbed preview responses against races
  // and StrictMode double-invocations.
  const previewSeqRef = useRef(0);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useDialogFocusTrap(open, dialogRef, () => setSpotifyImportOpen(false));

  // Sync draft settings whenever store settings load
  useEffect(() => {
    if (importerSettings) {
      setDraftSettings(importerSettings);
    }
  }, [importerSettings]);

  // Collapse the 3-step guide automatically once the user already has imports
  useEffect(() => {
    if (open && spotifyImports.length > 0) {
      setGuideExpanded(false);
    }
  }, [open, spotifyImports.length]);

  // Debounced (350 ms) URL preview while typing/pasting on desktop.
  // Each effect run increments previewSeqRef and clears its pending timer on
  // cleanup (including modal close and React StrictMode remounts) so stale
  // previewSpotifyUrl IPC responses cannot overwrite current state.
  useEffect(() => {
    if (!open || isAndroid) return;
    const trimmed = urlInput.trim();
    if (!trimmed) {
      setPreview(null);
      setLocalError(null);
      setPreviewLoading(false);
      return;
    }
    if (!looksLikeSpotifyInput(trimmed)) {
      setPreview(null);
      setPreviewLoading(false);
      return;
    }

    const seq = ++previewSeqRef.current;
    setPreviewLoading(true);
    setLocalError(null);

    const timer = window.setTimeout(() => {
      void previewSpotifyUrl(trimmed)
        .then((res) => {
          if (previewSeqRef.current === seq) {
            setPreview(res);
            setPreviewLoading(false);
          }
        })
        .catch((err) => {
          if (previewSeqRef.current === seq) {
            setPreview(null);
            setPreviewLoading(false);
            setLocalError(err instanceof Error ? err.message : String(err));
          }
        });
    }, 350);

    return () => window.clearTimeout(timer);
  }, [urlInput, open, isAndroid]);

  const importedFolderTracks = useMemo(() => {
    const fid = spotifyImportProgress?.folderId;
    if (!fid) return [];
    return tracks.filter((t) => t.folderId === fid && t.mediaType === "music");
  }, [tracks, spotifyImportProgress?.folderId]);

  // Reset activity list filter and pagination window whenever a new job starts.
  useEffect(() => {
    setEventFilter("all");
    setVisibleEventsCount(100);
  }, [spotifyImportProgress?.jobId]);

  useEffect(() => {
    setVisibleEventsCount(100);
  }, [eventFilter]);

  const filteredEvents = useMemo(() => {
    if (eventFilter === "all") return spotifyImportEvents;
    return spotifyImportEvents.filter((ev) => ev.status === eventFilter);
  }, [spotifyImportEvents, eventFilter]);

  if (!open) return null;

  const isJobRunning = Boolean(
    spotifyImportProgress &&
      ["resolving", "downloading", "scanning"].includes(
        spotifyImportProgress.phase
      )
  );

  // Cap active download bar at 98% until backend enters "scanning" or "done"
  // so the bar does not look finished while the last track/scan is completing.
  const progressPct = (() => {
    if (!spotifyImportProgress) return 0;
    if (
      spotifyImportProgress.phase === "done" ||
      spotifyImportProgress.phase === "scanning"
    ) {
      return 100;
    }
    const total = spotifyImportProgress.totalTracks ?? 0;
    if (total <= 0) return 0;
    const processed =
      spotifyImportProgress.downloadedCount +
      spotifyImportProgress.skippedCount +
      spotifyImportProgress.failedCount;
    return Math.min(98, Math.round((processed / total) * 100));
  })();

  const effectiveDownloadRoot =
    draftSettings.downloadRoot.trim() ||
    importerStatus?.defaultDownloadRoot ||
    "Music/Marcy Imports";

  const copyLink = async (which: "marcy" | "spotdl", text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedWhich(which);
      window.setTimeout(() => setCopiedWhich(null), 2000);
    } catch {
      setNotice(`Copy link: ${text}`);
    }
  };

  const handleInstallTools = async () => {
    setLocalError(null);
    setUninstallSummary(null);
    setInstallingTools(true);
    try {
      const nextStatus = await installImporterTools();
      setImporterStatusState(nextStatus);
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    } finally {
      setInstallingTools(false);
    }
  };

  /**
   * Uninstalls Marcy-managed spotDL/FFmpeg binaries and resets importer state,
   * while leaving downloaded music files in the user's library intact.
   */
  const handleUninstallTools = async () => {
    setLocalError(null);
    setUninstallSummary(null);
    setUninstallingTools(true);
    try {
      const res = await uninstallImporterTools();
      setImporterStatusState(res.status);
      setImporterSettingsState({
        downloadRoot: "",
        audioFormat: "mp3",
        spotifyClientId: "",
        spotifyClientSecret: "",
      });
      setDraftSettings({
        downloadRoot: "",
        audioFormat: "mp3",
        spotifyClientId: "",
        spotifyClientSecret: "",
      });
      clearSpotifyImportProgress();
      setPreview(null);
      setUrlInput("");
      setConfirmUninstall(false);
      await refreshImporterState();

      const freedMb = (res.bytesFreed / 1_048_576).toFixed(1);
      const removedAny =
        res.removedToolsDir || res.removedSpotdlHome || res.removedArchives > 0;
      let summary = removedAny
        ? `Uninstalled spotDL engine and cleanup files (${freedMb} MB freed). Your downloaded music stays in Marcy.`
        : "Cleaned up importer settings. No Marcy-managed spotDL files remained on disk.";
      if (res.status.spotdlFound || res.status.ffmpegFound) {
        summary +=
          " Note: a separate system-wide installation on your PATH was left untouched.";
      }
      setUninstallSummary(summary);
      setNotice("spotDL engine uninstalled cleanly.");
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    } finally {
      setUninstallingTools(false);
    }
  };

  /**
   * Reads clipboard text via WebView clipboard API first, falling back to the
   * Rust `read_clipboard_text` IPC helper when WebView denies permission.
   */
  const readAnyClipboard = async (): Promise<string> => {
    try {
      if (navigator.clipboard?.readText) {
        const text = await navigator.clipboard.readText();
        if (text && text.trim()) return text.trim();
      }
    } catch {
      // WebView clipboard permission denied; fall back to Rust helper
    }
    return (await readClipboardText()).trim();
  };

  /**
   * Resolves a Spotify URL to its canonical form via `previewSpotifyUrl`, then
   * starts a background import job. Progress streams back via `useMarcyStore`'s
   * `marcy://spotify-import-progress` listener.
   */
  const triggerImport = async (rawUrl: string) => {
    const clean = rawUrl.trim();
    if (!clean) {
      setLocalError("Paste a Spotify playlist, album, or track URL first.");
      return;
    }
    setLocalError(null);
    setStartingImport(true);
    try {
      const prev = await previewSpotifyUrl(clean);
      setPreview(prev);
      await startSpotifyImport(prev.canonicalUrl);
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    } finally {
      setStartingImport(false);
    }
  };

  /**
   * One-click workflow: verifies spotDL/FFmpeg readiness, prefers a Spotify
   * link from the clipboard over the text input, and starts importing.
   */
  const handlePasteAndImport = async () => {
    setLocalError(null);
    let status = importerStatus;
    if (!status) {
      try {
        status = await checkImporterStatus();
        setImporterStatusState(status);
      } catch (err) {
        setLocalError(err instanceof Error ? err.message : String(err));
        return;
      }
    }
    if (!status.ready) {
      setLocalError(
        "Click 'Install Importer Engine' above first (takes ~30 seconds once)."
      );
      return;
    }
    try {
      let targetUrl = "";
      try {
        const clip = await readAnyClipboard();
        if (clip && looksLikeSpotifyInput(clip)) {
          targetUrl = clip;
          setUrlInput(clip);
        }
      } catch {
        // Clipboard read failed or empty; fall back to urlInput below
      }

      if (!targetUrl && urlInput.trim() && looksLikeSpotifyInput(urlInput)) {
        targetUrl = urlInput.trim();
      }

      if (!targetUrl) {
        setLocalError(
          "Copy a Spotify link (Share → Copy link) or paste it in the box below, then click Paste & Import."
        );
        return;
      }

      await triggerImport(targetUrl);
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  };

  const handlePickDownloadFolder = async () => {
    try {
      const picked = await pickFolder();
      if (picked) {
        setDraftSettings((s) => ({ ...s, downloadRoot: picked.uri }));
      }
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSaveSettings = async () => {
    setLocalError(null);
    setSavingSettings(true);
    try {
      const saved = await saveImporterSettings(draftSettings);
      setImporterSettingsState(saved);
      setDraftSettings(saved);
      setNotice("Spotify importer settings saved.");
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    } finally {
      setSavingSettings(false);
    }
  };

  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      role="dialog"
      aria-modal="true"
      aria-label="Import from Spotify"
      className="fixed inset-0 z-[70] flex items-center justify-center bg-black/85 p-3 sm:p-4 backdrop-blur-md"
    >
      <div className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-3xl border border-[#2A1619] bg-[#0B0708] shadow-2xl">
        {/* Modal Header */}
        <header className="flex shrink-0 items-center justify-between border-b border-[#2A1619] px-5 py-3.5">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-[#B91C1C]/20 text-[#EF4444]">
              <Download size={17} />
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <h2 className="truncate text-base font-bold text-white">
                  Import from Spotify
                </h2>
                {!isAndroid && importerStatus && (
                  <span
                    className={`rounded-full px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide ${
                      importerStatus.ready
                        ? "border border-emerald-500/30 bg-emerald-500/15 text-emerald-300"
                        : "border border-[#EF4444]/40 bg-[#B91C1C]/20 text-[#F87171]"
                    }`}
                  >
                    {importerStatus.ready ? "spotDL Ready" : "Setup Needed"}
                  </span>
                )}
              </div>
              {!isAndroid && (
                <p className="text-[11px] leading-snug text-[#A1A1AA]">
                  Powered by spotDL · Skips duplicates &amp; pulls new songs automatically
                </p>
              )}
            </div>
          </div>

          <button
            type="button"
            onClick={() => setSpotifyImportOpen(false)}
            className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
            aria-label="Close Spotify Importer"
          >
            <X size={18} />
          </button>
        </header>

        {/* Scrollable Content */}
        <div className="flex-1 overflow-y-auto overflow-x-hidden p-4 sm:p-5 space-y-4 marcy-scroll">
          {isAndroid ? (
            /* ================= ANDROID MOBILE GUIDE SCREEN ================= */
            <div className="min-w-0 space-y-4">
              <div className="rounded-2xl border border-[#2A1619] bg-gradient-to-br from-[#230B10] via-[#120A0C] to-[#0B0708] p-4">
                <div className="flex items-start gap-3">
                  <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-[#B91C1C]/25 text-[#F87171]">
                    <Smartphone size={20} />
                  </div>
                  <div className="min-w-0 flex-1">
                    <h3 className="text-sm font-bold text-white">
                      Download on Your Computer, Listen Offline Here
                    </h3>
                    <p className="mt-1 break-words text-xs leading-relaxed text-[#A1A1AA]">
                      Marcy relies on the open-source GitHub project{" "}
                      <strong className="text-white">spotDL</strong> to download
                      Spotify playlists. Because spotDL depends on desktop
                      tooling (Python and FFmpeg), it cannot run directly inside
                      an Android app. Download any public playlist on your
                      computer, transfer the folder to your phone, and Marcy will
                      turn it into an offline playlist.
                    </p>
                  </div>
                </div>
              </div>

              <div className="space-y-3">
                {/* Step 1 */}
                <div className="min-w-0 overflow-hidden rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
                  <div className="flex items-center gap-2.5">
                    <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-[#B91C1C] text-xs font-bold text-white">
                      1
                    </span>
                    <h4 className="min-w-0 text-sm font-bold text-white">
                      Download your Spotify playlist on your computer
                    </h4>
                  </div>
                  <p className="text-xs text-[#A1A1AA]">
                    Pick either option on your PC, Mac, or Linux machine:
                  </p>

                  <div className="grid min-w-0 gap-2.5 sm:grid-cols-2">
                    <div className="min-w-0 overflow-hidden rounded-xl border border-[#2A1619] bg-black/50 p-3 space-y-2">
                      <div className="text-xs font-bold text-white">
                        Option A · Marcy Desktop (Windows)
                      </div>
                      <p className="break-words text-[11px] leading-relaxed text-[#A1A1AA]">
                        Built-in one-click <strong className="text-white">Paste &amp; Import</strong>{" "}
                        with automatic folder creation and duplicate-safe sync.
                      </p>
                      <div className="break-all rounded bg-black/70 px-2 py-1 font-mono text-[10px] text-[#F87171]">
                        github.com/TrevorWade/Marcy/releases/latest
                      </div>
                      <div className="flex flex-wrap gap-1.5 pt-0.5">
                        <a
                          href={MARCY_RELEASES_URL}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="inline-flex min-h-[34px] items-center gap-1.5 rounded-lg bg-[#B91C1C] px-2.5 text-[11px] font-bold text-white hover:bg-[#991B1B]"
                        >
                          <ExternalLink size={12} />
                          <span>Get Marcy PC</span>
                        </a>
                        <button
                          type="button"
                          onClick={() => void copyLink("marcy", MARCY_RELEASES_URL)}
                          className="inline-flex min-h-[34px] items-center gap-1 rounded-lg border border-[#2A1619] bg-[#161012] px-2.5 text-[11px] font-semibold text-[#A1A1AA] hover:text-white"
                        >
                          {copiedWhich === "marcy" ? (
                            <Check size={12} className="text-emerald-400" />
                          ) : (
                            <Copy size={12} />
                          )}
                          <span>{copiedWhich === "marcy" ? "Copied" : "Copy"}</span>
                        </button>
                      </div>
                    </div>

                    <div className="min-w-0 overflow-hidden rounded-xl border border-[#2A1619] bg-black/50 p-3 space-y-2">
                      <div className="text-xs font-bold text-white">
                        Option B · spotDL on GitHub
                      </div>
                      <p className="break-words text-[11px] leading-relaxed text-[#A1A1AA]">
                        Run the open-source <code className="text-[#F87171]">spotdl</code>{" "}
                        tool directly from GitHub on Windows, macOS, or Linux.
                      </p>
                      <div className="break-all rounded bg-black/70 px-2 py-1 font-mono text-[10px] text-[#F87171]">
                        github.com/spotDL/spotify-downloader
                      </div>
                      <div className="flex flex-wrap gap-1.5 pt-0.5">
                        <a
                          href={SPOTDL_GITHUB_URL}
                          target="_blank"
                          rel="noopener noreferrer"
                          className="inline-flex min-h-[34px] items-center gap-1.5 rounded-lg border border-[#2A1619] bg-[#161012] px-2.5 text-[11px] font-bold text-white hover:bg-[#22171B]"
                        >
                          <ExternalLink size={12} className="text-[#F87171]" />
                          <span>Open GitHub</span>
                        </a>
                        <button
                          type="button"
                          onClick={() => void copyLink("spotdl", SPOTDL_GITHUB_URL)}
                          className="inline-flex min-h-[34px] items-center gap-1 rounded-lg border border-[#2A1619] bg-[#161012] px-2.5 text-[11px] font-semibold text-[#A1A1AA] hover:text-white"
                        >
                          {copiedWhich === "spotdl" ? (
                            <Check size={12} className="text-emerald-400" />
                          ) : (
                            <Copy size={12} />
                          )}
                          <span>{copiedWhich === "spotdl" ? "Copied" : "Copy"}</span>
                        </button>
                      </div>
                    </div>
                  </div>
                </div>

                {/* Step 2 */}
                <div className="min-w-0 overflow-hidden rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-1.5">
                  <div className="flex items-center gap-2.5">
                    <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-[#B91C1C] text-xs font-bold text-white">
                      2
                    </span>
                    <h4 className="min-w-0 text-sm font-bold text-white">
                      Transfer the audio folder to your phone
                    </h4>
                  </div>
                  <p className="pl-8 min-w-0 break-words text-xs leading-relaxed text-[#A1A1AA]">
                    Once your songs are downloaded into a folder on your
                    computer, copy that folder onto your phone&apos;s storage
                    (for example into{" "}
                    <code className="break-all rounded bg-black/60 px-1.5 py-0.5 text-[#F87171]">
                      Music/Playlist Name/
                    </code>{" "}
                    over USB or cloud sync).
                  </p>
                </div>

                {/* Step 3 */}
                <div className="min-w-0 overflow-hidden rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
                  <div className="flex items-center gap-2.5">
                    <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-[#B91C1C] text-xs font-bold text-white">
                      3
                    </span>
                    <h4 className="min-w-0 text-sm font-bold text-white">
                      Open that folder in Marcy
                    </h4>
                  </div>
                  <p className="pl-8 min-w-0 break-words text-xs leading-relaxed text-[#A1A1AA]">
                    Tap below and pick the folder you copied over. Marcy
                    automatically scans every song, extracts cover art &amp;
                    lyrics, and turns it into a playable playlist.
                  </p>
                  <div className="pl-8">
                    <button
                      type="button"
                      onClick={() => {
                        setSpotifyImportOpen(false);
                        void addFolder("music");
                      }}
                      className="flex min-h-[48px] w-full items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-sm font-bold text-white shadow-[0_6px_22px_rgba(185,28,28,0.45)] transition hover:bg-[#991B1B]"
                    >
                      <FolderPlus size={18} />
                      <span>Add Music Folder</span>
                    </button>
                  </div>
                </div>
              </div>
            </div>
          ) : (
            /* ================= DESKTOP SEAMLESS IMPORTER ================= */
            <>
              {/* One-Click Auto-Setup Card (only when spotDL or FFmpeg missing) */}
              {importerStatus && !importerStatus.ready && (
                <section className="rounded-2xl border border-[#EF4444]/40 bg-gradient-to-br from-[#230B10] to-[#110C0D] p-4 space-y-3">
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div>
                      <h3 className="text-sm font-bold text-white">
                        One-Time Importer Engine Setup
                      </h3>
                      <p className="mt-0.5 text-xs text-[#A1A1AA]">
                        Marcy downloads the official{" "}
                        <strong className="text-white">spotDL</strong> binary
                        and <strong className="text-white">FFmpeg</strong> into
                        your local app folder — no terminal or Python needed.
                      </p>
                    </div>
                    <button
                      type="button"
                      disabled={installingTools}
                      onClick={() => void refreshImporterState()}
                      className="flex min-h-[34px] items-center gap-1.5 rounded-lg border border-[#2A1619] bg-black/50 px-2.5 text-[11px] font-semibold text-[#A1A1AA] hover:text-white disabled:opacity-40"
                    >
                      <RefreshCw size={12} />
                      <span>Recheck</span>
                    </button>
                  </div>

                  <div className="flex flex-wrap gap-2 text-[11px]">
                    <span
                      className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 font-semibold ${
                        importerStatus.spotdlFound
                          ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-300"
                          : "border-[#2A1619] bg-black/40 text-[#A1A1AA]"
                      }`}
                    >
                      {importerStatus.spotdlFound ? (
                        <CheckCircle2 size={13} />
                      ) : (
                        <AlertCircle size={13} className="text-[#F87171]" />
                      )}
                      <span>
                        spotDL:{" "}
                        {importerStatus.spotdlFound
                          ? importerStatus.spotdlSource ?? "Installed"
                          : "Missing"}
                      </span>
                    </span>

                    <span
                      className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 font-semibold ${
                        importerStatus.ffmpegFound
                          ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-300"
                          : "border-[#2A1619] bg-black/40 text-[#A1A1AA]"
                      }`}
                    >
                      {importerStatus.ffmpegFound ? (
                        <CheckCircle2 size={13} />
                      ) : (
                        <AlertCircle size={13} className="text-[#F87171]" />
                      )}
                      <span>
                        FFmpeg:{" "}
                        {importerStatus.ffmpegFound
                          ? importerStatus.ffmpegSource ?? "Installed"
                          : "Missing"}
                      </span>
                    </span>
                  </div>

                  {installingTools && spotifySetupProgress && (
                    <div className="space-y-1.5">
                      <div className="flex justify-between text-[11px] text-[#A1A1AA]">
                        <span>{spotifySetupProgress.message}</span>
                        {spotifySetupProgress.progressPct !== null && (
                          <span className="tabular-nums font-semibold text-white">
                            {spotifySetupProgress.progressPct}%
                          </span>
                        )}
                      </div>
                      <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/10">
                        <div
                          className="h-full rounded-full bg-gradient-to-r from-[#991B1B] to-[#EF4444] transition-all"
                          style={{
                            width: `${spotifySetupProgress.progressPct ?? 25}%`,
                          }}
                        />
                      </div>
                    </div>
                  )}

                  <button
                    type="button"
                    disabled={installingTools}
                    onClick={() => void handleInstallTools()}
                    className="flex min-h-[46px] w-full items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-sm font-bold text-white shadow-[0_6px_22px_rgba(185,28,28,0.45)] transition hover:bg-[#991B1B] disabled:opacity-60"
                  >
                    {installingTools ? (
                      <>
                        <Loader2 size={17} className="animate-spin" />
                        <span>Installing Importer Engine...</span>
                      </>
                    ) : (
                      <>
                        <Download size={17} />
                        <span>Install Importer Engine</span>
                      </>
                    )}
                  </button>
                </section>
              )}

              {/* Collapsible 3-Step Instructions */}
              <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] overflow-hidden">
                <button
                  type="button"
                  onClick={() => setGuideExpanded((v) => !v)}
                  className="flex w-full items-center justify-between px-4 py-3 text-left transition hover:bg-[#161012]"
                >
                  <span className="text-xs font-bold uppercase tracking-wider text-[#F87171]">
                    How to get your Spotify playlist URL
                  </span>
                  {guideExpanded ? (
                    <ChevronUp size={16} className="text-[#A1A1AA]" />
                  ) : (
                    <ChevronDown size={16} className="text-[#A1A1AA]" />
                  )}
                </button>
                {guideExpanded && (
                  <div className="border-t border-[#2A1619]/70 px-4 py-3 grid gap-2 sm:grid-cols-3 text-xs">
                    <div className="rounded-xl bg-black/40 p-2.5">
                      <div className="font-bold text-white">1. Open Spotify</div>
                      <p className="mt-0.5 text-[11px] text-[#A1A1AA]">
                        Go to any playlist, album, or track (playlists must be{" "}
                        <span className="text-white font-semibold">Public</span>
                        ).
                      </p>
                    </div>
                    <div className="rounded-xl bg-black/40 p-2.5">
                      <div className="font-bold text-white">
                        2. Share → Copy link
                      </div>
                      <p className="mt-0.5 text-[11px] text-[#A1A1AA]">
                        Click <span className="text-white font-semibold">•••</span>{" "}
                        → Share → Copy link to playlist.
                      </p>
                    </div>
                    <div className="rounded-xl bg-black/40 p-2.5">
                      <div className="font-bold text-white">
                        3. Paste &amp; Import
                      </div>
                      <p className="mt-0.5 text-[11px] text-[#A1A1AA]">
                        Click below. Re-runs skip existing songs and pull only
                        new ones.
                      </p>
                    </div>
                  </div>
                )}
              </section>

              {/* One-Click Paste & Import + Manual URL Input */}
              <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
                <button
                  type="button"
                  disabled={isJobRunning || startingImport || installingTools}
                  onClick={() => void handlePasteAndImport()}
                  className="flex min-h-[52px] w-full items-center justify-center gap-2.5 rounded-2xl bg-[#B91C1C] px-5 text-sm font-bold text-white shadow-[0_8px_28px_rgba(185,28,28,0.45)] transition hover:bg-[#991B1B] active:scale-[0.99] disabled:opacity-45"
                >
                  {startingImport ? (
                    <Loader2 size={18} className="animate-spin" />
                  ) : (
                    <ClipboardPaste size={18} />
                  )}
                  <span>
                    {startingImport
                      ? "Starting Import..."
                      : "Paste & Import from Clipboard"}
                  </span>
                </button>

                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (urlInput.trim() && importerStatus?.ready && !isJobRunning && !startingImport) {
                      void triggerImport(urlInput);
                    }
                  }}
                >
                  <input
                    type="text"
                    value={urlInput}
                    disabled={isJobRunning}
                    onChange={(e) => setUrlInput(e.target.value)}
                    placeholder="https://open.spotify.com/playlist/... (or just click Paste & Import above)"
                    aria-label="Spotify playlist, album, or track URL"
                    className="h-11 w-full rounded-xl border border-[#2A1619] bg-black px-3.5 text-xs text-white placeholder:text-[#A1A1AA] focus:border-[#EF4444] focus:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]/40 disabled:opacity-50"
                  />
                </form>

                {/* Instant oEmbed Playlist Preview Card */}
                {previewLoading && (
                  <div className="flex items-center gap-2 rounded-xl border border-[#2A1619] bg-black/50 px-3 py-2 text-xs text-[#A1A1AA]">
                    <Loader2 size={14} className="animate-spin text-[#EF4444]" />
                    <span>Looking up Spotify link...</span>
                  </div>
                )}

                {preview && !previewLoading && (
                  <div className="flex items-center gap-3 rounded-xl border border-[#2A1619] bg-black/60 p-2.5">
                    {preview.thumbnailUrl ? (
                      <img
                        src={preview.thumbnailUrl}
                        alt={preview.title}
                        className="h-12 w-12 shrink-0 rounded-lg object-cover border border-[#2A1619]"
                      />
                    ) : (
                      <div className="flex h-12 w-12 shrink-0 items-center justify-center rounded-lg border border-[#2A1619] bg-[#161012] text-[#F87171]">
                        <Music size={20} />
                      </div>
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span className="truncate text-sm font-bold text-white">
                          {preview.title}
                        </span>
                        <span className="shrink-0 rounded bg-[#161012] px-1.5 py-0.5 text-[10px] font-bold uppercase text-[#F87171]">
                          {preview.kind}
                        </span>
                      </div>
                      {preview.existingFolderId ? (
                        <div className="mt-0.5 truncate text-[11px] text-emerald-400">
                          Already in "{preview.existingFolderName}" — will skip
                          existing tracks &amp; pull only new songs
                        </div>
                      ) : (
                        <div className="mt-0.5 truncate text-[11px] text-[#A1A1AA]">
                          Creates folder playlist inside {effectiveDownloadRoot}
                        </div>
                      )}
                    </div>
                  </div>
                )}

                {localError && (
                  <div className="flex items-start gap-2 rounded-xl border border-[#EF4444]/40 bg-[#220E11] px-3 py-2.5 text-xs text-[#FCA5A5]">
                    <AlertCircle size={15} className="mt-0.5 shrink-0" />
                    <span>{localError}</span>
                  </div>
                )}

                {uninstallSummary && (
                  <div className="flex items-start gap-2 rounded-xl border border-emerald-500/35 bg-emerald-500/10 px-3 py-2.5 text-xs text-emerald-200">
                    <CheckCircle2 size={15} className="mt-0.5 shrink-0 text-emerald-400" />
                    <span>{uninstallSummary}</span>
                  </div>
                )}
              </section>

              {/* Live Download & Sync Progress Panel */}
              {spotifyImportProgress && (
                <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        {isJobRunning ? (
                          <Loader2
                            size={15}
                            className="shrink-0 animate-spin text-[#EF4444]"
                          />
                        ) : spotifyImportProgress.phase === "done" ? (
                          <CheckCircle2
                            size={15}
                            className="shrink-0 text-emerald-400"
                          />
                        ) : (
                          <AlertCircle
                            size={15}
                            className="shrink-0 text-[#F87171]"
                          />
                        )}
                        <h3 className="truncate text-sm font-bold text-white">
                          {spotifyImportProgress.playlistTitle}
                        </h3>
                      </div>
                      <p className="mt-0.5 truncate text-xs text-[#A1A1AA]">
                        {spotifyImportProgress.message}
                      </p>
                    </div>

                    <span className="shrink-0 rounded-full border border-[#2A1619] bg-black px-2.5 py-0.5 text-[10px] font-bold uppercase tracking-wider text-[#F87171]">
                      {spotifyImportProgress.phase}
                    </span>
                  </div>

                  {/* Progress Bar + Count */}
                  <div className="space-y-1.5">
                    <div className="flex items-center justify-between text-[11px] text-[#A1A1AA]">
                      <span>
                        {spotifyImportProgress.totalTracks
                          ? `${Math.min(
                              spotifyImportProgress.downloadedCount +
                                spotifyImportProgress.skippedCount +
                                spotifyImportProgress.failedCount,
                              spotifyImportProgress.totalTracks
                            )} / ${spotifyImportProgress.totalTracks} songs`
                          : `${
                              spotifyImportProgress.downloadedCount +
                              spotifyImportProgress.skippedCount +
                              spotifyImportProgress.failedCount
                            } processed`}
                      </span>
                      {spotifyImportProgress.totalTracks ? (
                        <span className="tabular-nums font-semibold text-white">
                          {progressPct}%
                        </span>
                      ) : null}
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-white/10">
                      {isJobRunning &&
                      (spotifyImportProgress.totalTracks ?? 0) === 0 ? (
                        <div className="h-full w-1/3 animate-pulse rounded-full bg-gradient-to-r from-[#991B1B] to-[#EF4444]" />
                      ) : (
                        <div
                          className={`h-full rounded-full transition-all ${
                            spotifyImportProgress.phase === "done"
                              ? "bg-emerald-500"
                              : "bg-gradient-to-r from-[#991B1B] to-[#EF4444]"
                          }`}
                          style={{ width: `${progressPct}%` }}
                        />
                      )}
                    </div>
                  </div>

                  {/* Stat Category Tabs (Clickable Filters) */}
                  <div
                    role="tablist"
                    aria-label="Filter tracks by import status"
                    className="grid grid-cols-3 gap-2 text-center"
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={eventFilter === "downloaded"}
                      onClick={() =>
                        setEventFilter((cur) =>
                          cur === "downloaded" ? "all" : "downloaded"
                        )
                      }
                      className={`rounded-xl border p-2 transition text-center ${
                        eventFilter === "downloaded"
                          ? "border-emerald-500/60 bg-emerald-500/10 ring-1 ring-emerald-500/30"
                          : "border-[#2A1619] bg-black/50 hover:bg-[#161012] hover:border-emerald-500/35"
                      }`}
                    >
                      <div className="text-base font-bold tabular-nums text-emerald-400">
                        {spotifyImportProgress.downloadedCount}
                      </div>
                      <div className="text-[10px] font-semibold uppercase tracking-wide text-[#A1A1AA]">
                        New Added
                      </div>
                    </button>

                    <button
                      type="button"
                      role="tab"
                      aria-selected={eventFilter === "skipped"}
                      onClick={() =>
                        setEventFilter((cur) =>
                          cur === "skipped" ? "all" : "skipped"
                        )
                      }
                      className={`rounded-xl border p-2 transition text-center ${
                        eventFilter === "skipped"
                          ? "border-white/40 bg-white/10 ring-1 ring-white/25"
                          : "border-[#2A1619] bg-black/50 hover:bg-[#161012] hover:border-white/25"
                      }`}
                    >
                      <div className="text-base font-bold tabular-nums text-white">
                        {spotifyImportProgress.skippedCount}
                      </div>
                      <div className="text-[10px] font-semibold uppercase tracking-wide text-[#A1A1AA]">
                        Skipped (Had)
                      </div>
                    </button>

                    <button
                      type="button"
                      role="tab"
                      aria-selected={eventFilter === "failed"}
                      onClick={() =>
                        setEventFilter((cur) =>
                          cur === "failed" ? "all" : "failed"
                        )
                      }
                      className={`rounded-xl border p-2 transition text-center ${
                        eventFilter === "failed"
                          ? "border-[#EF4444]/60 bg-[#B91C1C]/15 ring-1 ring-[#EF4444]/35"
                          : "border-[#2A1619] bg-black/50 hover:bg-[#161012] hover:border-[#EF4444]/35"
                      }`}
                    >
                      <div className="text-base font-bold tabular-nums text-[#F87171]">
                        {spotifyImportProgress.failedCount}
                      </div>
                      <div className="text-[10px] font-semibold uppercase tracking-wide text-[#A1A1AA]">
                        Failed
                      </div>
                    </button>
                  </div>

                  {spotifyImportProgress.error && (
                    <div className="rounded-xl border border-[#EF4444]/40 bg-[#220E11] px-3 py-2 text-xs text-[#FCA5A5]">
                      {spotifyImportProgress.error}
                    </div>
                  )}

                  {/* Categorized Track Activity Checklist */}
                  {(spotifyImportEvents.length > 0 || eventFilter !== "all") && (
                    <div className="space-y-1.5">
                      <div className="flex items-center justify-between px-1 text-[11px]">
                        <span className="font-semibold text-[#A1A1AA]">
                          {eventFilter === "all"
                            ? `All activity (${filteredEvents.length})`
                            : eventFilter === "downloaded"
                            ? `New Added (${filteredEvents.length})`
                            : eventFilter === "skipped"
                            ? `Skipped (Had) (${filteredEvents.length})`
                            : `Failed (${filteredEvents.length})`}
                        </span>
                        {eventFilter !== "all" ? (
                          <button
                            type="button"
                            onClick={() => setEventFilter("all")}
                            className="font-semibold text-[#F87171] hover:text-white"
                          >
                            Show all
                          </button>
                        ) : (
                          <span className="text-[#A1A1AA]">
                            Click a card above to filter
                          </span>
                        )}
                      </div>

                      <div className="max-h-52 overflow-y-auto rounded-xl border border-[#2A1619] bg-black/60 p-2 space-y-1 marcy-scroll">
                        {filteredEvents.length === 0 ? (
                          <div className="px-2 py-3 text-center text-xs text-[#A1A1AA]">
                            {eventFilter === "downloaded"
                              ? "No newly added tracks yet."
                              : eventFilter === "skipped"
                              ? "No skipped tracks yet."
                              : "No failed tracks."}
                          </div>
                        ) : (
                          <>
                            {filteredEvents
                              .slice(0, visibleEventsCount)
                              .map((ev, idx) => (
                                <div
                                  key={`${ev.status}-${ev.label}-${idx}`}
                                  className="flex items-center gap-2 px-1.5 py-0.5 text-xs"
                                >
                                  {ev.status === "downloaded" ? (
                                    <CheckCircle2
                                      size={13}
                                      className="shrink-0 text-emerald-400"
                                    />
                                  ) : ev.status === "skipped" ? (
                                    <SkipForward
                                      size={13}
                                      className="shrink-0 text-[#A1A1AA]"
                                    />
                                  ) : (
                                    <AlertCircle
                                      size={13}
                                      className="shrink-0 text-[#F87171]"
                                    />
                                  )}
                                  <span
                                    className={`truncate ${
                                      ev.status === "skipped"
                                        ? "text-[#A1A1AA]"
                                        : ev.status === "failed"
                                        ? "text-[#FCA5A5]"
                                        : "text-white"
                                    }`}
                                  >
                                    {ev.label}
                                  </span>
                                </div>
                              ))}
                            {filteredEvents.length > visibleEventsCount && (
                              <button
                                type="button"
                                onClick={() =>
                                  setVisibleEventsCount((n) => n + 100)
                                }
                                className="mt-1 min-h-[36px] w-full rounded-lg border border-[#2A1619] bg-[#110C0D] text-[11px] font-semibold text-[#F87171] hover:bg-[#161012]"
                              >
                                Show{" "}
                                {Math.min(
                                  100,
                                  filteredEvents.length - visibleEventsCount
                                )}{" "}
                                more (
                                {filteredEvents.length - visibleEventsCount}{" "}
                                remaining)
                              </button>
                            )}
                          </>
                        )}
                      </div>
                    </div>
                  )}

                  {/* Collapsible Raw Output Log */}
                  {spotifyImportLogs.length > 0 && (
                    <div>
                      <button
                        type="button"
                        onClick={() => setLogsExpanded((v) => !v)}
                        className="flex items-center gap-1.5 text-[11px] font-semibold text-[#A1A1AA] hover:text-white"
                      >
                        <Terminal size={12} />
                        <span>
                          {logsExpanded ? "Hide spotDL log" : "Show spotDL log"} (
                          {spotifyImportLogs.length})
                        </span>
                      </button>
                      {logsExpanded && (
                        <div className="mt-2 max-h-36 overflow-y-auto rounded-xl border border-[#2A1619] bg-black p-2.5 font-mono text-[10px] text-[#A1A1AA] space-y-0.5 marcy-scroll">
                          {spotifyImportLogs.map((line, i) => (
                            <div key={i} className="break-all">
                              {line}
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}

                  {/* Action Buttons */}
                  <div className="flex flex-wrap items-center gap-2 pt-1">
                    {isJobRunning ? (
                      <button
                        type="button"
                        onClick={() => void cancelSpotifyImport()}
                        className="flex min-h-[42px] items-center gap-1.5 rounded-xl border border-[#EF4444]/40 bg-[#220E11] px-4 text-xs font-bold text-[#FCA5A5] hover:bg-[#311216]"
                      >
                        <X size={14} />
                        <span>Cancel Import</span>
                      </button>
                    ) : (
                      <>
                        {spotifyImportProgress.folderId && (
                          <>
                            <button
                              type="button"
                              onClick={() => {
                                const fid = spotifyImportProgress.folderId;
                                setSpotifyImportOpen(false);
                                if (fid) openPlaylist(fid);
                              }}
                              className="flex min-h-[42px] items-center gap-1.5 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B]"
                            >
                              <FolderOpen size={14} />
                              <span>Open Playlist</span>
                            </button>
                            {importedFolderTracks.length > 0 && (
                              <button
                                type="button"
                                onClick={() => {
                                  const label =
                                    spotifyImportProgress.playlistTitle ||
                                    "Spotify Import";
                                  setSpotifyImportOpen(false);
                                  void playContext(
                                    importedFolderTracks,
                                    0,
                                    false,
                                    label
                                  );
                                }}
                                className="flex min-h-[42px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-4 text-xs font-bold text-white hover:bg-[#22171B]"
                              >
                                <Play size={14} className="fill-white" />
                                <span>Play Now</span>
                              </button>
                            )}
                          </>
                        )}
                        <button
                          type="button"
                          onClick={() => {
                            setEventFilter("all");
                            clearSpotifyImportProgress();
                          }}
                          className="ml-auto flex min-h-[40px] items-center rounded-xl px-3 text-xs font-semibold text-[#A1A1AA] hover:text-white"
                        >
                          Clear
                        </button>
                      </>
                    )}
                  </div>
                </section>
              )}

              {/* Quick Sync List for Previously Imported Playlists */}
              {spotifyImports.length > 0 && !isJobRunning && (
                <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-2.5">
                  <div className="flex items-center justify-between">
                    <h3 className="text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
                      Imported Spotify Playlists ({spotifyImports.length})
                    </h3>
                    <span className="text-[11px] text-[#A1A1AA]">
                      Sync skips existing &amp; downloads new songs
                    </span>
                  </div>
                  <div className="space-y-1.5 max-h-44 overflow-y-auto marcy-scroll">
                    {spotifyImports.map((imp) => (
                      <div
                        key={imp.id}
                        className="flex items-center justify-between gap-3 rounded-xl border border-[#2A1619]/70 bg-black/50 px-3 py-2"
                      >
                        <button
                          type="button"
                          onClick={() => {
                            setSpotifyImportOpen(false);
                            openPlaylist(imp.folderId);
                          }}
                          className="min-w-0 flex-1 text-left"
                        >
                          <div className="truncate text-xs font-bold text-white hover:text-[#F87171]">
                            {imp.title}
                          </div>
                          <div className="truncate text-[11px] text-[#A1A1AA]">
                            Last synced {formatRelativeDate(imp.lastSyncedAt)} ·{" "}
                            +{imp.lastAddedCount} new · {imp.lastSkippedCount}{" "}
                            skipped
                          </div>
                        </button>
                        <button
                          type="button"
                          disabled={!importerStatus?.ready || startingImport}
                          onClick={() => void syncSpotifyPlaylist(imp.folderId)}
                          className="flex min-h-[34px] shrink-0 items-center gap-1.5 rounded-lg border border-[#2A1619] bg-[#161012] px-3 text-[11px] font-bold text-white hover:bg-[#22171B] disabled:opacity-40"
                        >
                          <RefreshCw size={12} className="text-[#F87171]" />
                          <span>Sync</span>
                        </button>
                      </div>
                    ))}
                  </div>
                </section>
              )}

              {/* Collapsible Engine & Folder Settings */}
              <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] overflow-hidden">
                <button
                  type="button"
                  onClick={() => setSettingsExpanded((v) => !v)}
                  className="flex w-full items-center justify-between px-4 py-3 text-left transition hover:bg-[#161012]"
                >
                  <span className="flex items-center gap-2 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
                    <Settings2 size={14} className="text-[#EF4444]" />
                    <span>Download Folder, Format &amp; API Settings</span>
                  </span>
                  {settingsExpanded ? (
                    <ChevronUp size={16} className="text-[#A1A1AA]" />
                  ) : (
                    <ChevronDown size={16} className="text-[#A1A1AA]" />
                  )}
                </button>

                {settingsExpanded && (
                  <div className="border-t border-[#2A1619]/70 p-4 space-y-4">
                    <div>
                      <div className="block text-xs font-semibold text-white">
                        Import Folder Root
                      </div>
                      <div className="mt-1.5 flex items-center gap-2">
                        <div className="min-w-0 flex-1 truncate rounded-xl border border-[#2A1619] bg-black px-3 py-2.5 text-xs text-[#A1A1AA]">
                          {effectiveDownloadRoot}
                        </div>
                        <button
                          type="button"
                          onClick={() => void handlePickDownloadFolder()}
                          className="flex h-10 shrink-0 items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-semibold text-white hover:bg-[#22171B]"
                        >
                          <FolderOpen size={14} className="text-[#F87171]" />
                          <span>Change</span>
                        </button>
                      </div>
                    </div>

                    <div>
                      <div id="marcy-audio-format-label" className="block text-xs font-semibold text-white">
                        Audio Format
                      </div>
                      <div
                        role="group"
                        aria-labelledby="marcy-audio-format-label"
                        className="mt-1.5 flex flex-wrap gap-2"
                      >
                        {AUDIO_FORMATS.map((fmt) => {
                          const active =
                            draftSettings.audioFormat.toLowerCase() === fmt;
                          return (
                            <button
                              key={fmt}
                              type="button"
                              onClick={() =>
                                setDraftSettings((s) => ({
                                  ...s,
                                  audioFormat: fmt,
                                }))
                              }
                              className={`min-h-[36px] rounded-xl px-3.5 text-xs font-bold uppercase transition ${
                                active
                                  ? "bg-[#B91C1C] text-white"
                                  : "border border-[#2A1619] bg-black text-[#A1A1AA] hover:text-white"
                              }`}
                            >
                              {fmt}
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <div className="space-y-2 rounded-xl border border-[#2A1619]/70 bg-black/40 p-3">
                      <div className="flex items-center gap-1.5 text-xs font-semibold text-white">
                        <SlidersHorizontal
                          size={13}
                          className="text-[#F87171]"
                        />
                        <span>Optional Spotify API Credentials</span>
                      </div>
                      <p className="text-[11px] text-[#A1A1AA]">
                        Leave blank for normal playlists. Add your own Spotify
                        Developer Client ID &amp; Secret only if you hit rate
                        limits on massive libraries.
                      </p>
                      <div className="grid gap-2 sm:grid-cols-2">
                        <input
                          id="marcy-spotify-client-id"
                          type="text"
                          value={draftSettings.spotifyClientId}
                          onChange={(e) =>
                            setDraftSettings((s) => ({
                              ...s,
                              spotifyClientId: e.target.value,
                            }))
                          }
                          placeholder="Client ID (optional)"
                          aria-label="Spotify Client ID (optional)"
                          className="h-9 rounded-lg border border-[#2A1619] bg-black px-3 text-xs text-white placeholder:text-[#A1A1AA] focus:border-[#EF4444] focus:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]/40"
                        />
                        <input
                          id="marcy-spotify-client-secret"
                          type="password"
                          value={draftSettings.spotifyClientSecret}
                          onChange={(e) =>
                            setDraftSettings((s) => ({
                              ...s,
                              spotifyClientSecret: e.target.value,
                            }))
                          }
                          placeholder="Client Secret (optional)"
                          aria-label="Spotify Client Secret (optional)"
                          className="h-9 rounded-lg border border-[#2A1619] bg-black px-3 text-xs text-white placeholder:text-[#A1A1AA] focus:border-[#EF4444] focus:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]/40"
                        />
                      </div>
                    </div>

                    <div className="flex justify-end">
                      <button
                        type="button"
                        disabled={savingSettings}
                        onClick={() => void handleSaveSettings()}
                        className="flex min-h-[40px] items-center gap-1.5 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B] disabled:opacity-50"
                      >
                        {savingSettings ? (
                          <Loader2 size={14} className="animate-spin" />
                        ) : (
                          <Check size={14} />
                        )}
                        <span>Save Settings</span>
                      </button>
                    </div>

                    <div className="border-t border-[#2A1619]/70 pt-4 space-y-2.5">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="text-xs font-semibold text-white">
                            Uninstall spotDL &amp; Cleanup
                          </div>
                          <p className="mt-0.5 text-[11px] text-[#A1A1AA]">
                            Removes Marcy&apos;s downloaded spotDL binary, FFmpeg
                            cache, sync archives, and saved credentials. Your
                            music files and playlists remain in Marcy.
                          </p>
                        </div>

                        {!confirmUninstall ? (
                          <button
                            type="button"
                            disabled={isJobRunning || installingTools || uninstallingTools}
                            onClick={() => setConfirmUninstall(true)}
                            className="flex min-h-[38px] shrink-0 items-center gap-1.5 rounded-xl border border-[#EF4444]/40 bg-[#220E11] px-3.5 text-xs font-bold text-[#FCA5A5] transition hover:bg-[#311216] disabled:opacity-40"
                          >
                            <Trash2 size={14} />
                            <span>Uninstall spotDL...</span>
                          </button>
                        ) : (
                          <div className="flex items-center gap-2">
                            <button
                              type="button"
                              disabled={uninstallingTools}
                              onClick={() => setConfirmUninstall(false)}
                              className="flex min-h-[38px] items-center rounded-xl border border-[#2A1619] bg-black px-3 text-xs font-semibold text-[#A1A1AA] hover:text-white disabled:opacity-40"
                            >
                              Cancel
                            </button>
                            <button
                              type="button"
                              disabled={uninstallingTools}
                              onClick={() => void handleUninstallTools()}
                              className="flex min-h-[38px] items-center gap-1.5 rounded-xl bg-[#B91C1C] px-3.5 text-xs font-bold text-white hover:bg-[#991B1B] disabled:opacity-50"
                            >
                              {uninstallingTools ? (
                                <Loader2 size={14} className="animate-spin" />
                              ) : (
                                <Trash2 size={14} />
                              )}
                              <span>
                                {uninstallingTools
                                  ? "Uninstalling..."
                                  : "Confirm Uninstall"}
                              </span>
                            </button>
                          </div>
                        )}
                      </div>
                    </div>
                  </div>
                )}
              </section>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
