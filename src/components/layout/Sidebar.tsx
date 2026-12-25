/**
 * @file Sidebar.tsx
 *
 * Desktop-only left navigation rail (`hidden md:flex md:w-64`) in Marcy's
 * responsive shell. Paired with `DesktopPlayerBar` at `md+`; mobile replaces
 * both with `MiniPlayer` and `BottomNav`.
 *
 * Cross-layer connections:
 * - Reads route, library tab, scan status, EQ enabled flag, track/favorite
 *   counts, and active Spotify import phase from `useMarcyStore`.
 * - Dispatches navigation (`setRoute`, `setLibraryTab`, `openLikedSongs`),
 *   global actions (`shuffleAllMusic`, `rescanAll`), and modal triggers
 *   (`setSpotifyImportOpen`, `setAudioSettingsOpen`, `setDiagnosticsOpen`).
 * - Mounted directly by `App.tsx`.
 *
 * Critical invariants:
 * - Primary nav route order mirrors mobile (`Home`, `Search`, `Library`),
 *   while `Browse Library` exposes Liked Songs plus all `LibraryTab` views.
 * - Because `openLikedSongs()` keeps `libraryTab` unchanged, the `playlists`
 *   shortcut explicitly excludes `selectedLikedSongs` from its active highlight.
 */

import {
  Activity,
  BookOpen,
  Disc3,
  Download,
  FolderOpen,
  Heart,
  Home,
  Library,
  ListMusic,
  Music,
  RefreshCw,
  Search,
  Shuffle,
  SlidersHorizontal,
  User,
} from "lucide-react";
import marcyIcon from "../../assets/marcy-icon.png";
import {
  type AppRoute,
  type LibraryTab,
  useMarcyStore,
} from "../../store/useMarcyStore";

/**
 * Persistent desktop sidebar with primary routes, `True Shuffle All` CTA,
 * Spotify importer entry point, library shortcuts, EQ/speed launcher,
 * folder rescan button, and audio/car diagnostics trigger.
 */
