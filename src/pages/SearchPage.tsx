/**
 * @file SearchPage.tsx
 * @description Debounced SQLite FTS5 grouped search screen paired with
 * client-side folder-playlist name matching and an empty-query Browse All grid.
 *
 * Cross-layer connections:
 * - Invokes `searchLibrary(trimmed)` from `src/api/library.ts` (Tauri IPC FTS5
 *   query returning `GroupedSearchResults` with `elapsedMs`).
 * - Subscribes to `useMarcyStore` for `searchFocusSeq` (programmatic focus),
 *   library snapshots (Browse All counts & folder-playlist matching), and
 *   playback/navigation actions.
 *
 * Critical invariants:
 * - The search `useEffect` debounces IPC calls by 110 ms and guards every
 *   state update with a per-effect `cancelled` flag so stale responses never
 *   overwrite newer queries or unmounted state.
 * - `searchFocusSeq` starts at 0 and is only acted on when `> 0` so initial
 *   page mount does not steal focus or raise the mobile soft keyboard.
 * - Top-result dispatch handles all four discriminated `topResult.kind` values:
 *   `"song"` and `"audiobook"` start playback, while `"album"` and `"artist"`
 *   open their Library drill-down views.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import {
  BookOpen,
  Disc3,
  FolderOpen,
  Layers,
  ListMusic,
  ListPlus,
  MoreHorizontal,
  Music,
  Play,
  Search as SearchIcon,
  User,
  X,
} from "lucide-react";
import {
  type GroupedSearchResults,
  searchLibrary,
} from "../api/library";
import { PlaylistCoverGrid } from "../components/common/PlaylistCoverGrid";
import { TrackArtwork } from "../components/common/TrackArtwork";
import {
  StackedSeriesCover,
  buildProgressMap,
  formatBookIndexBadge,
} from "../components/library/AudiobookLibraryView";
import { useMarcyStore } from "../store/useMarcyStore";
import {
  getEffectiveAudiobookOnly,
  groupAudiobooksByAuthor,
  groupAudiobooksBySeries,
} from "../utils/audiobooks";
import { pluralize } from "../utils/chapters";
import { formatLongDuration, formatTime } from "../utils/format";
import { deriveFolderPlaylists } from "../utils/playlists";

/** Formats `Series · #N` (or `Series`) when an audiobook carries series metadata. */
function formatSeriesMeta(
  series: string | null | undefined,
  seriesIndex: number | null
): string | null {
  const name = series?.trim();
  if (!name) return null;
  const badge = formatBookIndexBadge(seriesIndex);
  return badge ? `${name} · ${badge}` : name;
}

/**
 * Library search page displaying grouped FTS5 results (`topResult`, `songs`,
 * `artists`, `albums`, `audiobooks`) alongside matching folder playlists.
 */
