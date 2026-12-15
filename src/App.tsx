import { useEffect } from "react";
import { ToastBanner } from "./components/common/ToastBanner";
import { BottomNav } from "./components/layout/BottomNav";
import { DesktopPlayerBar } from "./components/layout/DesktopPlayerBar";
import { MiniPlayer } from "./components/layout/MiniPlayer";
import { Sidebar } from "./components/layout/Sidebar";
import { AudioSettingsModal } from "./components/player/AudioSettingsModal";
import { ChaptersBookmarksDrawer } from "./components/player/ChaptersBookmarksDrawer";
import { DiagnosticsModal } from "./components/player/DiagnosticsModal";
import { SpotifyImportModal } from "./components/importer/SpotifyImportModal";
import { LyricsDrawer } from "./components/player/LyricsDrawer";
import { NowPlayingSheet } from "./components/player/NowPlayingSheet";
import { QueueDrawer } from "./components/player/QueueDrawer";
import { HomePage } from "./pages/HomePage";
import { LibraryPage } from "./pages/LibraryPage";
import { SearchPage } from "./pages/SearchPage";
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
      if (e.key === "Escape") {
        handleBack();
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
    </div>
  );
}

export default App;