export function Sidebar() {
  const activeRoute = useMarcyStore((s) => s.activeRoute);
  const libraryTab = useMarcyStore((s) => s.libraryTab);
  const scanning = useMarcyStore((s) => s.scanning);
  const playback = useMarcyStore((s) => s.playback);
  const musicCount = useMarcyStore((s) => s.musicCount);
  const setRoute = useMarcyStore((s) => s.setRoute);
  const setLibraryTab = useMarcyStore((s) => s.setLibraryTab);
  const openLikedSongs = useMarcyStore((s) => s.openLikedSongs);
  const selectedLikedSongs = useMarcyStore((s) => s.selectedLikedSongs);
  const favoriteCount = useMarcyStore(
    (s) => Object.keys(s.favoriteTrackIds).length
  );
  const shuffleAllMusic = useMarcyStore((s) => s.shuffleAllMusic);
  const setAudioSettingsOpen = useMarcyStore((s) => s.setAudioSettingsOpen);
  const rescanAll = useMarcyStore((s) => s.rescanAll);
  const setDiagnosticsOpen = useMarcyStore((s) => s.setDiagnosticsOpen);
  const setSpotifyImportOpen = useMarcyStore((s) => s.setSpotifyImportOpen);
  const spotifyImportProgress = useMarcyStore((s) => s.spotifyImportProgress);
  // Treat resolving/downloading/scanning as active so the sidebar button
  // indicates background import work even when SpotifyImportModal is closed.
  const importingSpotify = Boolean(
    spotifyImportProgress &&
      ["resolving", "downloading", "scanning"].includes(
        spotifyImportProgress.phase
      )
  );

  const navItems: { id: AppRoute; label: string; icon: typeof Home }[] = [
    { id: "home", label: "Home", icon: Home },
    { id: "search", label: "Search", icon: Search },
    { id: "library", label: "Library", icon: Library },
  ];

  const libraryShortcuts: {
    id: LibraryTab;
    label: string;
    icon: typeof Music;
  }[] = [
    { id: "playlists", label: "Playlists", icon: ListMusic },
    { id: "songs", label: "Songs", icon: Music },
    { id: "albums", label: "Albums", icon: Disc3 },
    { id: "artists", label: "Artists", icon: User },
    { id: "audiobooks", label: "Audiobooks", icon: BookOpen },
    { id: "folders", label: "Folders & Storage", icon: FolderOpen },
  ];

  const eqActive = Boolean(playback?.eq.enabled);

  return (
    <aside className="hidden md:flex md:w-64 md:shrink-0 md:flex-col border-r border-[#2A1619] bg-[#080506]">
      <div className="flex items-center gap-3 px-5 pt-5 pb-4">
        <img
          src={marcyIcon}
          alt="Marcy"
          className="h-10 w-10 rounded-xl border border-[#2A1619] bg-black object-cover"
        />
        <div>
          <div className="text-lg font-bold tracking-tight text-white">
            Marcy
          </div>
          <div className="text-[11px] font-medium text-[#A1A1AA]">
            Music & Audiobooks
          </div>
        </div>
      </div>

      <nav className="space-y-1 px-3" aria-label="Primary navigation">
        {navItems.map(({ id, label, icon: Icon }) => {
          const active = activeRoute === id;
          return (
            <button
              key={id}
              type="button"
              onClick={() => setRoute(id)}
              aria-current={active ? "page" : undefined}
              className={`flex min-h-[48px] w-full items-center gap-3 rounded-xl px-3.5 text-sm font-semibold transition-colors ${
                active
                  ? "bg-[#161012] text-white border border-[#2A1619]"
                  : "text-[#A1A1AA] hover:bg-[#110C0D] hover:text-white border border-transparent"
              }`}
            >
              <Icon
                size={20}
                className={active ? "text-[#EF4444]" : "text-current"}
              />
              <span>{label}</span>
            </button>
          );
        })}
      </nav>

      <div className="px-3 pt-4">
        <button
          type="button"
          onClick={() => void shuffleAllMusic()}
          className="flex min-h-[48px] w-full items-center justify-center gap-2 rounded-full bg-[#B91C1C] px-4 text-sm font-bold text-white shadow-[0_6px_24px_rgba(153,27,27,0.4)] transition hover:bg-[#991B1B] active:scale-[0.98]"
        >
          <Shuffle size={18} />
          <span>True Shuffle All</span>
          {musicCount > 0 && (
            <span className="text-xs font-medium tabular-nums text-white/75">
              · {musicCount}
            </span>
          )}
        </button>

        <button
          type="button"
          onClick={() => setSpotifyImportOpen(true)}
          className="mt-2 flex min-h-[42px] w-full items-center justify-center gap-2 rounded-full border border-[#2A1619] bg-[#110C0D] px-4 text-xs font-bold text-white transition hover:bg-[#161012]"
        >
          <Download
            size={15}
            className={
              importingSpotify ? "animate-bounce text-[#EF4444]" : "text-[#EF4444]"
            }
          />
          <span className="truncate">
            {importingSpotify ? "Importing Spotify..." : "Import from Spotify"}
          </span>
          {importingSpotify && (
            <span className="h-2 w-2 rounded-full bg-[#EF4444]" />
          )}
        </button>
      </div>

      <div className="mt-6 flex-1 overflow-y-auto px-3 marcy-scroll">
        <div className="px-3 pb-2 text-[11px] font-semibold uppercase tracking-wider text-[#A1A1AA]">
          Browse Library
        </div>
        <div className="space-y-1">
          <button
            type="button"
            onClick={() => openLikedSongs()}
            className={`flex min-h-[42px] w-full items-center justify-between gap-2 rounded-xl px-3 text-sm transition-colors ${
              activeRoute === "library" && selectedLikedSongs
                ? "bg-[#161012] text-[#F87171] font-semibold"
                : "text-[#A1A1AA] hover:bg-[#110C0D] hover:text-white"
            }`}
          >
            <span className="flex items-center gap-3 truncate">
              <Heart size={17} className="text-[#EF4444] fill-[#EF4444]" />
              <span className="truncate">Liked Songs</span>
            </span>
            {favoriteCount > 0 && (
              <span className="text-xs tabular-nums text-[#A1A1AA]">
                {favoriteCount}
              </span>
            )}
          </button>
          {libraryShortcuts.map(({ id, label, icon: Icon }) => {
            // Exclude selectedLikedSongs from the Playlists highlight because
            // Liked Songs is entered with libraryTab left on "playlists".
            const active =
              activeRoute === "library" &&
              libraryTab === id &&
              !(id === "playlists" && selectedLikedSongs);
            return (
              <button
                key={id}
                type="button"
                onClick={() => {
                  setLibraryTab(id);
                  setRoute("library");
                }}
                className={`flex min-h-[42px] w-full items-center gap-3 rounded-xl px-3 text-sm transition-colors ${
                  active
                    ? "bg-[#161012] text-[#F87171] font-semibold"
                    : "text-[#A1A1AA] hover:bg-[#110C0D] hover:text-white"
                }`}
              >
                <Icon size={17} />
                <span className="truncate">{label}</span>
              </button>
            );
          })}
        </div>

        <div className="mt-5 px-3 pb-2 text-[11px] font-semibold uppercase tracking-wider text-[#A1A1AA]">
          Audio Engine
        </div>
        <button
          type="button"
          onClick={() => setAudioSettingsOpen(true)}
          className="flex min-h-[44px] w-full items-center justify-between rounded-xl border border-[#2A1619] bg-[#110C0D] px-3 text-sm font-medium text-white transition hover:bg-[#161012]"
        >
          <span className="flex items-center gap-2.5">
            <SlidersHorizontal size={17} className="text-[#EF4444]" />
            <span>10-Band EQ & Speed</span>
          </span>
          {eqActive && (
            <span className="h-2 w-2 rounded-full bg-[#EF4444]" />
          )}
        </button>
      </div>

      <div className="border-t border-[#2A1619] p-3 space-y-1.5">
        <button
          type="button"
          disabled={scanning}
          onClick={() => void rescanAll()}
          className="flex min-h-[42px] w-full items-center gap-2.5 rounded-xl px-3 text-xs font-medium text-[#A1A1AA] transition hover:bg-[#110C0D] hover:text-white disabled:opacity-50"
        >
          <RefreshCw size={15} className={scanning ? "animate-spin text-[#EF4444]" : ""} />
          <span>{scanning ? "Scanning library..." : "Rescan Folders"}</span>
        </button>
        <button
          type="button"
          onClick={() => setDiagnosticsOpen(true)}
          className="flex min-h-[38px] w-full items-center gap-2.5 rounded-xl px-3 text-xs font-medium text-[#A1A1AA] transition hover:bg-[#110C0D] hover:text-white"
        >
          <Activity size={15} />
          <span>Audio & Car Events</span>
        </button>
      </div>
    </aside>
  );
}
