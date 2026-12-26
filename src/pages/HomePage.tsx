/**
 * @file HomePage.tsx
 * @description Landing dashboard for Marcy featuring a time-of-day greeting,
 * media-type filter pills, Spotify-style compact quick-access tiles, folder
 * playlists, audiobook resume cards, recently played music, and albums.
 *
 * Cross-layer connections:
 * - Reads library state, favorites, recent playback history, and `initialized`
 *   from `useMarcyStore` and dispatches navigation/playback actions directly.
 * - Uses `deriveFolderPlaylists` to group indexed music tracks by folder.
 *
 * Critical invariants:
 * - Mobile header truncation: the left greeting wrapper uses `min-w-0 flex-1`,
 *   the `<h1>` uses `min-w-0 truncate`, and both the brand icon and right-hand
 *   action cluster use `shrink-0` so long greetings ellipsis cleanly without
 *   pushing Car Mode / EQ / Rescan buttons off-screen.
 * - `quickTiles` is strictly capped at 6 entries populated in priority order:
 *   Liked Songs -> True Shuffle All -> folder playlists -> up to 2 recent
 *   audiobooks -> recent music tracks -> albums (label-deduplicated).
 */
import { useMemo, useState } from "react";
import {
  BookOpen,
  Car,
  FolderOpen,
  FolderPlus,
  Heart,
  ListPlus,
  Play,
  RefreshCw,
  Shuffle,
  SlidersHorizontal,
  Smartphone,
} from "lucide-react";
import marcyIcon from "../assets/marcy-icon.png";
import { PlaylistCoverGrid } from "../components/common/PlaylistCoverGrid";
import { TrackArtwork } from "../components/common/TrackArtwork";
import {
  SeriesShelfCard,
  buildProgressMap,
  computeBookProgressPct,
} from "../components/library/AudiobookLibraryView";
import { useMarcyStore } from "../store/useMarcyStore";
import {
  deriveUpNextBooks,
  getAudiobookStatus,
  getEffectiveAudiobookOnly,
  groupAudiobooksBySeries,
} from "../utils/audiobooks";
import { formatChapterNum, pluralize } from "../utils/chapters";
import {
  formatLongDuration,
  formatSpeed,
  getGreeting,
} from "../utils/format";
import { deriveFolderPlaylists } from "../utils/playlists";

/** Formats a nullable `seriesIndex` as `Book N` (preserving decimals like `Book 2.5`). */
function formatBookPill(seriesIndex: number | null): string | null {
  if (seriesIndex === null || !Number.isFinite(seriesIndex)) return null;
  return `Book ${seriesIndex}`;
}

/** Top-level content scope selector for Home sections and quick-access tiles. */
type HomeFilter = "all" | "music" | "audiobooks";

/**
 * Home dashboard view showing personalized shortcuts, Continue Listening
 * audiobook progress cards, and quick-jump music carousels.
 */
