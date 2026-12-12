import { useEffect, useState } from "react";
import {
  BookOpen,
  FolderOpen,
  Music,
  Pause,
  Play,
  Radio,
  RefreshCw,
  ShieldCheck,
  SkipBack,
  SkipForward,
  Trash2,
  Volume2,
} from "lucide-react";
import marcyIcon from "./assets/marcy-icon.png";
import {
  type AppInfo,
  type AudioTrackItem,
  type PermissionStatus,
  type PlaybackSnapshot,
  checkStoragePermissions,
  getAppInfo,
  getPlaybackState,
  listFolderAudio,
  onAudioEvent,
  onPlaybackState,
  pickFolder,
  playTrackAt,
  playerNext,
  playerPause,
  playerPlay,
  playerPrevious,
  playerSeek,
  playerSetSpeed,
  playerSetVolume,
  requestStoragePermissions,
  scanMediaStoreAudio,
} from "./api/audio";

interface LogEntry {
  id: number;
  ts: string;
  text: string;
  tone: "info" | "remote" | "error";
}

function formatTime(ms: number): string {
  const totalSec = Math.max(0, Math.floor(ms / 1000));
  const hrs = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  if (hrs > 0) {
    return `${hrs}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [perms, setPerms] = useState<PermissionStatus | null>(null);
  const [tracks, setTracks] = useState<AudioTrackItem[]>([]);
  const [activeFolder, setActiveFolder] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [snapshot, setSnapshot] = useState<PlaybackSnapshot>({
    status: "stopped",
    currentTrack: null,
    currentIndex: null,
    queueLen: 0,
    positionMs: 0,
    durationMs: 0,
    volume: 1,
    speed: 1,
    crossfadeMs: 0,
    eq: { enabled: false, preampDb: 0, bandsDb: Array(10).fill(0) },
  });
  const [seekingMs, setSeekingMs] = useState<number | null>(null);
  const [logs, setLogs] = useState<LogEntry[]>([]);

  const pushLog = (text: string, tone: LogEntry["tone"] = "info") => {
    const ts = new Date().toLocaleTimeString([], {
      hour12: false,
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
    setLogs((prev) => [
      { id: Date.now() + Math.random(), ts, text, tone },
      ...prev.slice(0, 49),
    ]);
  };

  useEffect(() => {
    getAppInfo()
      .then((app) => {
        setInfo(app);
        pushLog(`Connected: ${app.name} v${app.version} (${app.os}/${app.arch})`);
      })
      .catch((err) => pushLog(`App info error: ${String(err)}`, "error"));

    checkStoragePermissions()
      .then(setPerms)
      .catch((err) => pushLog(`Permission check error: ${String(err)}`, "error"));

    getPlaybackState()
      .then(setSnapshot)
      .catch(() => {});

    let unlistenState: (() => void) | undefined;
    let unlistenEvent: (() => void) | undefined;

    onPlaybackState((snap) => setSnapshot(snap)).then((fn) => {
      unlistenState = fn;
    });

    onAudioEvent((evt) => {
      if (evt.kind === "positionTick") return;
      if (evt.kind === "remoteCommand") {
        const label =
          typeof evt.command === "string"
            ? evt.command.toUpperCase()
            : `SEEK ${evt.command.seek}ms`;
        pushLog(`Remote / Car Control -> ${label}`, "remote");
      } else if (evt.kind === "trackCompleted") {
        pushLog("Track completed -> auto-advancing", "info");
      } else if (evt.kind === "playbackStateChanged") {
        pushLog(`Player state -> ${evt.status.toUpperCase()}`, "info");
      } else if (evt.kind === "error") {
        pushLog(`Audio error: ${evt.message}`, "error");
      }
    }).then((fn) => {
      unlistenEvent = fn;
    });

    return () => {
      unlistenState?.();
      unlistenEvent?.();
    };
  }, []);

  const handleGrantPermissions = async () => {
    try {
      const updated = await requestStoragePermissions();
      setPerms(updated);
      pushLog(
        `Permissions -> Audio:${updated.audioGranted} Notif:${updated.notificationsGranted}`
      );
    } catch (err) {
      pushLog(`Permission request failed: ${String(err)}`, "error");
    }
  };

  const loadFolder = async (uri: string, label: string) => {
    setScanning(true);
    setActiveFolder(label);
    try {
      const found = await listFolderAudio(uri);
      setTracks(found);
      pushLog(`Loaded ${found.length} audio file(s) from "${label}"`);
    } catch (err) {
      pushLog(`Folder scan failed: ${String(err)}`, "error");
    } finally {
      setScanning(false);
    }
  };

  const handlePickFolder = async () => {
    try {
      const picked = await pickFolder();
      if (!picked) return;
      const updated = await checkStoragePermissions();
      setPerms(updated);
      await loadFolder(picked.uri, picked.name);
    } catch (err) {
      pushLog(`Pick folder error: ${String(err)}`, "error");
    }
  };

  const handleMediaStoreScan = async () => {
    setScanning(true);
    setActiveFolder("Android MediaStore");
    try {
      const found = await scanMediaStoreAudio();
      setTracks(found);
      pushLog(`MediaStore scan found ${found.length} music file(s)`);
    } catch (err) {
      pushLog(`MediaStore error: ${String(err)}`, "error");
    } finally {
      setScanning(false);
    }
  };

  const handlePlayTrack = async (index: number) => {
    try {
      const snap = await playTrackAt(tracks, index, 0);
      setSnapshot(snap);
    } catch (err) {
      pushLog(`Play failed: ${String(err)}`, "error");
    }
  };

  const handleTogglePlay = async () => {
    try {
      if (snapshot.status === "playing") {
        setSnapshot(await playerPause());
      } else if (snapshot.currentTrack) {
        setSnapshot(await playerPlay());
      } else if (tracks.length > 0) {
        await handlePlayTrack(0);
      }
    } catch (err) {
      pushLog(`Transport error: ${String(err)}`, "error");
    }
  };

  const duration = snapshot.durationMs || snapshot.currentTrack?.durationMs || 0;
  const displayPos = seekingMs ?? snapshot.positionMs;
  const isAndroid = info?.os === "android";

  return (
    <div className="min-h-screen bg-[#000000] text-white flex flex-col pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)]">
      {/* Header */}
      <header className="sticky top-0 z-20 bg-black/95 backdrop-blur border-b border-[#2A1619] px-4 py-3 flex items-center justify-between">
        <div className="flex items-center gap-3">
          <img
            src={marcyIcon}
            alt="Marcy"
            className="w-9 h-9 rounded-lg border border-[#2A1619]"
          />
          <div>
            <h1 className="text-base font-bold leading-tight">Marcy</h1>
            <p className="text-xs text-[#A1A1AA]">
              Phase 1 Audio &amp; Car Control Gate{" "}
              {info ? `• ${info.os}` : ""}
            </p>
          </div>
        </div>
        <span
          className={`px-2.5 py-1 rounded-full text-xs font-semibold border ${
            snapshot.status === "playing"
              ? "bg-[#991B1B]/30 border-[#EF4444] text-[#F87171]"
              : "bg-[#110C0D] border-[#2A1619] text-[#A1A1AA]"
          }`}
        >
          {snapshot.status.toUpperCase()}
        </span>
      </header>

      <main className="flex-1 max-w-2xl w-full mx-auto px-4 py-4 space-y-4">
        {/* Permissions & Sources */}
        <section className="rounded-2xl bg-[#110C0D] border border-[#2A1619] p-4 space-y-3">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold flex items-center gap-2">
              <ShieldCheck className="w-4 h-4 text-[#EF4444]" />
              Storage &amp; Media Sources
            </h2>
            {perms && (
              <div className="flex gap-1.5 text-[11px]">
                <span
                  className={`px-2 py-0.5 rounded-full border ${
                    perms.audioGranted
                      ? "bg-emerald-950/50 border-emerald-700 text-emerald-300"
                      : "bg-[#991B1B]/30 border-[#EF4444] text-[#F87171]"
                  }`}
                >
                  Audio: {perms.audioGranted ? "OK" : "Need"}
                </span>
                <span
                  className={`px-2 py-0.5 rounded-full border ${
                    perms.notificationsGranted
                      ? "bg-emerald-950/50 border-emerald-700 text-emerald-300"
                      : "bg-[#991B1B]/30 border-[#EF4444] text-[#F87171]"
                  }`}
                >
                  Notif: {perms.notificationsGranted ? "OK" : "Need"}
                </span>
              </div>
            )}
          </div>

          <div className="flex flex-wrap gap-2">
            {isAndroid && (
              <button
                onClick={handleGrantPermissions}
                className="min-h-11 px-3.5 rounded-xl bg-[#161012] border border-[#2A1619] hover:border-[#B91C1C] text-sm font-medium active:scale-[0.98]"
              >
                Grant Permissions
              </button>
            )}
            <button
              onClick={handlePickFolder}
              disabled={scanning}
              className="min-h-11 px-4 rounded-xl bg-[#B91C1C] hover:bg-[#991B1B] text-white text-sm font-semibold flex items-center gap-2 active:scale-[0.98] disabled:opacity-50"
            >
              <FolderOpen className="w-4 h-4" />
              Pick Folder {isAndroid ? "(SAF)" : ""}
            </button>
            {isAndroid && (
              <button
                onClick={handleMediaStoreScan}
                disabled={scanning}
                className="min-h-11 px-3.5 rounded-xl bg-[#161012] border border-[#2A1619] hover:border-[#B91C1C] text-sm font-medium flex items-center gap-2 active:scale-[0.98] disabled:opacity-50"
              >
                <RefreshCw className={`w-4 h-4 ${scanning ? "animate-spin" : ""}`} />
                Scan MediaStore
              </button>
            )}
          </div>

          {perms && perms.persistedFolders.length > 0 && (
            <div className="pt-1 flex flex-wrap gap-2">
              {perms.persistedFolders.map((folder) => (
                <button
                  key={folder.uri}
                  onClick={() => loadFolder(folder.uri, folder.name)}
                  className="px-3 py-1.5 rounded-lg bg-black border border-[#2A1619] hover:border-[#EF4444] text-xs text-[#F87171]"
                >
                  {folder.name}
                </button>
              ))}
            </div>
          )}
        </section>

        {/* Now Playing Transport */}
        <section className="rounded-2xl bg-[#110C0D] border border-[#2A1619] p-4 space-y-4">
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <p className="text-xs uppercase tracking-wider text-[#F87171] font-semibold">
                {snapshot.currentTrack
                  ? snapshot.currentTrack.mediaType === "audiobook"
                    ? "Audiobook"
                    : "Music"
                  : "No Track Loaded"}
              </p>
              <h3 className="text-lg font-bold truncate mt-0.5">
                {snapshot.currentTrack?.title ?? "Pick a folder to start"}
              </h3>
              <p className="text-sm text-[#A1A1AA] truncate">
                {snapshot.currentTrack
                  ? `${snapshot.currentTrack.artist} • ${snapshot.currentTrack.album}`
                  : "MP3, FLAC, OGG, WAV, M4A, M4B"}
              </p>
            </div>
            {snapshot.currentIndex !== null && (
              <span className="text-xs text-[#A1A1AA] shrink-0">
                {snapshot.currentIndex + 1} / {snapshot.queueLen}
              </span>
            )}
          </div>

          {/* Scrubber */}
          <div className="space-y-1">
            <input
              type="range"
              min={0}
              max={Math.max(duration, 1)}
              value={Math.min(displayPos, Math.max(duration, 1))}
              disabled={!snapshot.currentTrack}
              onChange={(e) => setSeekingMs(Number(e.target.value))}
              onMouseUp={async () => {
                if (seekingMs !== null) {
                  await playerSeek(seekingMs);
                  setSeekingMs(null);
                }
              }}
              onTouchEnd={async () => {
                if (seekingMs !== null) {
                  await playerSeek(seekingMs);
                  setSeekingMs(null);
                }
              }}
              className="w-full accent-[#B91C1C] cursor-pointer"
            />
            <div className="flex justify-between text-xs text-[#A1A1AA] tabular-nums">
              <span>{formatTime(displayPos)}</span>
              <span>{formatTime(duration)}</span>
            </div>
          </div>

          {/* Car-Sized Transport Controls */}
          <div className="flex items-center justify-center gap-5">
            <button
              onClick={() => playerPrevious().then(setSnapshot)}
              disabled={tracks.length === 0}
              aria-label="Previous track"
              className="w-14 h-14 rounded-full bg-[#161012] border border-[#2A1619] flex items-center justify-center active:scale-95 disabled:opacity-40"
            >
              <SkipBack className="w-6 h-6" />
            </button>

            <button
              onClick={handleTogglePlay}
              disabled={tracks.length === 0 && !snapshot.currentTrack}
              aria-label={snapshot.status === "playing" ? "Pause" : "Play"}
              className="w-16 h-16 rounded-full bg-[#B91C1C] hover:bg-[#991B1B] text-white flex items-center justify-center shadow-lg active:scale-95 disabled:opacity-40"
            >
              {snapshot.status === "playing" ? (
                <Pause className="w-7 h-7 fill-current" />
              ) : (
                <Play className="w-7 h-7 fill-current ml-0.5" />
              )}
            </button>

            <button
              onClick={() => playerNext().then(setSnapshot)}
              disabled={tracks.length === 0}
              aria-label="Next track"
              className="w-14 h-14 rounded-full bg-[#161012] border border-[#2A1619] flex items-center justify-center active:scale-95 disabled:opacity-40"
            >
              <SkipForward className="w-6 h-6" />
            </button>
          </div>

          {/* Speed & Volume */}
          <div className="pt-1 flex flex-col sm:flex-row sm:items-center justify-between gap-3 border-t border-[#2A1619]">
            <div className="flex items-center gap-1.5 flex-wrap pt-2">
              <span className="text-xs text-[#A1A1AA] mr-1">Speed:</span>
              {[0.75, 1, 1.25, 1.5, 2].map((rate) => (
                <button
                  key={rate}
                  onClick={() => playerSetSpeed(rate).then(setSnapshot)}
                  className={`px-2.5 py-1 rounded-lg text-xs font-semibold border ${
                    Math.abs(snapshot.speed - rate) < 0.01
                      ? "bg-[#B91C1C] border-[#EF4444] text-white"
                      : "bg-black border-[#2A1619] text-[#A1A1AA]"
                  }`}
                >
                  {rate}x
                </button>
              ))}
            </div>
            <div className="flex items-center gap-2 pt-2">
              <Volume2 className="w-4 h-4 text-[#A1A1AA]" />
              <input
                type="range"
                min={0}
                max={1}
                step={0.05}
                value={snapshot.volume}
                onChange={(e) =>
                  playerSetVolume(Number(e.target.value)).then(setSnapshot)
                }
                className="w-24 accent-[#B91C1C]"
              />
            </div>
          </div>
        </section>

        {/* Track List */}
        <section className="rounded-2xl bg-[#110C0D] border border-[#2A1619] p-4 space-y-2">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold">
              {activeFolder ? `Tracks — ${activeFolder}` : "Discovered Audio"} ({tracks.length})
            </h2>
            {scanning && (
              <span className="text-xs text-[#F87171]">Scanning...</span>
            )}
          </div>

          {tracks.length === 0 ? (
            <p className="text-xs text-[#A1A1AA] py-4 text-center">
              No files loaded yet. Tap &ldquo;Pick Folder&rdquo; above and choose a folder with MP3, FLAC, M4A, or M4B files.
            </p>
          ) : (
            <div className="max-h-64 overflow-y-auto divide-y divide-[#2A1619]/60">
              {tracks.map((track, idx) => {
                const active = snapshot.currentIndex === idx;
                return (
                  <button
                    key={`${track.uri}-${idx}`}
                    onClick={() => handlePlayTrack(idx)}
                    className={`w-full py-2.5 px-2 text-left flex items-center justify-between gap-3 rounded-lg transition-colors ${
                      active ? "bg-[#991B1B]/25" : "hover:bg-[#161012]"
                    }`}
                  >
                    <div className="flex items-center gap-3 min-w-0">
                      <div className="w-8 h-8 rounded-lg bg-black border border-[#2A1619] flex items-center justify-center shrink-0">
                        {track.mediaType === "audiobook" ? (
                          <BookOpen className="w-4 h-4 text-[#F87171]" />
                        ) : (
                          <Music
                            className={`w-4 h-4 ${
                              active ? "text-[#EF4444]" : "text-[#A1A1AA]"
                            }`}
                          />
                        )}
                      </div>
                      <div className="min-w-0">
                        <p
                          className={`text-sm font-medium truncate ${
                            active ? "text-[#F87171]" : "text-white"
                          }`}
                        >
                          {track.title}
                        </p>
                        <p className="text-xs text-[#A1A1AA] truncate">
                          {track.artist} • {track.fileName}
                        </p>
                      </div>
                    </div>
                    <span className="text-xs text-[#A1A1AA] tabular-nums shrink-0">
                      {track.durationMs > 0 ? formatTime(track.durationMs) : "--:--"}
                    </span>
                  </button>
                );
              })}
            </div>
          )}
        </section>

        {/* Live Remote / Car Controls Event Log */}
        <section className="rounded-2xl bg-[#110C0D] border border-[#2A1619] p-4 space-y-2">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold flex items-center gap-2">
              <Radio className="w-4 h-4 text-[#EF4444]" />
              Car Control &amp; Service Log
            </h2>
            <button
              onClick={() => setLogs([])}
              className="text-xs text-[#A1A1AA] hover:text-white flex items-center gap-1"
            >
              <Trash2 className="w-3.5 h-3.5" /> Clear
            </button>
          </div>
          <div className="max-h-40 overflow-y-auto space-y-1 font-mono text-[11px]">
            {logs.length === 0 ? (
              <p className="text-[#A1A1AA]">Waiting for events...</p>
            ) : (
              logs.map((entry) => (
                <div
                  key={entry.id}
                  className={
                    entry.tone === "error"
                      ? "text-[#EF4444]"
                      : entry.tone === "remote"
                        ? "text-[#F87171] font-semibold"
                        : "text-[#A1A1AA]"
                  }
                >
                  [{entry.ts}] {entry.text}
                </div>
              ))
            )}
          </div>
        </section>
      </main>
    </div>
  );
}
