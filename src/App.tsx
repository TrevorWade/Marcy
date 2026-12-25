import { useEffect } from "react";
import { ToastBanner } from "./components/common/ToastBanner";
import { TrackActionMenu } from "./components/common/TrackActionMenu";
import { BottomNav } from "./components/layout/BottomNav";
import { DesktopPlayerBar } from "./components/layout/DesktopPlayerBar";
import { MiniPlayer } from "./components/layout/MiniPlayer";
import { Sidebar } from "./components/layout/Sidebar";
import { AudioSettingsModal } from "./components/player/AudioSettingsModal";
import { CarModeOverlay } from "./components/player/CarModeOverlay";
import { ChaptersBookmarksDrawer } from "./components/player/ChaptersBookmarksDrawer";
import { DiagnosticsModal } from "./components/player/DiagnosticsModal";
import { SpotifyImportModal } from "./components/importer/SpotifyImportModal";
import { LyricsDrawer } from "./components/player/LyricsDrawer";
import { NowPlayingSheet } from "./components/player/NowPlayingSheet";
import { QueueDrawer } from "./components/player/QueueDrawer";
import { SleepTimerModal } from "./components/player/SleepTimerModal";
import { HomePage } from "./pages/HomePage";
import { LibraryPage } from "./pages/LibraryPage";
import { SearchPage } from "./pages/SearchPage";
import { hasOpenDialog } from "./hooks/useDialogFocusTrap";
import { useMarcyStore } from "./store/useMarcyStore";

declare global {
  interface Window {
    __marcyHandleBack?: () => boolean;
  }
}

export function App() {
  const init = useMarcyStore((s) => s.init);
  const activeRoute = useMarcyStore((s) => s.activeRoute);
  const handleBack = useMarcyStore((s) => s.handleBack);

  useEffect(() => {
    return init();
  }, [init]);

  useEffect(() => {
    window.__marcyHandleBack = () => handleBack();
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName?.toUpperCase() ?? "";
      const isEditable =
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        Boolean(target?.isContentEditable);

      if (isEditable) return;

      // Global search shortcut (when no modal dialog is open)
      if (
        (e.ctrlKey || e.metaKey) &&
        !e.altKey &&
        !e.shiftKey &&
        (e.key.toLowerCase() === "k" || e.key.toLowerCase() === "f") &&
        !hasOpenDialog()
      ) {
        e.preventDefault();
        useMarcyStore.getState().focusSearch();
        return;
      }

      if (hasOpenDialog()) return;

      const store = useMarcyStore.getState();
      if (!store.playback?.currentTrack) return;
      const isBook = store.playback.currentTrack.mediaType === "audiobook";
      const isInteractiveControl = Boolean(
        target?.closest?.(
          'button, a, summary, [role="button"], [role="switch"], [role="slider"], [role="checkbox"], [role="radio"], [role="tab"], [role="menuitem"], [role="option"], [role="link"], [role="combobox"]'
        )
      );

      if (
        e.code === "Space" &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        !e.shiftKey
      ) {
        if (isInteractiveControl || e.repeat) return;
        e.preventDefault();
        void store.togglePlayPause();
        return;
      }

      if (
        (e.key === "ArrowLeft" || e.key === "ArrowRight") &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        if (target?.closest?.('[role="slider"]')) return;
        e.preventDefault();
        if (e.shiftKey) {
          if (e.repeat) return;
          if (e.key === "ArrowRight") void store.nextChapter();
          else void store.previousChapter();
        } else {
          const step = isBook ? 15000 : 5000;
          void store.skipBy(e.key === "ArrowRight" ? step : -step);
        }
        return;
      }

      if (!e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && !e.repeat) {
        const k = e.key.toLowerCase();
        if (k === "m") {
          e.preventDefault();
          void store.toggleMute();
        } else if (k === "n") {
          e.preventDefault();
          void store.nextChapter();
        } else if (k === "p") {
          e.preventDefault();
          void store.previousChapter();
        } else if (k === "c") {
          e.preventDefault();
          store.setCarModeOpen(true);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      delete window.__marcyHandleBack;
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [handleBack]);

  return (
    <div className="flex h-dvh w-full flex-col overflow-hidden bg-black text-white pt-safe">
      <div className="flex min-h-0 flex-1 overflow-hidden">
        <Sidebar />

        <main className="relative min-h-0 flex-1 overflow-hidden bg-black">
          {activeRoute === "home" && <HomePage />}
          {activeRoute === "search" && <SearchPage />}
          {activeRoute === "library" && <LibraryPage />}
        </main>
      </div>

      <ToastBanner />
      <MiniPlayer />
      <BottomNav />
      <DesktopPlayerBar />

      {/* Overlays & Slide-Up Sheets */}
      <NowPlayingSheet />
      <QueueDrawer />
      <AudioSettingsModal />
      <LyricsDrawer />
      <ChaptersBookmarksDrawer />
      <DiagnosticsModal />
      <SpotifyImportModal />
      <TrackActionMenu />
      <SleepTimerModal />
      <CarModeOverlay />
    </div>
  );
}

export default App;