export function HomePage() {
  const [filter, setFilter] = useState<HomeFilter>("all");

  const initialized = useMarcyStore((s) => s.initialized);
  const folders = useMarcyStore((s) => s.folders);
  const tracks = useMarcyStore((s) => s.tracks);
  const albums = useMarcyStore((s) => s.albums);
  const recentBooks = useMarcyStore((s) => s.recentBooks);
  const recentlyPlayed = useMarcyStore((s) => s.recentlyPlayed);
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  const scanning = useMarcyStore((s) => s.scanning);
  const isAndroid = useMarcyStore((s) => s.isAndroid);
  const libraryModePref = useMarcyStore((s) => s.libraryModePref);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );

  const rescanAll = useMarcyStore((s) => s.rescanAll);
  const addFolder = useMarcyStore((s) => s.addFolder);
  const importMediaStore = useMarcyStore((s) => s.importMediaStore);
  const shuffleAllMusic = useMarcyStore((s) => s.shuffleAllMusic);
  const shuffleContext = useMarcyStore((s) => s.shuffleContext);
  const playContext = useMarcyStore((s) => s.playContext);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const enqueueEnd = useMarcyStore((s) => s.enqueueEnd);
  const setRoute = useMarcyStore((s) => s.setRoute);
  const setLibraryTab = useMarcyStore((s) => s.setLibraryTab);
  const setAudiobookSubTab = useMarcyStore((s) => s.setAudiobookSubTab);
  const setAudioSettingsOpen = useMarcyStore((s) => s.setAudioSettingsOpen);
  const setCarModeOpen = useMarcyStore((s) => s.setCarModeOpen);
  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);
  const openAlbum = useMarcyStore((s) => s.openAlbum);
  const openPlaylist = useMarcyStore((s) => s.openPlaylist);
  const openLikedSongs = useMarcyStore((s) => s.openLikedSongs);
  const openSeries = useMarcyStore((s) => s.openSeries);
  const openBooksHome = useMarcyStore((s) => s.openBooksHome);

  const musicTracks = useMemo(
    () => tracks.filter((t) => t.mediaType === "music"),
    [tracks]
  );
  const allAudiobooks = useMemo(
    () => tracks.filter((t) => t.mediaType === "audiobook"),
    [tracks]
  );

  const audiobookOnly = getEffectiveAudiobookOnly(
    libraryModePref,
    musicTracks.length,
    allAudiobooks.length
  );

  const progressByBookId = useMemo(
    () => buildProgressMap(recentBooks),
    [recentBooks]
  );

  const seriesGroups = useMemo(
    () => groupAudiobooksBySeries(allAudiobooks, progressByBookId).series,
    [allAudiobooks, progressByBookId]
  );

  const upNextBooks = useMemo(
    () => deriveUpNextBooks(allAudiobooks, recentBooks, progressByBookId, 6),
    [allAudiobooks, recentBooks, progressByBookId]
  );

  const inProgressBooks = useMemo(
    () =>
      recentBooks.filter(
        ({ track, progress }) =>
          getAudiobookStatus(track, progress) === "in-progress"
      ),
    [recentBooks]
  );

  const fallbackBook = upNextBooks[0] ?? allAudiobooks[0] ?? null;
  const fallbackBookStatus = fallbackBook
    ? getAudiobookStatus(fallbackBook, progressByBookId.get(fallbackBook.id))
    : "not-started";

  const recentMusic = useMemo(
    () => recentlyPlayed.filter((t) => t.mediaType === "music"),
    [recentlyPlayed]
  );

  const folderPlaylists = useMemo(
    () => deriveFolderPlaylists(folders, tracks),
    [folders, tracks]
  );

  const likedCount = useMemo(
    () => tracks.reduce((acc, t) => acc + (favoriteTrackIds[t.id] ? 1 : 0), 0),
    [tracks, favoriteTrackIds]
  );

  // Build Spotify-style compact quick-access tiles (capped at 6).
  // Priority order:
  //   1. Liked Songs (music/all, when likedCount > 0)
  //   2. True Shuffle All (music/all, when musicTracks is non-empty)
  //   3. Folder playlists (music/all)
  //   4. Up to 2 recent audiobooks (audiobooks/all)
  //   5. Recently played music tracks (music/all)
  //   6. Albums whose title does not duplicate an existing tile label (music/all)
  const quickTiles = useMemo(() => {
    type Tile =
      | {
          key: string;
          label: string;
          kind: "shuffle";
          isPlaying: boolean;
          onClick: () => void;
        }
      | {
          key: string;
          label: string;
          kind: "liked";
          isPlaying: boolean;
          onClick: () => void;
        }
      | {
          key: string;
          label: string;
          kind: "playlist";
          artHashes: string[];
          customArtHash: string | null;
          isPlaying: boolean;
          onClick: () => void;
        }
      | {
          key: string;
          label: string;
          kind: "media";
          artHash: string | null;
          mediaType: "music" | "audiobook";
          isPlaying: boolean;
          onClick: () => void;
        };

    const items: Tile[] = [];

    if (filter !== "audiobooks" && likedCount > 0) {
      items.push({
        key: "tile-liked",
        label: `Liked Songs (${likedCount})`,
        kind: "liked",
        isPlaying: false,
        onClick: () => openLikedSongs(),
      });
    }

    if (filter !== "audiobooks" && musicTracks.length > 0) {
      items.push({
        key: "tile-shuffle",
        label: "True Shuffle All",
        kind: "shuffle",
        isPlaying: false,
        onClick: () => void shuffleAllMusic(),
      });
    }

    if (filter !== "audiobooks") {
      for (const pl of folderPlaylists) {
        if (items.length >= 6) break;
        items.push({
          key: `tile-pl-${pl.folder.id}`,
          label: pl.folder.name,
          kind: "playlist",
          artHashes: pl.artHashes,
          customArtHash: pl.customArtHash,
          isPlaying: false,
          onClick: () => openPlaylist(pl.folder.id),
        });
      }
    }

    if (filter !== "music") {
      // Reserve at most 2 quick-tile slots for in-progress audiobooks so music
      // shortcuts remain visible when `filter === "all"`.
      for (const { track, progress } of recentBooks.slice(0, 2)) {
        if (items.length >= 6) break;
        items.push({
          key: `tile-book-${track.id}`,
          label: track.title,
          kind: "media",
          artHash: track.artHash,
          mediaType: "audiobook",
          isPlaying: currentUri === track.uri,
          onClick: () => void playAudiobook(track, progress.positionMs),
        });
      }
    }

    if (filter !== "audiobooks") {
      recentMusic.forEach((track, idx) => {
        if (items.length >= 6) return;
        items.push({
          key: `tile-recent-${track.id}`,
          label: track.title,
          kind: "media",
          artHash: track.artHash,
          mediaType: "music",
          isPlaying: currentUri === track.uri,
          onClick: () =>
            void playContext(recentMusic, idx, false, "Recently Played"),
        });
      });

      for (const album of albums) {
        if (items.length >= 6) break;
        // Avoid duplicating an album already surfaced as a recent track/playlist label.
        const alreadyHas = items.some((it) => it.label === album.album);
        if (alreadyHas) continue;
        items.push({
          key: `tile-album-${album.album}-${album.albumArtist}`,
          label: album.album,
          kind: "media",
          artHash: album.artHash,
          mediaType: "music",
          isPlaying: false,
          onClick: () => openAlbum(album),
        });
      }
    }

    return items.slice(0, 6);
  }, [
    albums,
    currentUri,
    filter,
    folderPlaylists,
    likedCount,
    musicTracks.length,
    openAlbum,
    openLikedSongs,
    openPlaylist,
    playAudiobook,
    playContext,
    recentBooks,
    recentMusic,
    shuffleAllMusic,
  ]);

  const showAudiobooks =
    audiobookOnly || filter === "all" || filter === "audiobooks";
  const showMusic = !audiobookOnly && (filter === "all" || filter === "music");
  const fullAudiobookHome = audiobookOnly || filter === "audiobooks";
  const visibleSeriesGroups = fullAudiobookHome
    ? seriesGroups.slice(0, 6)
    : seriesGroups.slice(0, 4);
  const visibleUpNextBooks = fullAudiobookHome
    ? upNextBooks
    : upNextBooks.slice(0, 4);

  return (
    <div className="h-full overflow-y-auto px-4 pt-3 pb-24 md:px-8 md:pt-6 md:pb-8 marcy-scroll">
      {/* Compact single-line header. Truncation invariant: `min-w-0 flex-1` on
          the wrapper + `min-w-0 truncate` on `<h1>` + `shrink-0` on icon and
          buttons ensures narrow mobile widths ellipsis instead of overflowing. */}
      <header className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <img
            src={marcyIcon}
            alt="Marcy"
            className="h-8 w-8 shrink-0 rounded-full border border-[#2A1619] bg-black object-cover md:hidden"
          />
          <h1 className="min-w-0 truncate text-[19px] font-bold tracking-tight text-white md:text-2xl">
            {getGreeting()}
          </h1>
        </div>

        <div className="flex shrink-0 items-center gap-0.5 -mr-1.5">
          <button
            type="button"
            onClick={() => setCarModeOpen(true)}
            className="flex h-10 w-10 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
            aria-label="Enter Car Mode"
            title="Car Mode (C)"
          >
            <Car size={18} />
          </button>

          <button
            type="button"
            onClick={() => setAudioSettingsOpen(true)}
            className="flex h-10 w-10 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white md:hidden"
            aria-label="EQ & Speed"
            title="EQ & Speed"
          >
            <SlidersHorizontal size={18} />
          </button>

          {audiobookOnly && (
            <button
              type="button"
              onClick={() => {
                setLibraryTab("folders");
                setRoute("library");
              }}
              className="flex h-10 w-10 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white"
              aria-label="Manage Folders"
              title="Folders"
            >
              <FolderOpen size={18} />
            </button>
          )}

          <button
            type="button"
            disabled={scanning}
            onClick={() => void rescanAll()}
            className="flex h-10 w-10 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-white/10 hover:text-white disabled:opacity-50 md:hidden"
            aria-label="Rescan Library"
            title="Rescan Library"
          >
            <RefreshCw
              size={18}
              className={scanning ? "animate-spin text-[#EF4444]" : ""}
            />
          </button>
        </div>
      </header>

      {/* Spotify Filter Pills Row (hidden in Audiobook-Only mode) */}
      {!audiobookOnly && (
        <div className="mt-3 flex items-center gap-2 overflow-x-auto pb-0.5 no-scrollbar">
          {(
            [
              { id: "all", label: "All" },
              { id: "music", label: "Music" },
              { id: "audiobooks", label: "Audiobooks" },
            ] as const
          ).map((pill) => {
            const active = filter === pill.id;
            return (
              <button
                key={pill.id}
                type="button"
                onClick={() => setFilter(pill.id)}
                className={`h-8 shrink-0 rounded-full px-3.5 text-xs font-semibold transition ${
                  active
                    ? "bg-[#B91C1C] text-white"
                    : "bg-[#1A1315] text-white/90 hover:bg-[#261B1E]"
                }`}
              >
                {pill.label}
              </button>
            );
          })}
        </div>
      )}

      {/* Hydration skeleton shown only before `useMarcyStore.init` finishes its
          first library fetch; afterwards an empty library shows onboarding. */}
      {!initialized && tracks.length === 0 && (
        <section className="mt-5 grid grid-cols-2 gap-3" aria-busy="true" aria-label="Loading library">
          {Array.from({ length: 6 }).map((_, idx) => (
            <div
              key={idx}
              className="h-14 animate-pulse rounded-xl border border-[#2A1619]/60 bg-[#110C0D]"
            />
          ))}
        </section>
      )}

      {/* Empty Library Onboarding */}
      {initialized && tracks.length === 0 && (
        <section className="mt-5 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-5">
          <h2 className="text-base font-bold text-white">
            Add your music & audiobooks
          </h2>
          <p className="mt-1 text-xs text-[#A1A1AA] leading-relaxed">
            Marcy is 100% local-first. Pick folders for your music and `.m4b`
            audiobooks to scan tracks, chapters, album art, and `.lrc` lyrics.
          </p>
          <div className="mt-4 flex flex-wrap gap-2">
            <button
              type="button"
              onClick={() => void addFolder("music")}
              className="flex min-h-[44px] items-center gap-2 rounded-full bg-[#B91C1C] px-4 text-xs font-bold text-white transition hover:bg-[#991B1B]"
            >
              <FolderPlus size={16} />
              <span>Add Music Folder</span>
            </button>
            <button
              type="button"
              onClick={() => void addFolder("audiobook")}
              className="flex min-h-[44px] items-center gap-2 rounded-full bg-[#1C1416] px-4 text-xs font-semibold text-white transition hover:bg-[#281C1F]"
            >
              <BookOpen size={16} className="text-[#F87171]" />
              <span>Add Audiobook Folder</span>
            </button>
            {isAndroid && (
              <button
                type="button"
                onClick={() => void importMediaStore()}
                className="flex min-h-[44px] items-center gap-2 rounded-full bg-[#1C1416] px-4 text-xs font-semibold text-white transition hover:bg-[#281C1F]"
              >
                <Smartphone size={16} className="text-[#F87171]" />
                <span>Import MediaStore</span>
              </button>
            )}
          </div>
        </section>
      )}

      {/* Spotify 2-Column Compact Quick-Access Grid (hidden in Audiobook-Only mode) */}
      {!audiobookOnly && quickTiles.length > 0 && (
        <section className="mt-4 grid grid-cols-2 gap-2 md:grid-cols-3">
          {quickTiles.map((tile) =>
            tile.kind === "liked" ? (
              <button
                key={tile.key}
                type="button"
                onClick={tile.onClick}
                className="flex min-h-[56px] items-center gap-2.5 overflow-hidden rounded-lg bg-[#1A1214] pr-2.5 text-left transition hover:bg-[#24181B] active:scale-[0.99]"
              >
                <div className="flex h-[56px] w-[56px] shrink-0 items-center justify-center bg-gradient-to-br from-[#EF4444] to-[#7F1D1D] text-white">
                  <Heart size={20} className="fill-white" />
                </div>
                <span className="line-clamp-2 text-xs font-bold leading-tight text-white">
                  {tile.label}
                </span>
              </button>
            ) : tile.kind === "shuffle" ? (
              <button
                key={tile.key}
                type="button"
                onClick={tile.onClick}
                className="flex min-h-[56px] items-center gap-2.5 overflow-hidden rounded-lg bg-[#1A1214] pr-2.5 text-left transition hover:bg-[#24181B] active:scale-[0.99]"
              >
                <div className="flex h-[56px] w-[56px] shrink-0 items-center justify-center bg-gradient-to-br from-[#991B1B] to-[#450A0A] text-white">
                  <Shuffle size={20} />
                </div>
                <span className="line-clamp-2 text-xs font-bold leading-tight text-white">
                  {tile.label}
                </span>
              </button>
            ) : tile.kind === "playlist" ? (
              <button
                key={tile.key}
                type="button"
                onClick={tile.onClick}
                className="flex min-h-[56px] items-center gap-2.5 overflow-hidden rounded-lg bg-[#1A1214] pr-2.5 text-left transition hover:bg-[#24181B] active:scale-[0.99]"
              >
                <PlaylistCoverGrid
                  artHashes={tile.artHashes}
                  customArtHash={tile.customArtHash}
                  className="h-[56px] w-[56px]"
                  rounded="md"
                  iconSize={18}
                  isPlaying={tile.isPlaying}
                />
                <span className="line-clamp-2 text-xs font-bold leading-tight text-white">
                  {tile.label}
                </span>
              </button>
            ) : (
              <button
                key={tile.key}
                type="button"
                onClick={tile.onClick}
                className="flex min-h-[56px] items-center gap-2.5 overflow-hidden rounded-lg bg-[#1A1214] pr-2.5 py-1 text-left transition hover:bg-[#24181B] active:scale-[0.99]"
              >
                <TrackArtwork
                  artHash={tile.artHash}
                  mediaType={tile.mediaType}
                  className="h-[56px] w-[56px] border-0"
                  rounded="md"
                  iconSize={18}
                  isPlaying={tile.isPlaying}
                />
                <span
                  className={`${
                    tile.mediaType === "audiobook"
                      ? "break-words"
                      : "line-clamp-2"
                  } text-xs font-bold leading-tight ${
                    tile.isPlaying ? "text-[#F87171]" : "text-white"
                  }`}
                >
                  {tile.label}
                </span>
              </button>
            )
          )}
        </section>
      )}

      {/* Your Folder Playlists Carousel */}
      {showMusic && folderPlaylists.length > 0 && (
        <section className="mt-6">
          <div className="mb-2.5 flex items-center justify-between">
            <h2 className="text-[17px] font-bold tracking-tight text-white">
              Your Playlists
            </h2>
            <button
              type="button"
              onClick={() => {
                setLibraryTab("playlists");
                setRoute("library");
              }}
              className="text-xs font-semibold text-[#A1A1AA] hover:text-white"
            >
              Show all
            </button>
          </div>

          <div className="flex gap-3 overflow-x-auto pb-1 no-scrollbar">
            {folderPlaylists.map((pl) => (
              <div key={pl.folder.id} className="group w-[144px] shrink-0">
                <div className="relative">
                  <button
                    type="button"
                    onClick={() => openPlaylist(pl.folder.id)}
                    className="block w-full text-left"
                  >
                    <PlaylistCoverGrid
                      artHashes={pl.artHashes}
                      customArtHash={pl.customArtHash}
                      className="aspect-square w-full"
                      iconSize={32}
                      rounded="lg"
                    />
                  </button>
                  <button
                    type="button"
                    disabled={pl.tracks.length === 0}
                    onClick={() => void shuffleContext(pl.tracks, pl.folder.name)}
                    className="absolute bottom-1.5 right-1.5 flex h-9 w-9 items-center justify-center rounded-full bg-[#B91C1C] text-white shadow-lg transition hover:bg-[#991B1B] active:scale-95 disabled:opacity-40"
                    title={`Shuffle ${pl.folder.name}`}
                    aria-label={`Shuffle ${pl.folder.name}`}
                  >
                    <Shuffle size={14} />
                  </button>
                </div>
                <button
                  type="button"
                  onClick={() => openPlaylist(pl.folder.id)}
                  className="mt-1.5 block w-full text-left"
                >
                  <div className="truncate text-xs font-semibold text-white">
                    {pl.folder.name}
                  </div>
                  <div className="truncate text-[11px] text-[#A1A1AA]">
                    {pluralize(pl.tracks.length, "song")}
                  </div>
                </button>
              </div>
            ))}
          </div>
        </section>
      )}

      {/* Continue Listening (Audiobooks) */}
      {showAudiobooks && allAudiobooks.length > 0 && (
        <section className="mt-6">
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <h2 className="text-[17px] font-bold tracking-tight text-white">
              Continue Listening
            </h2>
            <button
              type="button"
              onClick={() => openBooksHome()}
              className="inline-flex min-h-[44px] items-center px-1 text-xs font-semibold text-[#A1A1AA] transition hover:text-white"
            >
              Show all
            </button>
          </div>

          <div
            className={`grid gap-3 ${
              inProgressBooks.length > 1
                ? "md:grid-cols-2"
                : "grid-cols-1"
            }`}
          >
            {inProgressBooks.length > 0 ? (
              inProgressBooks.map(({ track, progress }) => {
                const pct = computeBookProgressPct(track, progress);
                const remainingMs = Math.max(
                  0,
                  track.durationMs - progress.positionMs
                );
                const isCurrent = currentUri === track.uri;
                const bookPill = formatBookPill(track.seriesIndex);
                const seriesLabel = track.series?.trim() || null;

                return (
                  <div
                    key={track.id}
                    className={`rounded-2xl border p-4 transition ${
                      isCurrent
                        ? "border-[#991B1B]/80 bg-[#161012]"
                        : "border-[#2A1619] bg-[#140E10] hover:bg-[#1B1316]"
                    }`}
                  >
                    <button
                      type="button"
                      onClick={() =>
                        void playAudiobook(track, progress.positionMs)
                      }
                      className="flex w-full items-start gap-4 text-left"
                    >
                      <TrackArtwork
                        artHash={track.artHash}
                        mediaType="audiobook"
                        alt={track.title}
                        className="h-20 w-20 sm:h-24 sm:w-24 border-0"
                        iconSize={30}
                        rounded="xl"
                        isPlaying={isCurrent}
                      />
                      <div className="min-w-0 flex-1">
                        {(bookPill || seriesLabel) && (
                          <div className="mb-1.5 flex flex-wrap items-center gap-1.5">
                            {bookPill && (
                              <span className="inline-flex items-center rounded-md border border-[#991B1B]/50 bg-[#221215] px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide tabular-nums text-[#F87171]">
                                {bookPill}
                              </span>
                            )}
                            {seriesLabel && (
                              <span className="break-words text-[11px] font-medium text-[#A1A1AA]">
                                {seriesLabel}
                              </span>
                            )}
                          </div>
                        )}
                        <div className="break-words text-[16px] font-bold leading-snug text-white">
                          {track.title}
                        </div>
                        <div className="mt-1 break-words text-xs text-[#A1A1AA]">
                          {track.artist || "Unknown Author"}
                        </div>
                      </div>
                    </button>

                    <div className="mt-3.5 h-1.5 w-full overflow-hidden rounded-full bg-white/10">
                      <div
                        className="h-full rounded-full bg-gradient-to-r from-[#991B1B] to-[#EF4444]"
                        style={{ width: `${pct}%` }}
                      />
                    </div>

                    <div className="mt-2 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs tabular-nums text-[#A1A1AA]">
                      <span className="font-bold text-[#F87171]">
                        Ch. {formatChapterNum(progress.chapterIndex)}
                      </span>
                      <span aria-hidden="true">·</span>
                      <span>{formatSpeed(progress.playbackSpeed)}</span>
                      <span aria-hidden="true">·</span>
                      <span>
                        {/* Remaining wall-clock time adjusted for playback speed (floor 0.5x guards against invalid/zero speed). */}
                        {formatLongDuration(
                          remainingMs / Math.max(0.5, progress.playbackSpeed)
                        )}{" "}
                        left
                      </span>
                      <span aria-hidden="true">·</span>
                      <span className="font-semibold text-white/90">{pct}%</span>
                    </div>

                    <div className="mt-3.5 flex items-center gap-2.5">
                      <button
                        type="button"
                        onClick={() =>
                          void playAudiobook(track, progress.positionMs)
                        }
                        className="flex min-h-[44px] flex-1 items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white shadow-[0_4px_16px_rgba(185,28,28,0.35)] transition hover:bg-[#991B1B] active:scale-[0.99]"
                        aria-label={`Resume ${track.title}`}
                      >
                        <Play size={15} className="fill-white" />
                        <span>Resume</span>
                      </button>
                      <button
                        type="button"
                        onClick={() => openChaptersForTrack(track)}
                        className="flex min-h-[44px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-4 text-xs font-semibold text-white transition hover:bg-[#221215]"
                        title="Chapters & Bookmarks"
                        aria-label={`Open chapters and bookmarks for ${track.title}`}
                      >
                        <BookOpen size={15} className="text-[#F87171]" />
                        <span>Chapters</span>
                      </button>
                    </div>
                  </div>
                );
              })
            ) : (
              fallbackBook && (
                <div
                  key={fallbackBook.id}
                  className={`rounded-2xl border p-4 transition ${
                    currentUri === fallbackBook.uri
                      ? "border-[#991B1B]/80 bg-[#161012]"
                      : "border-[#2A1619] bg-[#140E10] hover:bg-[#1B1316]"
                  }`}
                >
                  <button
                    type="button"
                    onClick={() =>
                      void playAudiobook(
                        fallbackBook,
                        fallbackBookStatus === "completed" ? 0 : undefined
                      )
                    }
                    className="flex w-full items-start gap-4 text-left"
                  >
                    <TrackArtwork
                      artHash={fallbackBook.artHash}
                      mediaType="audiobook"
                      alt={fallbackBook.title}
                      className="h-20 w-20 sm:h-24 sm:w-24 border-0"
                      iconSize={30}
                      rounded="xl"
                      isPlaying={currentUri === fallbackBook.uri}
                    />
                    <div className="min-w-0 flex-1">
                      {(formatBookPill(fallbackBook.seriesIndex) ||
                        fallbackBook.series?.trim()) && (
                        <div className="mb-1.5 flex flex-wrap items-center gap-1.5">
                          {formatBookPill(fallbackBook.seriesIndex) && (
                            <span className="inline-flex items-center rounded-md border border-[#991B1B]/50 bg-[#221215] px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide tabular-nums text-[#F87171]">
                              {formatBookPill(fallbackBook.seriesIndex)}
                            </span>
                          )}
                          {fallbackBook.series?.trim() && (
                            <span className="break-words text-[11px] font-medium text-[#A1A1AA]">
                              {fallbackBook.series.trim()}
                            </span>
                          )}
                        </div>
                      )}
                      <div className="break-words text-[16px] font-bold leading-snug text-white">
                        {fallbackBook.title}
                      </div>
                      <div className="mt-1 break-words text-xs text-[#A1A1AA]">
                        {fallbackBook.artist || "Unknown Author"}
                      </div>
                      <div className="mt-2 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs tabular-nums text-[#A1A1AA]">
                        <span>
                          {pluralize(fallbackBook.chapterCount, "chapter")}
                        </span>
                        <span aria-hidden="true">·</span>
                        <span>{formatLongDuration(fallbackBook.durationMs)}</span>
                      </div>
                    </div>
                  </button>

                  <div className="mt-3.5 flex items-center gap-2.5">
                    <button
                      type="button"
                      onClick={() =>
                        void playAudiobook(
                          fallbackBook,
                          fallbackBookStatus === "completed" ? 0 : undefined
                        )
                      }
                      className="flex min-h-[44px] flex-1 items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white shadow-[0_4px_16px_rgba(185,28,28,0.35)] transition hover:bg-[#991B1B] active:scale-[0.99]"
                      aria-label={`${
                        fallbackBookStatus === "completed"
                          ? "Listen again to"
                          : "Start listening to"
                      } ${fallbackBook.title}`}
                    >
                      <Play size={15} className="fill-white" />
                      <span>
                        {fallbackBookStatus === "completed"
                          ? "Listen Again"
                          : "Start Listening"}
                      </span>
                    </button>
                    <button
                      type="button"
                      onClick={() => openChaptersForTrack(fallbackBook)}
                      className="flex min-h-[44px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-4 text-xs font-semibold text-white transition hover:bg-[#221215]"
                      title="Chapters & Bookmarks"
                      aria-label={`Open chapters and bookmarks for ${fallbackBook.title}`}
                    >
                      <BookOpen size={15} className="text-[#F87171]" />
                      <span>Chapters</span>
                    </button>
                  </div>
                </div>
              )
            )}
          </div>
        </section>
      )}

      {/* Your Series */}
      {showAudiobooks && visibleSeriesGroups.length > 0 && (
        <section className="mt-6">
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <h2 className="text-[17px] font-bold tracking-tight text-white">
              Your Series
            </h2>
            <button
              type="button"
              onClick={() => {
                setLibraryTab("audiobooks");
                setAudiobookSubTab("series");
                setRoute("library");
              }}
              className="inline-flex min-h-[44px] items-center px-1 text-xs font-semibold text-[#A1A1AA] transition hover:text-white"
            >
              Show all
            </button>
          </div>

          <div className="grid gap-3 md:grid-cols-2">
            {visibleSeriesGroups.map((group) => (
              <SeriesShelfCard
                key={group.name}
                group={group}
                progressMap={progressByBookId}
                onOpenSeries={openSeries}
              />
            ))}
          </div>
        </section>
      )}

      {/* Up Next in Your Library */}
      {showAudiobooks && visibleUpNextBooks.length > 0 && (
        <section className="mt-6">
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <h2 className="text-[17px] font-bold tracking-tight text-white">
              Up Next in Your Library
            </h2>
            <button
              type="button"
              onClick={() => openBooksHome()}
              className="inline-flex min-h-[44px] items-center px-1 text-xs font-semibold tabular-nums text-[#A1A1AA] transition hover:text-white"
            >
              All {allAudiobooks.length}
            </button>
          </div>

          <div
            className={`grid grid-cols-2 gap-3 sm:grid-cols-3 ${
              fullAudiobookHome ? "lg:grid-cols-4 xl:grid-cols-6" : "lg:grid-cols-4"
            }`}
          >
            {visibleUpNextBooks.map((book) => {
              const isCurrent = currentUri === book.uri;
              const bookPill = formatBookPill(book.seriesIndex);
              return (
                <button
                  key={book.id}
                  type="button"
                  onClick={() => void playAudiobook(book)}
                  className={`flex h-full flex-col rounded-2xl border p-2.5 text-left transition active:scale-[0.98] ${
                    isCurrent
                      ? "border-[#991B1B]/80 bg-[#161012]"
                      : "border-[#2A1619]/70 bg-[#110C0D] hover:bg-[#161012]"
                  }`}
                >
                  <TrackArtwork
                    artHash={book.artHash}
                    mediaType="audiobook"
                    alt={book.title}
                    className="aspect-square w-full border-0"
                    iconSize={28}
                    rounded="xl"
                    isPlaying={isCurrent}
                  />
                  {bookPill && (
                    <span className="mt-2 inline-flex w-fit items-center rounded-md border border-[#991B1B]/50 bg-[#221215] px-1.5 py-0.5 text-[10px] font-bold tabular-nums text-[#F87171]">
                      {bookPill}
                    </span>
                  )}
                  <div
                    className={`${
                      bookPill ? "mt-1.5" : "mt-2"
                    } break-words text-sm font-bold leading-snug ${
                      isCurrent ? "text-[#F87171]" : "text-white"
                    }`}
                  >
                    {book.title}
                  </div>
                  <div className="mt-1 break-words text-[11px] tabular-nums text-[#A1A1AA]">
                    {book.artist || "Unknown Author"} ·{" "}
                    {formatLongDuration(book.durationMs)}
                  </div>
                </button>
              );
            })}
          </div>
        </section>
      )}

      {/* Recently Played Carousel (Spotify Borderless Artwork Cards, Music Only) */}
      {showMusic && recentMusic.length > 0 && (
        <section className="mt-6">
          <div className="mb-2.5 flex items-center justify-between">
            <h2 className="text-[17px] font-bold tracking-tight text-white">
              Recently Played
            </h2>
            <button
              type="button"
              onClick={() => {
                setLibraryTab("songs");
                setRoute("library");
              }}
              className="text-xs font-semibold text-[#A1A1AA] hover:text-white"
            >
              Show all
            </button>
          </div>

          <div className="flex gap-3 overflow-x-auto pb-1 no-scrollbar">
            {recentMusic.map((track, idx) => {
              const isCurrent = currentUri === track.uri;
              return (
                <div
                  key={`${track.id}-${track.uri}`}
                  className="group w-[132px] shrink-0"
                >
                  <div className="relative">
                    <button
                      type="button"
                      onClick={() =>
                        void playContext(
                          recentMusic,
                          idx,
                          false,
                          "Recently Played"
                        )
                      }
                      className="block w-full text-left"
                    >
                      <TrackArtwork
                        artHash={track.artHash}
                        mediaType={track.mediaType}
                        className="aspect-square w-full border-0"
                        iconSize={28}
                        rounded="lg"
                        isPlaying={isCurrent}
                      />
                    </button>
                    <button
                      type="button"
                      onClick={() => void enqueueEnd(track)}
                      className="absolute bottom-1.5 right-1.5 flex h-8 w-8 items-center justify-center rounded-full bg-black/75 text-white backdrop-blur-sm transition hover:bg-[#B91C1C]"
                      title="Add to queue"
                      aria-label={`Add ${track.title} to queue`}
                    >
                      <ListPlus size={14} />
                    </button>
                  </div>
                  <button
                    type="button"
                    onClick={() =>
                      void playContext(
                        recentMusic,
                        idx,
                        false,
                        "Recently Played"
                      )
                    }
                    className="mt-1.5 block w-full text-left"
                  >
                    <div
                      className={`truncate text-xs font-semibold ${
                        isCurrent ? "text-[#F87171]" : "text-white"
                      }`}
                    >
                      {track.title}
                    </div>
                    <div className="truncate text-[11px] text-[#A1A1AA]">
                      {track.artist}
                    </div>
                  </button>
                </div>
              );
            })}
          </div>
        </section>
      )}

      {/* Your Albums (Spotify Borderless Artwork Cards) */}
      {showMusic && albums.length > 0 && (
        <section className="mt-6">
          <div className="mb-2.5 flex items-center justify-between">
            <h2 className="text-[17px] font-bold tracking-tight text-white">
              Your Albums
            </h2>
            <button
              type="button"
              onClick={() => {
                setLibraryTab("albums");
                setRoute("library");
              }}
              className="text-xs font-semibold text-[#A1A1AA] hover:text-white"
            >
              Show all ({albums.length})
            </button>
          </div>
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
            {albums.slice(0, 10).map((album) => (
              <button
                key={`${album.album}-${album.albumArtist}`}
                type="button"
                onClick={() => openAlbum(album)}
                className="text-left transition active:scale-[0.98]"
              >
                <TrackArtwork
                  artHash={album.artHash}
                  className="aspect-square w-full border-0"
                  iconSize={28}
                  rounded="lg"
                />
                <div className="mt-1.5 truncate text-xs font-semibold text-white">
                  {album.album}
                </div>
                <div className="truncate text-[11px] text-[#A1A1AA]">
                  {album.albumArtist} · {pluralize(album.trackCount, "track")}
                </div>
              </button>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