export function SearchPage() {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<GroupedSearchResults | null>(null);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [retrySeq, setRetrySeq] = useState(0);
  const searchFocusSeq = useMarcyStore((s) => s.searchFocusSeq);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  // Monotonic counter incremented by `useMarcyStore.focusSearch` (e.g. keyboard
  // shortcut or tapping Search while already on Search). Skip initial 0 so
  // mounting the page does not pop the soft keyboard unprompted.
  useEffect(() => {
    if (searchFocusSeq > 0) {
      searchInputRef.current?.focus();
    }
  }, [searchFocusSeq]);

  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );
  const folders = useMarcyStore((s) => s.folders);
  const tracks = useMarcyStore((s) => s.tracks);
  const albums = useMarcyStore((s) => s.albums);
  const artists = useMarcyStore((s) => s.artists);
  const recentBooks = useMarcyStore((s) => s.recentBooks);
  const libraryModePref = useMarcyStore((s) => s.libraryModePref);

  const playContext = useMarcyStore((s) => s.playContext);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const enqueueEnd = useMarcyStore((s) => s.enqueueEnd);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);
  const openAlbum = useMarcyStore((s) => s.openAlbum);
  const openArtist = useMarcyStore((s) => s.openArtist);
  const openPlaylist = useMarcyStore((s) => s.openPlaylist);
  const openSeries = useMarcyStore((s) => s.openSeries);
  const setAudiobookSubTab = useMarcyStore((s) => s.setAudiobookSubTab);
  const setLibraryTab = useMarcyStore((s) => s.setLibraryTab);
  const setRoute = useMarcyStore((s) => s.setRoute);

  // Debounced FTS5 grouped search lifecycle:
  // 1. Blank/whitespace queries clear state immediately without invoking IPC.
  // 2. Non-empty queries mark `searching = true` and wait 110 ms before calling
  //    `searchLibrary`, coalescing rapid keystrokes.
  // 3. The cleanup closure cancels both the pending timer and any in-flight
  //    response (`cancelled = true`) so out-of-order results cannot win.
  // 4. Incrementing `retrySeq` re-runs the effect for the same `query`.
  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      setResults(null);
      setSearching(false);
      setSearchError(null);
      return;
    }

    let cancelled = false;
    setSearching(true);
    setSearchError(null);
    const timer = window.setTimeout(async () => {
      try {
        const res = await searchLibrary(trimmed);
        if (!cancelled) {
          setResults(res);
          setSearchError(null);
        }
      } catch (err) {
        if (!cancelled) {
          setResults(null);
          setSearchError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        if (!cancelled) setSearching(false);
      }
    }, 110);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, retrySeq]);

  /**
   * Dispatches the primary action for the FTS5 `topResult` card:
   * - `"song"`: plays a single-track context labeled with the trimmed query.
   * - `"audiobook"`: plays via `playAudiobook` (within the audiobooks list).
   * - `"album"` / `"artist"`: navigates to the corresponding Library drill-down.
   */
  const handlePlayTopResult = () => {
    if (!results?.topResult) return;
    const top = results.topResult;
    if (top.kind === "song") {
      void playContext([top.track], 0, false, `Search: ${query.trim()}`);
    } else if (top.kind === "audiobook") {
      void playAudiobook(top.track);
    } else if (top.kind === "album") {
      openAlbum(top.album);
    } else if (top.kind === "artist") {
      openArtist(top.artist.name);
    }
  };

  const folderPlaylists = useMemo(
    () => deriveFolderPlaylists(folders, tracks),
    [folders, tracks]
  );

  // Folder playlists are matched client-side (case-insensitive substring on
  // folder name) because FTS5 indexes track/album/artist rows rather than folders.
  const matchingPlaylists = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return [];
    return folderPlaylists.filter((pl) =>
      pl.folder.name.toLowerCase().includes(q)
    );
  }, [folderPlaylists, query]);

  // Single pass over `tracks` computes counts and extracts audiobooks.
  const { songCount, bookCount, audiobooks } = useMemo(() => {
    let songs = 0;
    let books = 0;
    const bookList: typeof tracks = [];
    for (const t of tracks) {
      if (t.mediaType === "music") songs += 1;
      else if (t.mediaType === "audiobook") {
        books += 1;
        bookList.push(t);
      }
    }
    return { songCount: songs, bookCount: books, audiobooks: bookList };
  }, [tracks]);

  const audiobookOnly = getEffectiveAudiobookOnly(
    libraryModePref,
    songCount,
    bookCount
  );

  const progressByBookId = useMemo(
    () => buildProgressMap(recentBooks),
    [recentBooks]
  );

  const allSeriesGroups = useMemo(
    () => groupAudiobooksBySeries(audiobooks, progressByBookId).series,
    [audiobooks, progressByBookId]
  );

  const allAuthorGroups = useMemo(
    () => groupAudiobooksByAuthor(audiobooks),
    [audiobooks]
  );

  // Series are matched client-side (case-insensitive substring on name or author).
  const matchingSeries = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return [];
    return allSeriesGroups.filter(
      (s) =>
        s.name.toLowerCase().includes(q) || s.author.toLowerCase().includes(q)
    );
  }, [allSeriesGroups, query]);

  const browseTiles = useMemo(() => {
    if (audiobookOnly) {
      return [
        {
          key: "books-all",
          label: "All Books",
          count: bookCount,
          icon: BookOpen,
          onClick: () => {
            setAudiobookSubTab("all");
            setLibraryTab("audiobooks");
            setRoute("library");
          },
        },
        {
          key: "books-series",
          label: "Series",
          count: allSeriesGroups.length,
          icon: Layers,
          onClick: () => {
            setAudiobookSubTab("series");
            setLibraryTab("audiobooks");
            setRoute("library");
          },
        },
        {
          key: "books-authors",
          label: "Authors",
          count: allAuthorGroups.length,
          icon: User,
          onClick: () => {
            setAudiobookSubTab("authors");
            setLibraryTab("audiobooks");
            setRoute("library");
          },
        },
        {
          key: "books-folders",
          label: "Folders",
          count: folders.length,
          icon: FolderOpen,
          onClick: () => {
            setLibraryTab("folders");
            setRoute("library");
          },
        },
      ];
    }

    return [
      {
        key: "playlists",
        label: "Playlists",
        count: folderPlaylists.length,
        icon: ListMusic,
        onClick: () => {
          setLibraryTab("playlists");
          setRoute("library");
        },
      },
      {
        key: "songs",
        label: "Songs",
        count: songCount,
        icon: Music,
        onClick: () => {
          setLibraryTab("songs");
          setRoute("library");
        },
      },
      {
        key: "albums",
        label: "Albums",
        count: albums.length,
        icon: Disc3,
        onClick: () => {
          setLibraryTab("albums");
          setRoute("library");
        },
      },
      {
        key: "artists",
        label: "Artists",
        count: artists.length,
        icon: User,
        onClick: () => {
          setLibraryTab("artists");
          setRoute("library");
        },
      },
      {
        key: "audiobooks",
        label: "Audiobooks",
        count: bookCount,
        icon: BookOpen,
        onClick: () => {
          setLibraryTab("audiobooks");
          setRoute("library");
        },
      },
    ];
  }, [
    audiobookOnly,
    bookCount,
    songCount,
    allSeriesGroups.length,
    allAuthorGroups.length,
    folders.length,
    folderPlaylists.length,
    albums.length,
    artists.length,
    setAudiobookSubTab,
    setLibraryTab,
    setRoute,
  ]);

  const hasMatches =
    matchingPlaylists.length > 0 ||
    matchingSeries.length > 0 ||
    Boolean(
      results &&
        (results.topResult ||
          results.songs.length > 0 ||
          results.artists.length > 0 ||
          results.albums.length > 0 ||
          results.audiobooks.length > 0)
    );

  return (
    <div className="flex h-full flex-col overflow-hidden">
      {/* Sticky Search Header */}
      <div className="shrink-0 border-b border-[#2A1619] bg-black px-4 pt-4 pb-3 md:px-8 md:pt-6">
        <div className="flex items-center justify-between gap-3">
          <h1 className="text-2xl font-bold tracking-tight text-white">
            Search
          </h1>
          {results && (
            <span className="rounded-full border border-[#2A1619] bg-[#110C0D] px-2.5 py-1 text-[11px] font-medium tabular-nums text-[#A1A1AA]">
              FTS5 · {results.elapsedMs.toFixed(1)} ms
            </span>
          )}
        </div>

        <div className="relative mt-3">
          <SearchIcon
            size={19}
            className="pointer-events-none absolute left-4 top-1/2 -translate-y-1/2 text-[#A1A1AA]"
          />
          <input
            ref={searchInputRef}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={
              audiobookOnly
                ? "Search audiobooks, series, or authors..."
                : "Songs, artists, albums, or audiobooks..."
            }
            aria-label="Search library"
            className="min-h-[52px] w-full rounded-2xl border border-[#2A1619] bg-[#161012] pl-11 pr-12 text-sm text-white placeholder-[#A1A1AA] outline-none transition focus:border-[#EF4444] focus:ring-2 focus:ring-[#EF4444]/30"
          />
          {query && (
            <button
              type="button"
              onClick={() => setQuery("")}
              className="absolute right-2 top-1/2 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-white/10 hover:text-white"
              aria-label="Clear search"
            >
              <X size={18} />
            </button>
          )}
        </div>
      </div>

      {/* Results Body */}
      <div className="flex-1 overflow-y-auto px-4 pt-4 pb-8 md:px-8 marcy-scroll">
        {!query.trim() && (
          <div>
            <h2 className="mb-3 text-sm font-semibold uppercase tracking-wider text-[#A1A1AA]">
              Browse All
            </h2>
            <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              {browseTiles.map(({ key, label, count, icon: Icon, onClick }) => (
                <button
                  key={key}
                  type="button"
                  onClick={onClick}
                  className="flex min-h-[88px] flex-col justify-between rounded-2xl border border-[#2A1619] bg-gradient-to-br from-[#1A0C0F] to-[#110C0D] p-4 text-left transition hover:border-[#991B1B] hover:from-[#261014]"
                >
                  <Icon size={22} className="text-[#EF4444]" />
                  <div>
                    <div className="text-base font-bold text-white">
                      {label}
                    </div>
                    <div className="text-xs tabular-nums text-[#A1A1AA]">
                      {count} items
                    </div>
                  </div>
                </button>
              ))}
            </div>
          </div>
        )}

        {query.trim() && !searching && searchError && (
          <div className="mt-10 rounded-2xl border border-[#EF4444]/40 bg-[#220E11] p-6 text-center">
            <div className="text-base font-semibold text-white">
              Search failed
            </div>
            <p className="mt-1 text-xs text-[#FCA5A5]">{searchError}</p>
            <button
              type="button"
              onClick={() => setRetrySeq((n) => n + 1)}
              className="mt-4 min-h-[40px] rounded-full bg-[#B91C1C] px-5 text-xs font-bold text-white hover:bg-[#991B1B]"
            >
              Retry
            </button>
          </div>
        )}

        {query.trim() && !searching && !searchError && results && !hasMatches && (
          <div className="mt-10 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center">
            <div className="text-base font-semibold text-white">
              No results found for "{query}"
            </div>
            <p className="mt-1 text-xs text-[#A1A1AA]">
              {audiobookOnly
                ? "Try searching by title, series, author, or narrator."
                : "Try searching by title, artist, album, or narrator."}
            </p>
          </div>
        )}

        {(results || matchingPlaylists.length > 0 || matchingSeries.length > 0) &&
          hasMatches && (
          <div className="space-y-7">
            {/* Matching Series */}
            {matchingSeries.length > 0 && (
              <section>
                <h2 className="mb-2.5 text-base font-bold text-white">
                  Series
                </h2>
                <div className="grid gap-3 sm:grid-cols-2">
                  {matchingSeries.map((s) => (
                    <button
                      key={s.name}
                      type="button"
                      onClick={() => openSeries(s.name)}
                      className="flex min-h-[88px] items-center gap-3.5 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-left transition hover:bg-[#161012]"
                    >
                      <StackedSeriesCover
                        artHashes={s.artHashes}
                        bookCount={s.books.length}
                        alt={s.name}
                        className="h-16 w-16"
                        iconSize={24}
                        rounded="xl"
                      />
                      <div className="min-w-0 flex-1">
                        <div className="break-words text-sm font-bold leading-snug text-white">
                          {s.name}
                        </div>
                        <div className="mt-0.5 break-words text-xs text-[#A1A1AA]">
                          {s.author}
                        </div>
                        <div className="mt-1 text-[11px] tabular-nums text-[#F87171]">
                          {pluralize(s.books.length, "book")} ·{" "}
                          {formatLongDuration(s.totalDurationMs)}
                        </div>
                      </div>
                    </button>
                  ))}
                </div>
              </section>
            )}
            {/* Matching Folder Playlists */}
            {matchingPlaylists.length > 0 && (
              <section>
                <h2 className="mb-2.5 text-base font-bold text-white">
                  Playlists
                </h2>
                <div className="flex gap-3.5 overflow-x-auto pb-1 no-scrollbar">
                  {matchingPlaylists.map((pl) => (
                    <button
                      key={pl.folder.id}
                      type="button"
                      onClick={() => openPlaylist(pl.folder.id)}
                      className="w-[148px] shrink-0 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-left transition hover:bg-[#161012]"
                    >
                      <PlaylistCoverGrid
                        artHashes={pl.artHashes}
                        customArtHash={pl.customArtHash}
                        className="aspect-square w-full"
                        iconSize={28}
                        rounded="xl"
                      />
                      <div className="mt-2.5 truncate text-sm font-semibold text-white">
                        {pl.folder.name}
                      </div>
                      <div className="truncate text-xs text-[#A1A1AA]">
                        {pluralize(pl.tracks.length, "song")}
                      </div>
                    </button>
                  ))}
                </div>
              </section>
            )}

            {/* Top Result + Songs Grid */}
            <div className="grid gap-6 lg:grid-cols-[minmax(260px,360px)_1fr]">
              {results?.topResult && (
                <div>
                  <h2 className="mb-2.5 text-base font-bold text-white">
                    Top Result
                  </h2>
                  <div className="relative rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 transition hover:bg-[#161012]">
                    {results.topResult.kind === "song" ||
                    results.topResult.kind === "audiobook" ? (
                      <>
                        <TrackArtwork
                          artHash={results.topResult.track.artHash}
                          mediaType={results.topResult.track.mediaType}
                          className="h-20 w-20"
                          iconSize={28}
                          rounded="xl"
                        />
                        <div
                          className={`mt-3 text-xl font-bold text-white ${
                            results.topResult.kind === "audiobook"
                              ? "break-words pr-14 leading-snug"
                              : "truncate pr-14"
                          }`}
                        >
                          {results.topResult.track.title}
                        </div>
                        <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 pr-14 text-xs text-[#A1A1AA]">
                          <span className="rounded-full bg-[#991B1B]/30 px-2 py-0.5 font-semibold uppercase text-[#F87171]">
                            {results.topResult.kind}
                          </span>
                          <span
                            className={
                              results.topResult.kind === "audiobook"
                                ? "break-words"
                                : "truncate"
                            }
                          >
                            {results.topResult.track.artist}
                          </span>
                        </div>
                        {results.topResult.kind === "audiobook" &&
                          formatSeriesMeta(
                            results.topResult.track.series,
                            results.topResult.track.seriesIndex
                          ) && (
                            <div className="mt-1 break-words pr-14 text-xs font-medium tabular-nums text-[#F87171]">
                              {formatSeriesMeta(
                                results.topResult.track.series,
                                results.topResult.track.seriesIndex
                              )}
                            </div>
                          )}
                      </>
                    ) : results.topResult.kind === "album" ? (
                      <>
                        <TrackArtwork
                          artHash={results.topResult.album.artHash}
                          className="h-20 w-20"
                          iconSize={28}
                          rounded="xl"
                        />
                        <div className="mt-3 truncate text-xl font-bold text-white">
                          {results.topResult.album.album}
                        </div>
                        <div className="mt-1 flex items-center gap-2 text-xs text-[#A1A1AA]">
                          <span className="rounded-full bg-[#991B1B]/30 px-2 py-0.5 font-semibold uppercase text-[#F87171]">
                            Album
                          </span>
                          <span className="truncate">
                            {results.topResult.album.albumArtist}
                          </span>
                        </div>
                      </>
                    ) : (
                      <>
                        <TrackArtwork
                          artHash={results.topResult.artist.artHash}
                          className="h-20 w-20"
                          iconSize={28}
                          rounded="full"
                        />
                        <div className="mt-3 truncate text-xl font-bold text-white">
                          {results.topResult.artist.name}
                        </div>
                        <div className="mt-1 flex items-center gap-2 text-xs text-[#A1A1AA]">
                          <span className="rounded-full bg-[#991B1B]/30 px-2 py-0.5 font-semibold uppercase text-[#F87171]">
                            Artist
                          </span>
                          <span>
                            {results.topResult.artist.trackCount} songs
                          </span>
                        </div>
                      </>
                    )}

                    <button
                      type="button"
                      onClick={handlePlayTopResult}
                      className="absolute bottom-4 right-4 flex h-12 w-12 items-center justify-center rounded-full bg-[#B91C1C] text-white shadow-[0_6px_20px_rgba(185,28,28,0.5)] transition hover:bg-[#991B1B] active:scale-95"
                      aria-label="Open or play top result"
                    >
                      <Play size={20} className="ml-0.5 fill-white" />
                    </button>
                  </div>
                </div>
              )}

              {results && results.songs.length > 0 && (
                <div>
                  <h2 className="mb-2.5 text-base font-bold text-white">
                    Songs
                  </h2>
                  <div className="space-y-1.5">
                    {/* Display at most 8 rows, but hand the full `results.songs`
                        list to `playContext` so skipping continues past row 8. */}
                    {results.songs.slice(0, 8).map((song, idx) => {
                      const isCurrent = currentUri === song.uri;
                      return (
                        <div
                          key={song.id}
                          className="flex min-h-[60px] items-center gap-3 rounded-xl border border-transparent px-2.5 py-1.5 transition hover:border-[#2A1619] hover:bg-[#110C0D]"
                        >
                          <button
                            type="button"
                            onClick={() =>
                              void playContext(
                                results.songs,
                                idx,
                                false,
                                `Search: ${query.trim()}`
                              )
                            }
                            className="flex min-w-0 flex-1 items-center gap-3 text-left"
                          >
                            <TrackArtwork
                              artHash={song.artHash}
                              className="h-11 w-11"
                              rounded="lg"
                              isPlaying={isCurrent}
                            />
                            <div className="min-w-0 flex-1">
                              <div
                                className={`truncate text-sm font-semibold ${
                                  isCurrent ? "text-[#F87171]" : "text-white"
                                }`}
                              >
                                {song.title}
                              </div>
                              <div className="truncate text-xs text-[#A1A1AA]">
                                {song.artist} · {song.album}
                              </div>
                            </div>
                          </button>

                          <span className="hidden sm:inline text-xs tabular-nums text-[#A1A1AA]">
                            {formatTime(song.durationMs)}
                          </span>

                          <button
                            type="button"
                            onClick={() => openTrackActionMenu(song)}
                            className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                            aria-label={`More options for ${song.title}`}
                            title="More options"
                          >
                            <MoreHorizontal size={18} />
                          </button>

                          <button
                            type="button"
                            onClick={() => void enqueueEnd(song)}
                            className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                            aria-label={`Add ${song.title} to queue`}
                            title="Add to queue"
                          >
                            <ListPlus size={18} />
                          </button>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>

            {/* Artists */}
            {results && results.artists.length > 0 && (
              <section>
                <h2 className="mb-2.5 text-base font-bold text-white">
                  Artists
                </h2>
                <div className="flex gap-3.5 overflow-x-auto pb-1 no-scrollbar">
                  {results.artists.map((artist) => (
                    <button
                      key={artist.name}
                      type="button"
                      onClick={() => openArtist(artist.name)}
                      className="w-[136px] shrink-0 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-center transition hover:bg-[#161012]"
                    >
                      <TrackArtwork
                        artHash={artist.artHash}
                        className="mx-auto h-24 w-24"
                        iconSize={28}
                        rounded="full"
                      />
                      <div className="mt-2.5 truncate text-sm font-semibold text-white">
                        {artist.name}
                      </div>
                      <div className="text-xs text-[#A1A1AA]">
                        {artist.trackCount} songs
                      </div>
                    </button>
                  ))}
                </div>
              </section>
            )}

            {/* Albums */}
            {results && results.albums.length > 0 && (
              <section>
                <h2 className="mb-2.5 text-base font-bold text-white">
                  Albums
                </h2>
                <div className="flex gap-3.5 overflow-x-auto pb-1 no-scrollbar">
                  {results.albums.map((album) => (
                    <button
                      key={`${album.album}-${album.albumArtist}`}
                      type="button"
                      onClick={() => openAlbum(album)}
                      className="w-[148px] shrink-0 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-left transition hover:bg-[#161012]"
                    >
                      <TrackArtwork
                        artHash={album.artHash}
                        className="aspect-square w-full"
                        iconSize={28}
                        rounded="xl"
                      />
                      <div className="mt-2.5 truncate text-sm font-semibold text-white">
                        {album.album}
                      </div>
                      <div className="truncate text-xs text-[#A1A1AA]">
                        {album.albumArtist}
                      </div>
                    </button>
                  ))}
                </div>
              </section>
            )}

            {/* Audiobooks */}
            {results && results.audiobooks.length > 0 && (
              <section>
                <h2 className="mb-2.5 text-base font-bold text-white">
                  Audiobooks
                </h2>
                <div className="grid gap-3 sm:grid-cols-2">
                  {results.audiobooks.map((book) => {
                    const seriesMeta = formatSeriesMeta(
                      book.series,
                      book.seriesIndex
                    );
                    return (
                      <button
                        key={book.id}
                        type="button"
                        onClick={() => void playAudiobook(book)}
                        className="flex min-h-[76px] items-center gap-3.5 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-left transition hover:bg-[#161012]"
                      >
                        <TrackArtwork
                          artHash={book.artHash}
                          mediaType="audiobook"
                          alt={book.title}
                          className="h-14 w-14"
                          rounded="xl"
                          isPlaying={currentUri === book.uri}
                        />
                        <div className="min-w-0 flex-1">
                          <div className="break-words text-sm font-bold leading-snug text-white">
                            {book.title}
                          </div>
                          {seriesMeta && (
                            <div className="mt-0.5 break-words text-[11px] font-semibold tabular-nums text-[#F87171]">
                              {seriesMeta}
                            </div>
                          )}
                          <div className="mt-0.5 break-words text-xs text-[#A1A1AA]">
                            {book.artist}
                          </div>
                          <div className="mt-0.5 text-[11px] tabular-nums text-[#A1A1AA]">
                            {pluralize(book.chapterCount, "chapter")} ·{" "}
                            {formatLongDuration(book.durationMs)}
                          </div>
                        </div>
                        <Play size={18} className="shrink-0 fill-white text-white" />
                      </button>
                    );
                  })}
                </div>
              </section>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
