/**
 * @file App.tsx
 * Top-level application shell mounting layout chrome, active route view, global overlays,
 * Android hardware back-button bridge, and desktop keyboard shortcuts.
 *
 * Cross-layer callers/consumers:
 * - Mounted inside `<StrictMode>` by `src/main.tsx`.
 * - Calls `useMarcyStore.init()` on mount and returns its cleanup function so StrictMode
 *   double-mounts cleanly unlisten Tauri events and clear the 100 ms playback clock interval.
 * - Exposes `window.__marcyHandleBack` for the Android native shell (`MainActivity` back press)
 *   to delegate dismissal to `useMarcyStore.handleBack()`. Returning `true` consumes the event;
 *   returning `false` lets Android finish/background the activity.
 * - Queries `hasOpenDialog()` (`src/hooks/useDialogFocusTrap.ts`) so playback/search shortcuts
 *   do not interfere while modal dialogs or drawers own focus.
 */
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
    /**
     * Bridge hook invoked by Android's back-button handler.
     * Returns `true` if Marcy closed an overlay, popped drilldown/history, or returned to Home;
     * returns `false` when already at the root Home view so the OS can handle exit.
     */
    __marcyHandleBack?: () => boolean;
  }
}

/** Root React shell connecting navigation routes, persistent players, overlays, and global input hooks. */
export function App() {
  const init = useMarcyStore((s) => s.init);
  const activeRoute = useMarcyStore((s) => s.activeRoute);
  const handleBack = useMarcyStore((s) => s.handleBack);

  // Returning init()'s teardown ensures StrictMode remounts remove Tauri listeners and timers.
  useEffect(() => {
    return init();
  }, [init]);

  useEffect(() => {
    // Register Android back-button bridge delegating overlay/nav priority to useMarcyStore.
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

      // Global search shortcut: Ctrl/Cmd+K or Ctrl/Cmd+F (when no modal dialog is open).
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

      // Suppress transport shortcuts while any trapped modal/drawer is open.
      if (hasOpenDialog()) return;

      const store = useMarcyStore.getState();
      if (!store.playback?.currentTrack) return;
      const isBook = store.playback.currentTrack.mediaType === "audiobook";
      // Let native buttons, sliders, menus, etc. handle Space natively instead of hijacking toggle.
      const isInteractiveControl = Boolean(
        target?.closest?.(
          'button, a, summary, [role="button"], [role="switch"], [role="slider"], [role="checkbox"], [role="radio"], [role="tab"], [role="menuitem"], [role="option"], [role="link"], [role="combobox"]'
        )
      );

      // Space: play/pause toggle (ignores held-key repeat and focused interactive controls).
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

      // ArrowLeft/Right: skip +/-15 s for audiobooks or +/-5 s for music; Shift+Arrow changes chapter.
      if (
        (e.key === "ArrowLeft" || e.key === "ArrowRight") &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        // Yield arrow keys to focused range/ARIA sliders (scrubber, volume, EQ).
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

      // Single-key shortcuts: M (mute), N/P (next/previous chapter or track), C (car mode).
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
      // StrictMode cleanup: detach global back-button hook and keyboard listener.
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

      {/* Overlays & Slide-Up Sheets (dismissal priority is governed by handleBack() in useMarcyStore) */}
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
