/**
 * @file LibraryPage.tsx
 * @description Primary library browser and drill-down router for Marcy.
 * Renders the top-level tab views (`playlists`, `audiobooks`, `songs`,
 * `albums`, `artists`, `folders`) and replaces the header/chip chrome with
 * full-screen drill-downs when a user playlist (`UserPlaylistView`), Liked
 * Songs, folder playlist, album, or artist is selected in `useMarcyStore`.
 *
 * Cross-layer connections:
 * - Reads library data, navigation state, playback `currentUri`, permissions,
 *   and swipe prefs from `useMarcyStore`.
 * - Persists mutations (favorites, playlists, covers, folders, scans, Spotify
 *   sync) through store actions backed by Tauri IPC commands.
 * - Uses `@tanstack/react-virtual` for large Songs and Folder Playlist lists.
 *
 * Critical invariants:
 * - The folder playlist drill-down shares one scroll container between the hero
 *   header and the virtualized track list, so `playlistScrollMargin` must be
 *   kept in sync with `playlistListRef.offsetTop` via `ResizeObserver` and
 *   subtracted from each row's `translateY`.
 * - Filter text (`filterQuery`) and sort mode (`sortBy`) are shared across
 *   tabs and clamped per tab (`albumSort`, `artistSort`, `audiobookSort`).
 * - Android-only features (MediaStore import, runtime storage/notification
 *   permission banner, battery optimization reliability card) are gated by
 *   `isAndroid`; Spotify playlist resync is gated by `!isAndroid`.
 */
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Activity,
  ArrowLeft,
  ArrowLeftRight,
  BatteryCharging,
  BookOpen,
  Camera,
  CheckCircle2,
  Download,
  FolderPlus,
  Heart,
  ListEnd,
  ListPlus,
  MoreHorizontal,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Search as FilterIcon,
  ShieldAlert,
  Shuffle,
  Smartphone,
  Trash2,
} from "lucide-react";
import { PlaylistCoverGrid } from "../components/common/PlaylistCoverGrid";
import { TrackArtwork } from "../components/common/TrackArtwork";
import { UserPlaylistView } from "../components/library/UserPlaylistView";
import { type LibraryTab, useMarcyStore } from "../store/useMarcyStore";
import {
  type LibraryModePref,
  getEffectiveAudiobookOnly,
} from "../utils/audiobooks";
import { formatChapterNum, pluralize } from "../utils/chapters";
import {
  formatLongDuration,
  formatRelativeDate,
  formatSpeed,
  formatTime,
} from "../utils/format";
import { deriveFolderPlaylists } from "../utils/playlists";
import { prepareSquareCoverJpeg } from "../utils/image";

/** Tab chip metadata in display order; IDs match `LibraryTab` in `useMarcyStore`. */
const CHIPS: { id: LibraryTab; label: string }[] = [
  { id: "playlists", label: "Playlists" },
  { id: "audiobooks", label: "Audiobooks" },
  { id: "songs", label: "Songs" },
  { id: "albums", label: "Albums" },
  { id: "artists", label: "Artists" },
  { id: "folders", label: "Folders" },
];

/**
 * Library tab container and drill-down view switcher.
 *
 * Holds local UI state for the shared inline filter query, shared sort mode,
 * inline new-playlist composer, and folder-playlist cover upload spinner.
 */
export function LibraryPage() {
  const libraryTab = useMarcyStore((s) => s.libraryTab);
  const selectedAlbum = useMarcyStore((s) => s.selectedAlbum);
  const selectedArtist = useMarcyStore((s) => s.selectedArtist);
  const selectedPlaylistFolderId = useMarcyStore(
    (s) => s.selectedPlaylistFolderId
  );
  const selectedUserPlaylistId = useMarcyStore((s) => s.selectedUserPlaylistId);
  const selectedLikedSongs = useMarcyStore((s) => s.selectedLikedSongs);

  const tracks = useMarcyStore((s) => s.tracks);
  const albums = useMarcyStore((s) => s.albums);
  const artists = useMarcyStore((s) => s.artists);
  const folders = useMarcyStore((s) => s.folders);
  const spotifyImports = useMarcyStore((s) => s.spotifyImports);
  const userPlaylists = useMarcyStore((s) => s.userPlaylists);
  const favoriteTrackIds = useMarcyStore((s) => s.favoriteTrackIds);
  const recentBooks = useMarcyStore((s) => s.recentBooks);
  const permissions = useMarcyStore((s) => s.permissions);
  const isAndroid = useMarcyStore((s) => s.isAndroid);
  const scanning = useMarcyStore((s) => s.scanning);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );

  const setLibraryTab = useMarcyStore((s) => s.setLibraryTab);
  const libraryModePref = useMarcyStore((s) => s.libraryModePref);
  const setLibraryModePref = useMarcyStore((s) => s.setLibraryModePref);
  const openBooksHome = useMarcyStore((s) => s.openBooksHome);
  const openAlbum = useMarcyStore((s) => s.openAlbum);
  const openArtist = useMarcyStore((s) => s.openArtist);
  const openPlaylist = useMarcyStore((s) => s.openPlaylist);
  const openLikedSongs = useMarcyStore((s) => s.openLikedSongs);
  const openUserPlaylist = useMarcyStore((s) => s.openUserPlaylist);
  const createUserPlaylist = useMarcyStore((s) => s.createUserPlaylist);
  const toggleFavorite = useMarcyStore((s) => s.toggleFavorite);
  const clearDrilldown = useMarcyStore((s) => s.clearDrilldown);
  const playContext = useMarcyStore((s) => s.playContext);
  const shuffleContext = useMarcyStore((s) => s.shuffleContext);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const enqueueNext = useMarcyStore((s) => s.enqueueNext);
  const enqueueEnd = useMarcyStore((s) => s.enqueueEnd);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);
  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);

  const addFolder = useMarcyStore((s) => s.addFolder);
  const toggleFolderKind = useMarcyStore((s) => s.toggleFolderKind);
  const rescanAll = useMarcyStore((s) => s.rescanAll);
  const importMediaStore = useMarcyStore((s) => s.importMediaStore);
  const removeFolderById = useMarcyStore((s) => s.removeFolderById);
  const requestPermissions = useMarcyStore((s) => s.requestPermissions);
  const batteryOptimizationIgnored = useMarcyStore(
    (s) => s.batteryOptimizationIgnored
  );
  const openBatterySettings = useMarcyStore((s) => s.openBatterySettings);
  const setDiagnosticsOpen = useMarcyStore((s) => s.setDiagnosticsOpen);
  const setSpotifyImportOpen = useMarcyStore((s) => s.setSpotifyImportOpen);
  const syncSpotifyPlaylist = useMarcyStore((s) => s.syncSpotifyPlaylist);
  const setPlaylistCustomCover = useMarcyStore(
    (s) => s.setPlaylistCustomCover
  );
  const setError = useMarcyStore((s) => s.setError);
  const coverInputRef = useRef<HTMLInputElement | null>(null);
  const [updatingCover, setUpdatingCover] = useState(false);
  const [showNewPlaylist, setShowNewPlaylist] = useState(false);
  const [newPlaylistName, setNewPlaylistName] = useState("");
  const [filterQuery, setFilterQuery] = useState("");
  const [sortBy, setSortBy] = useState<
    "title" | "artist" | "album" | "duration" | "recent"
  >("title");
  const queueSwipeRightEnabled = useMarcyStore(
    (s) => s.queueSwipeRightEnabled
  );
  const queueSwipeLeftEnabled = useMarcyStore((s) => s.queueSwipeLeftEnabled);
  const setQueueSwipeRightEnabled = useMarcyStore(
    (s) => s.setQueueSwipeRightEnabled
  );
  const setQueueSwipeLeftEnabled = useMarcyStore(
    (s) => s.setQueueSwipeLeftEnabled
  );

  const musicSongs = useMemo(
    () => tracks.filter((t) => t.mediaType === "music"),
    [tracks]
  );

  const audiobooks = useMemo(
    () => tracks.filter((t) => t.mediaType === "audiobook"),
    [tracks]
  );

  const audiobookOnly = getEffectiveAudiobookOnly(
    libraryModePref,
    musicSongs.length,
    audiobooks.length
  );

  const filteredSongs = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    const list = q
      ? musicSongs.filter(
          (t) =>
            t.title.toLowerCase().includes(q) ||
            t.artist.toLowerCase().includes(q) ||
            t.album.toLowerCase().includes(q)
        )
      : [...musicSongs];
    list.sort((a, b) => {
      switch (sortBy) {
        case "artist":
          return a.artist.localeCompare(b.artist) || a.title.localeCompare(b.title);
        case "album":
          return a.album.localeCompare(b.album) || a.title.localeCompare(b.title);
        case "duration":
          return b.durationMs - a.durationMs || a.title.localeCompare(b.title);
        case "recent":
          return b.mtime - a.mtime || b.id - a.id;
        default:
          return a.title.localeCompare(b.title);
      }
    });
    return list;
  }, [musicSongs, filterQuery, sortBy]);

  // Shared `sortBy` state is clamped per tab because not every sort key applies
  // to every entity type. Note that the Artists tab maps `"duration"` to
  // descending `trackCount` ("Most Songs").
  const albumSort =
    sortBy === "artist" || sortBy === "duration" ? sortBy : "title";
  const artistSort = sortBy === "duration" ? "duration" : "title";
  const audiobookSort = sortBy === "album" ? "title" : sortBy;

  const filteredAlbums = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    const list = q
      ? albums.filter(
          (a) =>
            a.album.toLowerCase().includes(q) ||
            a.albumArtist.toLowerCase().includes(q)
        )
      : [...albums];
    list.sort((a, b) =>
      albumSort === "artist"
        ? a.albumArtist.localeCompare(b.albumArtist) || a.album.localeCompare(b.album)
        : albumSort === "duration"
          ? b.totalDurationMs - a.totalDurationMs || a.album.localeCompare(b.album)
          : a.album.localeCompare(b.album)
    );
    return list;
  }, [albums, filterQuery, albumSort]);

  const filteredArtists = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    const list = q
      ? artists.filter((a) => a.name.toLowerCase().includes(q))
      : [...artists];
    list.sort((a, b) =>
      artistSort === "duration"
        ? b.trackCount - a.trackCount || a.name.localeCompare(b.name)
        : a.name.localeCompare(b.name)
    );
    return list;
  }, [artists, filterQuery, artistSort]);

  const filteredAudiobooks = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    const list = q
      ? audiobooks.filter(
          (b) =>
            b.title.toLowerCase().includes(q) ||
            b.artist.toLowerCase().includes(q)
        )
      : [...audiobooks];
    list.sort((a, b) =>
      audiobookSort === "artist"
        ? a.artist.localeCompare(b.artist) || a.title.localeCompare(b.title)
        : audiobookSort === "duration"
          ? b.durationMs - a.durationMs || a.title.localeCompare(b.title)
          : audiobookSort === "recent"
            ? b.mtime - a.mtime || b.id - a.id
            : a.title.localeCompare(b.title)
    );
    return list;
  }, [audiobooks, filterQuery, audiobookSort]);

  const folderPlaylists = useMemo(
    () => deriveFolderPlaylists(folders, tracks),
    [folders, tracks]
  );

  // Build O(1) lookup maps for Spotify-imported folder metadata and audiobook
  // resume progress to avoid linear scans inside list/grid render loops.
  const spotifyImportByFolderId = useMemo(() => {
    const map = new Map<number, (typeof spotifyImports)[number]>();
    for (const imp of spotifyImports) {
      map.set(imp.folderId, imp);
    }
    return map;
  }, [spotifyImports]);

  const selectedPlaylist = useMemo(() => {
    if (selectedPlaylistFolderId === null) return null;
    return (
      folderPlaylists.find((p) => p.folder.id === selectedPlaylistFolderId) ??
      null
    );
  }, [folderPlaylists, selectedPlaylistFolderId]);

  const selectedUserPlaylist = useMemo(() => {
    if (selectedUserPlaylistId === null) return null;
    return (
      userPlaylists.find((p) => p.id === selectedUserPlaylistId) ?? null
    );
  }, [userPlaylists, selectedUserPlaylistId]);

  // Derived view of Liked Songs from the store's `favoriteTrackIds` map.
  // Note: `useMarcyStore.toggleFavorite` awaits backend IPC before updating
  // `favoriteTrackIds` (it does not apply an optimistic toggle/rollback).
  const likedTracks = useMemo(
    () => tracks.filter((t) => Boolean(favoriteTrackIds[t.id])),
    [tracks, favoriteTrackIds]
  );

  const selectedPlaylistSpotify = selectedPlaylist
    ? spotifyImportByFolderId.get(selectedPlaylist.folder.id) ?? null
    : null;

  const progressByBookId = useMemo(() => {
    const map = new Map<number, (typeof recentBooks)[number]["progress"]>();
    for (const item of recentBooks) {
      map.set(item.track.id, item.progress);
    }
    return map;
  }, [recentBooks]);

  const albumTracks = useMemo(() => {
    if (!selectedAlbum) return [];
    return musicSongs
      .filter(
        (t) =>
          t.album === selectedAlbum.album &&
          t.albumArtist === selectedAlbum.albumArtist
      )
      .sort(
        (a, b) =>
          (a.discNo ?? 1) - (b.discNo ?? 1) ||
          (a.trackNo ?? 9999) - (b.trackNo ?? 9999) ||
          a.title.localeCompare(b.title)
      );
  }, [musicSongs, selectedAlbum]);

  const artistAlbums = useMemo(() => {
    if (!selectedArtist) return [];
    return albums.filter(
      (a) =>
        a.albumArtist === selectedArtist ||
        musicSongs.some(
          (t) => t.artist === selectedArtist && t.album === a.album
        )
    );
  }, [albums, musicSongs, selectedArtist]);

  const artistTracks = useMemo(() => {
    if (!selectedArtist) return [];
    return musicSongs.filter(
      (t) => t.artist === selectedArtist || t.albumArtist === selectedArtist
    );
  }, [musicSongs, selectedArtist]);

  // Virtualizer for the full Songs tab (`songsScrollRef` is the dedicated
  // overflow container). Rows are positioned at `translateY(vRow.start)` with
  // a fixed 68 px height estimate and 10-row overscan buffer.
  const songsScrollRef = useRef<HTMLDivElement | null>(null);
  const songVirtualizer = useVirtualizer({
    count: filteredSongs.length,
    getScrollElement: () => songsScrollRef.current,
    estimateSize: () => 68,
    overscan: 10,
  });

  // Folder playlist drill-down virtualizer shares `playlistScrollRef` with the
  // sticky top bar and hero block above `playlistListRef`. Measure `offsetTop`
  // before paint and observe hero resizes (title wrapping, Spotify/Reset Cover
  // chips appearing or disappearing) so virtual row offsets stay aligned.
  const playlistTracks = selectedPlaylist?.tracks ?? [];
  const playlistScrollRef = useRef<HTMLDivElement | null>(null);
  const playlistHeroRef = useRef<HTMLDivElement | null>(null);
  const playlistListRef = useRef<HTMLDivElement | null>(null);
  const [playlistScrollMargin, setPlaylistScrollMargin] = useState(0);

  useLayoutEffect(() => {
    if (!selectedPlaylist) return;
    const updateMargin = () => {
      // offsetTop is relative to `playlistScrollRef` because it has `relative`.
      const top = playlistListRef.current?.offsetTop ?? 0;
      setPlaylistScrollMargin(top);
    };
    updateMargin();
    const heroEl = playlistHeroRef.current;
    // Guard for test/older environments lacking ResizeObserver.
    if (!heroEl || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(updateMargin);
    ro.observe(heroEl);
    return () => ro.disconnect();
  }, [selectedPlaylist?.folder.id, playlistTracks.length]);

  const playlistVirtualizer = useVirtualizer({
    count: playlistTracks.length,
    getScrollElement: () => playlistScrollRef.current,
    estimateSize: () => 68,
    overscan: 10,
    scrollMargin: playlistScrollMargin,
  });

  const permissionsMissing =
    isAndroid &&
    permissions &&
    (!permissions.audioGranted || !permissions.notificationsGranted);

  // Any active detail view suppresses the top "Your Library" header & chips.
  const isDrilldown = Boolean(
    selectedPlaylist ||
      selectedUserPlaylist ||
      selectedLikedSongs ||
      selectedAlbum ||
      selectedArtist
  );

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {/* Header & Filter Chips (hidden inside drill-down views and audiobook-only Folders) */}
      {!isDrilldown && !(audiobookOnly && libraryTab === "folders") && (
        <header className="shrink-0 border-b border-[#2A1619] bg-black px-4 pt-4 pb-3 md:px-8 md:pt-6">
          <div className="flex items-center justify-between gap-3">
            <h1 className="text-2xl font-bold tracking-tight text-white">
              Your Library
            </h1>
            <button
              type="button"
              disabled={scanning}
              onClick={() => void rescanAll()}
              className="flex min-h-[42px] items-center gap-1.5 rounded-full border border-[#2A1619] bg-[#110C0D] px-3.5 text-xs font-semibold text-white transition hover:bg-[#161012] disabled:opacity-50"
            >
              <RefreshCw
                size={14}
                className={scanning ? "animate-spin text-[#EF4444]" : ""}
              />
              <span>{scanning ? "Scanning..." : "Rescan"}</span>
            </button>
          </div>

          <div className="mt-3 flex gap-2 overflow-x-auto pb-0.5 no-scrollbar">
            {CHIPS.map((chip) => {
              const active = libraryTab === chip.id;
              return (
                <button
                  key={chip.id}
                  type="button"
                  onClick={() => setLibraryTab(chip.id)}
                  className={`min-h-[42px] shrink-0 rounded-full px-4 text-xs font-bold transition ${
                    active
                      ? "bg-[#B91C1C] text-white shadow-[0_4px_16px_rgba(185,28,28,0.4)]"
                      : "border border-[#2A1619] bg-[#110C0D] text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                  }`}
                >
                  {chip.label}
                </button>
              );
            })}
          </div>
        </header>
      )}

      {/* Folder Playlist Detail Drill-down (Spotify-Faithful Full-Screen + Virtualized) */}
      {selectedUserPlaylist ? (
        <UserPlaylistView playlist={selectedUserPlaylist} />
      ) : selectedLikedSongs ? (
        <div className="relative min-h-0 flex-1 overflow-y-auto bg-black marcy-scroll">
          <div className="sticky top-0 z-10 flex items-center gap-2 bg-[#1D070B]/90 px-3 py-2 backdrop-blur-md">
            <button
              type="button"
              onClick={clearDrilldown}
              className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-white transition hover:bg-white/10"
              aria-label="Back"
            >
              <ArrowLeft size={20} />
            </button>
            <span className="truncate text-sm font-semibold text-white/90">
              Liked Songs
            </span>
          </div>
          <div className="bg-gradient-to-b from-[#450A0A] via-[#170609] to-black px-5 pt-3 pb-5 md:px-8">
            <div className="flex flex-wrap items-center justify-between gap-4">
              <div className="flex items-center gap-4">
                <div className="flex h-20 w-20 sm:h-28 sm:w-28 shrink-0 items-center justify-center rounded-2xl bg-gradient-to-br from-[#EF4444] to-[#7F1D1D] shadow-[0_16px_40px_rgba(185,28,28,0.45)]">
                  <Heart size={40} className="fill-white text-white" />
                </div>
                <div>
                  <div className="text-xs font-semibold uppercase tracking-wider text-[#F87171]">
                    Smart Playlist
                  </div>
                  <h1 className="text-2xl font-bold text-white sm:text-3xl">
                    Liked Songs
                  </h1>
                  <div className="mt-1 text-xs text-[#A1A1AA]">
                    {pluralize(likedTracks.length, "track")}
                  </div>
                </div>
              </div>
              <div className="flex items-center gap-2.5">
                <button
                  type="button"
                  disabled={likedTracks.length === 0}
                  onClick={() => void shuffleContext(likedTracks, "Liked Songs")}
                  className="flex h-11 w-11 items-center justify-center rounded-full bg-white/10 text-[#F87171] hover:bg-white/15 disabled:opacity-40"
                  aria-label="Shuffle Liked Songs"
                >
                  <Shuffle size={19} />
                </button>
                <button
                  type="button"
                  disabled={likedTracks.length === 0}
                  onClick={() =>
                    void playContext(likedTracks, 0, false, "Liked Songs")
                  }
                  className="flex h-12 w-12 items-center justify-center rounded-full bg-[#B91C1C] text-white shadow-lg hover:bg-[#991B1B] disabled:opacity-40"
                  aria-label="Play Liked Songs"
                >
                  <Play size={22} className="ml-0.5 fill-white" />
                </button>
              </div>
            </div>
          </div>
          <div className="px-4 pb-24 pt-2 md:px-8 md:pb-8">
            {likedTracks.length === 0 ? (
              <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center text-sm text-[#A1A1AA]">
                Tap the heart icon on any song or audiobook to save it here.
              </div>
            ) : (
              <div className="space-y-1.5">
                {likedTracks.map((track, idx) => {
                  const isCurrent = currentUri === track.uri;
                  return (
                    <div
                      key={track.id}
                      className="flex min-h-[62px] items-center gap-2 rounded-xl border border-[#2A1619]/60 bg-[#110C0D] px-2.5 py-1.5 hover:bg-[#161012]"
                    >
                      <button
                        type="button"
                        onClick={() =>
                          void playContext(
                            likedTracks,
                            idx,
                            false,
                            "Liked Songs"
                          )
                        }
                        className="flex min-w-0 flex-1 items-center gap-3 text-left"
                      >
                        <TrackArtwork
                          artHash={track.artHash}
                          mediaType={track.mediaType}
                          className="h-11 w-11 shrink-0"
                          rounded="lg"
                          isPlaying={isCurrent}
                        />
                        <div className="min-w-0 flex-1">
                          <div
                            className={`truncate text-sm font-semibold ${
                              isCurrent ? "text-[#F87171]" : "text-white"
                            }`}
                          >
                            {track.title}
                          </div>
                          <div className="truncate text-xs text-[#A1A1AA]">
                            {track.artist || "Unknown Artist"} ·{" "}
                            {formatTime(track.durationMs)}
                          </div>
                        </div>
                      </button>
                      <button
                        type="button"
                        onClick={() => void toggleFavorite(track.id)}
                        className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-[#EF4444] hover:bg-white/10"
                        aria-label={`Remove ${track.title} from Liked Songs`}
                        aria-pressed="true"
                      >
                        <Heart size={16} className="fill-[#EF4444]" />
                      </button>
                      <button
                        type="button"
                        onClick={() => openTrackActionMenu(track)}
                        className="flex h-11 w-11 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
                        aria-label={`More options for ${track.title}`}
                        title="More options"
                      >
                        <MoreHorizontal size={17} />
                      </button>
                      <button
                        type="button"
                        onClick={() => void enqueueNext(track)}
                        className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-[#A1A1AA] hover:bg-white/10 hover:text-white"
                        aria-label={`Play ${track.title} next`}
                      >
                        <ListPlus size={17} />
                      </button>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      ) : selectedPlaylist ? (
        <div
          ref={playlistScrollRef}
          className="relative min-h-0 flex-1 overflow-y-auto bg-black marcy-scroll"
        >
          {/* Slim Sticky Top Back Bar */}
          <div className="sticky top-0 z-10 flex items-center gap-2 bg-[#1D070B]/90 px-3 py-2 backdrop-blur-md">
            <button
              type="button"
              onClick={clearDrilldown}
              className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-white transition hover:bg-white/10"
              aria-label="Back"
            >
              <ArrowLeft size={20} />
            </button>
            <span className="truncate text-sm font-semibold text-white/90">
              {selectedPlaylist.folder.name}
            </span>
          </div>

          {/* Centered Art Top (tap to pick cover) + Left-Aligned Full Title + Spotify Play/Shuffle Row */}
          <div
            ref={playlistHeroRef}
            className="bg-gradient-to-b from-[#2E0B11] via-[#120608] to-black px-5 pt-2 pb-4 md:px-8"
          >
            <input
              ref={coverInputRef}
              type="file"
              accept="image/*"
              className="hidden"
              onChange={async (e) => {
                const file = e.target.files?.[0];
                // Reset value so re-selecting the exact same file fires onChange.
                e.target.value = "";
                if (!file || !selectedPlaylist) return;
                setUpdatingCover(true);
                try {
                  // Center-crops to 512x512 JPEG bytes (falls back to raw file bytes).
                  const bytes = await prepareSquareCoverJpeg(file, 512);
                  await setPlaylistCustomCover(
                    selectedPlaylist.folder.id,
                    bytes
                  );
                } catch (err) {
                  setError(err instanceof Error ? err.message : String(err));
                } finally {
                  setUpdatingCover(false);
                }
              }}
            />

            <div className="relative mx-auto w-fit">
              <button
                type="button"
                disabled={updatingCover}
                onClick={() => coverInputRef.current?.click()}
                className="group relative block rounded-xl focus:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444] disabled:opacity-60"
                title="Choose custom playlist cover art"
                aria-label="Choose custom playlist cover art"
              >
                <PlaylistCoverGrid
                  artHashes={selectedPlaylist.artHashes}
                  customArtHash={selectedPlaylist.customArtHash}
                  className="h-48 w-48 sm:h-52 sm:w-52 shadow-[0_20px_50px_rgba(0,0,0,0.75)]"
                  iconSize={48}
                  rounded="xl"
                />
                <span className="absolute bottom-2.5 right-2.5 flex h-9 items-center gap-1.5 rounded-full border border-white/20 bg-black/75 px-3 text-[11px] font-semibold text-white backdrop-blur-md transition group-hover:bg-[#B91C1C]">
                  <Camera size={14} />
                  <span>{updatingCover ? "Saving..." : "Cover"}</span>
                </span>
              </button>
            </div>

            <h1 className="mt-5 text-2xl font-bold leading-tight tracking-tight text-white sm:text-3xl">
              {selectedPlaylist.folder.name}
            </h1>

            <div className="mt-2 flex items-center justify-between gap-3">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs font-semibold text-[#F87171]">
                    Folder Playlist
                  </span>
                  {selectedPlaylistSpotify && (
                    <span className="rounded-full border border-emerald-500/30 bg-emerald-500/15 px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide text-emerald-300">
                      Spotify
                    </span>
                  )}
                  {selectedPlaylist.customArtHash && (
                    <button
                      type="button"
                      disabled={updatingCover}
                      onClick={() =>
                        void setPlaylistCustomCover(
                          selectedPlaylist.folder.id,
                          null
                        )
                      }
                      className="flex items-center gap-1 rounded-full border border-[#2A1619] bg-[#161012] px-2 py-0.5 text-[10px] font-semibold text-[#A1A1AA] hover:text-white disabled:opacity-40"
                      title="Revert to album mosaic cover"
                    >
                      <RotateCcw size={10} />
                      <span>Reset cover</span>
                    </button>
                  )}
                </div>
                <div className="mt-0.5 text-xs text-[#A1A1AA]">
                  {pluralize(selectedPlaylist.tracks.length, "song")} ·{" "}
                  {formatLongDuration(selectedPlaylist.totalDurationMs)}
                </div>
              </div>

              <div className="flex shrink-0 items-center gap-3">
                {/* Spotify playlist resync relies on desktop importer tooling */}
                {!isAndroid && selectedPlaylistSpotify && (
                  <button
                    type="button"
                    onClick={() =>
                      void syncSpotifyPlaylist(selectedPlaylist.folder.id)
                    }
                    className="flex h-11 items-center gap-1.5 rounded-full border border-[#2A1619] bg-[#161012] px-3.5 text-xs font-bold text-white transition hover:bg-[#24181B]"
                    title="Check Spotify for new songs (skips existing)"
                  >
                    <RefreshCw size={15} className="text-[#F87171]" />
                    <span>Sync</span>
                  </button>
                )}

                <button
                  type="button"
                  disabled={selectedPlaylist.tracks.length === 0}
                  onClick={() =>
                    void shuffleContext(
                      selectedPlaylist.tracks,
                      selectedPlaylist.folder.name
                    )
                  }
                  className="flex h-11 w-11 items-center justify-center rounded-full bg-white/10 text-[#F87171] transition hover:bg-white/15 active:scale-95 disabled:opacity-40"
                  title="True Shuffle"
                  aria-label={`True Shuffle ${selectedPlaylist.folder.name}`}
                >
                  <Shuffle size={19} />
                </button>

                <button
                  type="button"
                  disabled={selectedPlaylist.tracks.length === 0}
                  onClick={() =>
                    void playContext(
                      selectedPlaylist.tracks,
                      0,
                      false,
                      selectedPlaylist.folder.name
                    )
                  }
                  className="flex h-[52px] w-[52px] items-center justify-center rounded-full bg-[#B91C1C] text-white shadow-[0_6px_22px_rgba(185,28,28,0.55)] transition hover:bg-[#991B1B] active:scale-95 disabled:opacity-40"
                  title="Play"
                  aria-label={`Play ${selectedPlaylist.folder.name}`}
                >
                  <Play size={22} className="ml-0.5 fill-white" />
                </button>
              </div>
            </div>
          </div>

          {selectedPlaylist.tracks.length === 0 ? (
            <div className="px-5 py-10 text-center text-sm text-[#A1A1AA]">
              No songs indexed in "{selectedPlaylist.folder.name}" yet.
            </div>
          ) : (
            <div ref={playlistListRef} className="px-2 pb-6 md:px-6">
              <div
                style={{
                  height: `${playlistVirtualizer.getTotalSize()}px`,
                  position: "relative",
                  width: "100%",
                }}
              >
                {playlistVirtualizer.getVirtualItems().map((vRow) => {
                  const song = playlistTracks[vRow.index];
                  const isCurrent = currentUri === song.uri;
                  return (
                    <div
                      key={song.id}
                      style={{
                        position: "absolute",
                        top: 0,
                        left: 0,
                        width: "100%",
                        height: `${vRow.size}px`,
                        // Subtract scrollMargin because @tanstack/react-virtual
                        // includes it in vRow.start, while this wrapper sits at
                        // the top of playlistListRef (already below the hero).
                        transform: `translateY(${vRow.start - playlistVirtualizer.options.scrollMargin}px)`,
                      }}
                      className="flex items-center gap-2 rounded-xl px-2 transition hover:bg-[#110C0D]"
                    >
                      <button
                        type="button"
                        onClick={() =>
                          void playContext(
                            playlistTracks,
                            vRow.index,
                            false,
                            selectedPlaylist.folder.name
                          )
                        }
                        className="flex min-w-0 flex-1 items-center gap-3 text-left"
                      >
                        <TrackArtwork
                          artHash={song.artHash}
                          className="h-12 w-12"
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
                        <MoreHorizontal size={17} />
                      </button>

                      <button
                        type="button"
                        onClick={() => void enqueueEnd(song)}
                        className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                        title="Add to queue"
                        aria-label={`Add ${song.title} to queue`}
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
      ) : selectedAlbum ? (
        <div className="flex-1 overflow-y-auto px-4 pt-4 pb-8 md:px-8 marcy-scroll">
          <button
            type="button"
            onClick={clearDrilldown}
            className="mb-4 flex min-h-[44px] items-center gap-2 rounded-xl px-2 text-sm font-semibold text-[#A1A1AA] hover:bg-[#110C0D] hover:text-white"
          >
            <ArrowLeft size={18} />
            <span>Back to Albums</span>
          </button>

          <div className="flex flex-col gap-5 sm:flex-row sm:items-end">
            <TrackArtwork
              artHash={selectedAlbum.artHash}
              className="h-40 w-40 sm:h-48 sm:w-48"
              iconSize={48}
              rounded="2xl"
            />
            <div className="min-w-0 flex-1">
              <div className="text-xs font-semibold uppercase tracking-wider text-[#F87171]">
                Album
              </div>
              <h1 className="mt-1 text-2xl font-bold text-white sm:text-3xl">
                {selectedAlbum.album}
              </h1>
              <p className="mt-1 text-sm text-[#A1A1AA]">
                {selectedAlbum.albumArtist} · {albumTracks.length} songs ·{" "}
                {formatLongDuration(selectedAlbum.totalDurationMs)}
              </p>

              <div className="mt-4 flex flex-wrap gap-2.5">
                <button
                  type="button"
                  onClick={() =>
                    void playContext(
                      albumTracks,
                      0,
                      false,
                      selectedAlbum.album
                    )
                  }
                  className="flex min-h-[48px] items-center gap-2 rounded-full bg-[#B91C1C] px-6 text-sm font-bold text-white transition hover:bg-[#991B1B]"
                >
                  <Play size={17} className="fill-white" />
                  <span>Play</span>
                </button>
                <button
                  type="button"
                  onClick={() =>
                    void shuffleContext(albumTracks, selectedAlbum.album)
                  }
                  className="flex min-h-[48px] items-center gap-2 rounded-full border border-[#2A1619] bg-[#110C0D] px-5 text-sm font-semibold text-white transition hover:bg-[#161012]"
                >
                  <Shuffle size={17} className="text-[#F87171]" />
                  <span>Shuffle</span>
                </button>
              </div>
            </div>
          </div>

          <div className="mt-6 space-y-1">
            {albumTracks.map((track, idx) => {
              const isCurrent = currentUri === track.uri;
              return (
                <div
                  key={track.id}
                  className="flex min-h-[60px] items-center gap-3 rounded-xl px-3 py-1.5 transition hover:bg-[#110C0D]"
                >
                  <span className="w-6 shrink-0 text-center text-xs tabular-nums text-[#A1A1AA]">
                    {track.trackNo ?? idx + 1}
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      void playContext(
                        albumTracks,
                        idx,
                        false,
                        selectedAlbum.album
                      )
                    }
                    className="min-w-0 flex-1 text-left"
                  >
                    <div
                      className={`truncate text-sm font-semibold ${
                        isCurrent ? "text-[#F87171]" : "text-white"
                      }`}
                    >
                      {track.title}
                    </div>
                    <div className="truncate text-xs text-[#A1A1AA]">
                      {track.artist}
                    </div>
                  </button>
                  <span className="text-xs tabular-nums text-[#A1A1AA]">
                    {formatTime(track.durationMs)}
                  </span>
                  <button
                    type="button"
                    onClick={() => openTrackActionMenu(track)}
                    className="flex h-11 w-11 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
                    aria-label={`More options for ${track.title}`}
                    title="More options"
                  >
                    <MoreHorizontal size={17} />
                  </button>
                  <button
                    type="button"
                    onClick={() => void enqueueNext(track)}
                    className="flex h-11 w-11 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
                    title="Play next"
                    aria-label={`Play next: ${track.title}`}
                  >
                    <ListPlus size={17} />
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      ) : selectedArtist ? (
        /* Artist Detail Drill-down */
        <div className="flex-1 overflow-y-auto px-4 pt-4 pb-8 md:px-8 marcy-scroll">
          <button
            type="button"
            onClick={clearDrilldown}
            className="mb-4 flex min-h-[44px] items-center gap-2 rounded-xl px-2 text-sm font-semibold text-[#A1A1AA] hover:bg-[#110C0D] hover:text-white"
          >
            <ArrowLeft size={18} />
            <span>Back to Artists</span>
          </button>

          <div className="flex flex-wrap items-center justify-between gap-4 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-5">
            <div>
              <div className="text-xs font-semibold uppercase tracking-wider text-[#F87171]">
                Artist
              </div>
              <h1 className="mt-1 text-2xl font-bold text-white md:text-3xl">
                {selectedArtist}
              </h1>
              <p className="mt-1 text-xs text-[#A1A1AA]">
                {pluralize(artistTracks.length, "song")} ·{" "}
                {pluralize(artistAlbums.length, "album")}
              </p>
            </div>
            <div className="flex gap-2.5">
              <button
                type="button"
                onClick={() =>
                  void playContext(artistTracks, 0, false, selectedArtist)
                }
                className="flex min-h-[48px] items-center gap-2 rounded-full bg-[#B91C1C] px-5 text-sm font-bold text-white hover:bg-[#991B1B]"
              >
                <Play size={17} className="fill-white" />
                <span>Play</span>
              </button>
              <button
                type="button"
                onClick={() =>
                  void shuffleContext(artistTracks, selectedArtist)
                }
                className="flex min-h-[48px] items-center gap-2 rounded-full border border-[#2A1619] bg-[#161012] px-5 text-sm font-semibold text-white hover:bg-[#22171B]"
              >
                <Shuffle size={17} className="text-[#F87171]" />
                <span>Shuffle</span>
              </button>
            </div>
          </div>

          {artistAlbums.length > 0 && (
            <section className="mt-6">
              <h3 className="mb-3 text-base font-bold text-white">Albums</h3>
              <div className="flex gap-3.5 overflow-x-auto pb-2 no-scrollbar">
                {artistAlbums.map((album) => (
                  <button
                    key={`${album.album}-${album.albumArtist}`}
                    type="button"
                    onClick={() => openAlbum(album)}
                    className="w-[144px] shrink-0 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-left transition hover:bg-[#161012]"
                  >
                    <TrackArtwork
                      artHash={album.artHash}
                      className="aspect-square w-full"
                      rounded="xl"
                    />
                    <div className="mt-2 truncate text-sm font-semibold text-white">
                      {album.album}
                    </div>
                    <div className="text-xs text-[#A1A1AA]">
                      {pluralize(album.trackCount, "song")}
                    </div>
                  </button>
                ))}
              </div>
            </section>
          )}

          <section className="mt-6">
            <h3 className="mb-2 text-base font-bold text-white">Songs</h3>
            <div className="space-y-1">
              {artistTracks.map((track, idx) => {
                const isCurrent = currentUri === track.uri;
                return (
                  <div
                    key={track.id}
                    className="flex min-h-[60px] items-center gap-3 rounded-xl px-2.5 py-1.5 hover:bg-[#110C0D]"
                  >
                    <button
                      type="button"
                      onClick={() =>
                        void playContext(
                          artistTracks,
                          idx,
                          false,
                          selectedArtist
                        )
                      }
                      className="flex min-w-0 flex-1 items-center gap-3 text-left"
                    >
                      <TrackArtwork
                        artHash={track.artHash}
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
                          {track.title}
                        </div>
                        <div className="truncate text-xs text-[#A1A1AA]">
                          {track.album}
                        </div>
                      </div>
                    </button>
                    <span className="text-xs tabular-nums text-[#A1A1AA]">
                      {formatTime(track.durationMs)}
                    </span>
                    <button
                      type="button"
                      onClick={() => openTrackActionMenu(track)}
                      className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
                      aria-label={`More options for ${track.title}`}
                      title="More options"
                    >
                      <MoreHorizontal size={17} />
                    </button>
                    <button
                      type="button"
                      onClick={() => void enqueueEnd(track)}
                      className="flex h-11 w-11 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#EF4444]"
                      title="Add to queue"
                      aria-label={`Add to queue: ${track.title}`}
                    >
                      <ListEnd size={17} />
                    </button>
                  </div>
                );
              })}
            </div>
          </section>
        </div>
      ) : libraryTab === "playlists" ? (
        /* Playlists Grid: Liked Songs + Custom Playlists + Folder Playlists */
        <div className="flex-1 overflow-y-auto px-4 pt-4 pb-24 md:px-8 md:pb-8 marcy-scroll space-y-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-semibold text-[#A1A1AA]">
              {pluralize(userPlaylists.length + folderPlaylists.length + 1, "playlist")}
            </span>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => setShowNewPlaylist((v) => !v)}
                className="flex min-h-[40px] items-center gap-1.5 rounded-full bg-[#B91C1C] px-4 text-xs font-bold text-white transition hover:bg-[#991B1B]"
              >
                <Plus size={14} />
                <span>New Playlist</span>
              </button>
              <button
                type="button"
                onClick={() => setSpotifyImportOpen(true)}
                className="flex min-h-[40px] items-center gap-2 rounded-full border border-[#2A1619] bg-[#110C0D] px-4 text-xs font-bold text-white transition hover:bg-[#161012]"
              >
                <Download size={14} className="text-[#EF4444]" />
                <span>Import from Spotify</span>
              </button>
            </div>
          </div>

          {showNewPlaylist && (
            <div className="flex gap-2 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3">
              <input
                type="text"
                value={newPlaylistName}
                onChange={(e) => setNewPlaylistName(e.target.value)}
                onKeyDown={async (e) => {
                  if (e.key === "Escape") {
                    setShowNewPlaylist(false);
                    setNewPlaylistName("");
                    return;
                  }
                  if (e.key === "Enter" && newPlaylistName.trim()) {
                    const created = await createUserPlaylist(newPlaylistName.trim());
                    if (created) {
                      setNewPlaylistName("");
                      setShowNewPlaylist(false);
                      openUserPlaylist(created.id);
                    }
                  }
                }}
                placeholder="Playlist name (e.g., Midnight Drive)..."
                aria-label="New playlist name"
                autoFocus
                className="min-h-[42px] flex-1 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
              />
              <button
                type="button"
                disabled={!newPlaylistName.trim()}
                onClick={async () => {
                  const created = await createUserPlaylist(newPlaylistName.trim());
                  if (created) {
                    setNewPlaylistName("");
                    setShowNewPlaylist(false);
                    openUserPlaylist(created.id);
                  }
                }}
                className="min-h-[42px] rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B] disabled:opacity-40"
              >
                Create
              </button>
            </div>
          )}

          <div className="grid grid-cols-2 gap-3.5 sm:grid-cols-3 lg:grid-cols-5">
            {/* Pinned Liked Songs Card */}
            <div className="rounded-2xl border border-[#991B1B]/50 bg-[#140A0C] p-3 transition hover:bg-[#1C0E11]">
              <button
                type="button"
                onClick={() => openLikedSongs()}
                className="block w-full text-left"
              >
                <div className="flex aspect-square w-full items-center justify-center rounded-xl bg-gradient-to-br from-[#EF4444] via-[#B91C1C] to-[#450A0A] shadow-lg">
                  <Heart size={40} className="fill-white text-white" />
                </div>
                <div className="mt-2.5 truncate text-sm font-bold text-white">
                  Liked Songs
                </div>
                <div className="truncate text-xs text-[#A1A1AA]">
                  {pluralize(likedTracks.length, "track")}
                </div>
              </button>
            </div>

            {/* Editable User Playlists */}
            {userPlaylists.map((pl) => (
              <div
                key={`user-${pl.id}`}
                className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 transition hover:bg-[#161012]"
              >
                <div className="relative">
                  <button
                    type="button"
                    onClick={() => openUserPlaylist(pl.id)}
                    className="block w-full text-left"
                  >
                    <PlaylistCoverGrid
                      artHashes={pl.artHashes}
                      customArtHash={pl.customArtHash}
                      className="aspect-square w-full"
                      iconSize={34}
                      rounded="xl"
                    />
                  </button>
                  <span className="pointer-events-none absolute left-2 top-2 rounded-full border border-[#EF4444]/40 bg-black/75 px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide text-[#F87171] backdrop-blur-sm">
                    Custom
                  </span>
                </div>
                <button
                  type="button"
                  onClick={() => openUserPlaylist(pl.id)}
                  className="mt-2.5 block w-full text-left"
                >
                  <div className="truncate text-sm font-bold text-white">
                    {pl.name}
                  </div>
                  <div className="truncate text-xs text-[#A1A1AA]">
                    {pluralize(pl.trackCount, "song")} ·{" "}
                    {formatLongDuration(pl.totalDurationMs)}
                  </div>
                </button>
              </div>
            ))}

            {/* Folder Playlists */}
            {folderPlaylists.map((pl) => {
              const isSpotify = spotifyImportByFolderId.has(pl.folder.id);
              return (
                <div
                  key={pl.folder.id}
                  className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 transition hover:bg-[#161012]"
                >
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
                        iconSize={34}
                        rounded="xl"
                      />
                    </button>
                    {isSpotify && (
                      <span className="pointer-events-none absolute left-2 top-2 rounded-full border border-emerald-500/40 bg-black/75 px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide text-emerald-300 backdrop-blur-sm">
                        Spotify
                      </span>
                    )}
                    <button
                      type="button"
                      disabled={pl.tracks.length === 0}
                      onClick={() =>
                        void shuffleContext(pl.tracks, pl.folder.name)
                      }
                      className="absolute bottom-2 right-2 flex h-10 w-10 items-center justify-center rounded-full bg-[#B91C1C] text-white shadow-lg transition hover:bg-[#991B1B] active:scale-95 disabled:opacity-40"
                      title={`True Shuffle ${pl.folder.name}`}
                      aria-label={`Shuffle ${pl.folder.name}`}
                    >
                      <Shuffle size={16} />
                    </button>
                  </div>
                  <button
                    type="button"
                    onClick={() => openPlaylist(pl.folder.id)}
                    className="mt-2.5 block w-full text-left"
                  >
                    <div className="truncate text-sm font-bold text-white">
                      {pl.folder.name}
                    </div>
                    <div className="truncate text-xs text-[#A1A1AA]">
                      {pluralize(pl.tracks.length, "song")} ·{" "}
                      {formatLongDuration(pl.totalDurationMs)}
                    </div>
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      ) : libraryTab === "songs" ? (
        /* Songs Tab (Virtualized + Filter/Sort) */
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-4 py-3 md:px-8">
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <div className="relative min-w-[140px] max-w-xs flex-1">
                <FilterIcon
                  size={14}
                  className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-[#A1A1AA]"
                />
                <input
                  type="text"
                  value={filterQuery}
                  onChange={(e) => setFilterQuery(e.target.value)}
                  placeholder="Filter songs..."
                  aria-label="Filter songs"
                  className="min-h-[38px] w-full rounded-full border border-[#2A1619] bg-[#110C0D] pl-8 pr-3 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
                />
              </div>
              <select
                value={sortBy}
                onChange={(e) =>
                  setSortBy(
                    e.target.value as
                      | "title"
                      | "artist"
                      | "album"
                      | "duration"
                      | "recent"
                  )
                }
                aria-label="Sort songs"
                className="min-h-[38px] rounded-full border border-[#2A1619] bg-[#110C0D] px-3 text-xs font-semibold text-white outline-none focus:border-[#EF4444]"
              >
                <option value="title">Title A–Z</option>
                <option value="artist">Artist</option>
                <option value="album">Album</option>
                <option value="duration">Duration</option>
                <option value="recent">Recently Added</option>
              </select>
            </div>

            <div className="flex items-center gap-2">
              <span className="hidden sm:inline text-xs font-semibold text-[#A1A1AA]">
                {pluralize(filteredSongs.length, "song")}
              </span>
              {filteredSongs.length > 0 && (
                <>
                  <button
                    type="button"
                    onClick={() =>
                      void playContext(filteredSongs, 0, false, "All Songs")
                    }
                    className="flex min-h-[38px] items-center gap-1.5 rounded-full border border-[#2A1619] bg-[#110C0D] px-3.5 text-xs font-semibold text-white hover:bg-[#161012]"
                  >
                    <Play size={14} className="fill-white" />
                    <span>Play</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => void shuffleContext(filteredSongs, "All Songs")}
                    className="flex min-h-[38px] items-center gap-1.5 rounded-full bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B]"
                  >
                    <Shuffle size={14} />
                    <span>Shuffle</span>
                  </button>
                </>
              )}
            </div>
          </div>

          {filteredSongs.length === 0 ? (
            <div className="px-4 py-10 text-center text-sm text-[#A1A1AA]">
              {filterQuery.trim()
                ? `No songs match "${filterQuery}".`
                : "No music tracks indexed yet. Open the Folders tab to add a music folder."}
            </div>
          ) : (
            <div
              ref={songsScrollRef}
              className="min-h-0 flex-1 overflow-y-auto px-2 pb-24 md:px-6 md:pb-6 marcy-scroll"
            >
              <div
                style={{
                  height: `${songVirtualizer.getTotalSize()}px`,
                  position: "relative",
                  width: "100%",
                }}
              >
                {songVirtualizer.getVirtualItems().map((vRow) => {
                  const song = filteredSongs[vRow.index];
                  const isCurrent = currentUri === song.uri;
                  return (
                    <div
                      key={song.id}
                      style={{
                        position: "absolute",
                        top: 0,
                        left: 0,
                        width: "100%",
                        height: `${vRow.size}px`,
                        transform: `translateY(${vRow.start}px)`,
                      }}
                      className="flex items-center gap-2 rounded-xl px-2 transition hover:bg-[#110C0D]"
                    >
                      <button
                        type="button"
                        onClick={() =>
                          void playContext(
                            filteredSongs,
                            vRow.index,
                            false,
                            "All Songs"
                          )
                        }
                        className="flex min-w-0 flex-1 items-center gap-3 text-left"
                      >
                        <TrackArtwork
                          artHash={song.artHash}
                          className="h-12 w-12"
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
                        onClick={() => void toggleFavorite(song.id)}
                        className={`flex h-10 w-10 shrink-0 items-center justify-center rounded-full transition hover:bg-white/10 ${
                          favoriteTrackIds[song.id]
                            ? "text-[#EF4444]"
                            : "text-[#A1A1AA] hover:text-white"
                        }`}
                        aria-label={
                          favoriteTrackIds[song.id]
                            ? `Remove ${song.title} from Liked Songs`
                            : `Add ${song.title} to Liked Songs`
                        }
                        aria-pressed={Boolean(favoriteTrackIds[song.id])}
                      >
                        <Heart
                          size={16}
                          className={
                            favoriteTrackIds[song.id] ? "fill-[#EF4444]" : ""
                          }
                        />
                      </button>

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
                        onClick={() => void enqueueNext(song)}
                        className="flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                        title="Play Next"
                        aria-label={`Play ${song.title} next`}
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
      ) : libraryTab === "albums" ? (
        /* Albums Grid */
        <div className="flex-1 overflow-y-auto px-4 pt-4 pb-24 md:px-8 md:pb-8 marcy-scroll space-y-4">
          {albums.length > 0 && (
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[160px] max-w-xs flex-1">
                <FilterIcon
                  size={14}
                  className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-[#A1A1AA]"
                />
                <input
                  type="text"
                  value={filterQuery}
                  onChange={(e) => setFilterQuery(e.target.value)}
                  placeholder="Filter albums..."
                  aria-label="Filter albums"
                  className="min-h-[38px] w-full rounded-full border border-[#2A1619] bg-[#110C0D] pl-8 pr-3 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
                />
              </div>
              <select
                value={albumSort}
                onChange={(e) =>
                  setSortBy(
                    e.target.value as
                      | "title"
                      | "artist"
                      | "album"
                      | "duration"
                      | "recent"
                  )
                }
                aria-label="Sort albums"
                className="min-h-[38px] rounded-full border border-[#2A1619] bg-[#110C0D] px-3 text-xs font-semibold text-white outline-none focus:border-[#EF4444]"
              >
                <option value="title">Title A–Z</option>
                <option value="artist">Artist</option>
                <option value="duration">Duration</option>
              </select>
            </div>
          )}
          {filteredAlbums.length === 0 ? (
            <div className="py-10 text-center text-sm text-[#A1A1AA]">
              {filterQuery.trim()
                ? `No albums match "${filterQuery}".`
                : "No albums indexed yet."}
            </div>
          ) : (
            <div className="grid grid-cols-2 gap-3.5 sm:grid-cols-3 lg:grid-cols-5">
              {filteredAlbums.map((album) => (
                <button
                  key={`${album.album}-${album.albumArtist}`}
                  type="button"
                  onClick={() => openAlbum(album)}
                  className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3 text-left transition hover:bg-[#161012]"
                >
                  <TrackArtwork
                    artHash={album.artHash}
                    className="aspect-square w-full"
                    iconSize={30}
                    rounded="xl"
                  />
                  <div className="mt-2.5 truncate text-sm font-semibold text-white">
                    {album.album}
                  </div>
                  <div className="truncate text-xs text-[#A1A1AA]">
                    {album.albumArtist} · {album.trackCount}
                  </div>
                </button>
              ))}
            </div>
          )}
        </div>
      ) : libraryTab === "artists" ? (
        /* Artists Grid */
        <div className="flex-1 overflow-y-auto px-4 pt-4 pb-24 md:px-8 md:pb-8 marcy-scroll space-y-4">
          {artists.length > 0 && (
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[160px] max-w-xs flex-1">
                <FilterIcon
                  size={14}
                  className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-[#A1A1AA]"
                />
                <input
                  type="text"
                  value={filterQuery}
                  onChange={(e) => setFilterQuery(e.target.value)}
                  placeholder="Filter artists..."
                  aria-label="Filter artists"
                  className="min-h-[38px] w-full rounded-full border border-[#2A1619] bg-[#110C0D] pl-8 pr-3 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
                />
              </div>
              <select
                value={artistSort}
                onChange={(e) =>
                  setSortBy(
                    e.target.value as
                      | "title"
                      | "artist"
                      | "album"
                      | "duration"
                      | "recent"
                  )
                }
                aria-label="Sort artists"
                className="min-h-[38px] rounded-full border border-[#2A1619] bg-[#110C0D] px-3 text-xs font-semibold text-white outline-none focus:border-[#EF4444]"
              >
                <option value="title">Name A–Z</option>
                <option value="duration">Most Songs</option>
              </select>
            </div>
          )}
          {filteredArtists.length === 0 ? (
            <div className="py-10 text-center text-sm text-[#A1A1AA]">
              {filterQuery.trim()
                ? `No artists match "${filterQuery}".`
                : "No artists indexed yet."}
            </div>
          ) : (
            <div className="grid grid-cols-2 gap-3.5 sm:grid-cols-3 lg:grid-cols-5">
              {filteredArtists.map((artist) => (
                <button
                  key={artist.name}
                  type="button"
                  onClick={() => openArtist(artist.name)}
                  className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 text-center transition hover:bg-[#161012]"
                >
                  <TrackArtwork
                    artHash={artist.artHash}
                    className="mx-auto h-24 w-24"
                    iconSize={28}
                    rounded="full"
                  />
                  <div className="mt-3 truncate text-sm font-semibold text-white">
                    {artist.name}
                  </div>
                  <div className="text-xs text-[#A1A1AA]">
                    {pluralize(artist.albumCount, "album")} ·{" "}
                    {pluralize(artist.trackCount, "song")}
                  </div>
                </button>
              ))}
            </div>
          )}
        </div>
      ) : libraryTab === "audiobooks" ? (
        /* Audiobooks List */
        <div className="flex-1 overflow-y-auto px-4 pt-4 pb-24 md:px-8 md:pb-8 marcy-scroll space-y-4">
          {audiobooks.length > 0 && (
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[160px] max-w-xs flex-1">
                <FilterIcon
                  size={14}
                  className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-[#A1A1AA]"
                />
                <input
                  type="text"
                  value={filterQuery}
                  onChange={(e) => setFilterQuery(e.target.value)}
                  placeholder="Filter audiobooks..."
                  aria-label="Filter audiobooks"
                  className="min-h-[38px] w-full rounded-full border border-[#2A1619] bg-[#110C0D] pl-8 pr-3 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
                />
              </div>
              <select
                value={audiobookSort}
                onChange={(e) =>
                  setSortBy(
                    e.target.value as
                      | "title"
                      | "artist"
                      | "album"
                      | "duration"
                      | "recent"
                  )
                }
                aria-label="Sort audiobooks"
                className="min-h-[38px] rounded-full border border-[#2A1619] bg-[#110C0D] px-3 text-xs font-semibold text-white outline-none focus:border-[#EF4444]"
              >
                <option value="title">Title A–Z</option>
                <option value="artist">Author</option>
                <option value="duration">Duration</option>
                <option value="recent">Recently Added</option>
              </select>
            </div>
          )}
          {filteredAudiobooks.length === 0 ? (
            <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center">
              <div className="text-sm font-semibold text-white">
                {filterQuery.trim()
                  ? `No audiobooks match "${filterQuery}".`
                  : "No audiobooks yet"}
              </div>
              {!filterQuery.trim() && (
                <p className="mt-1 text-xs text-[#A1A1AA]">
                  Add an Audiobook folder in the Folders tab to scan `.m4b` /
                  `.m4a` books and chapters.
                </p>
              )}
            </div>
          ) : (
            <div className="grid gap-3.5 md:grid-cols-2">
              {filteredAudiobooks.map((book) => {
                const prog = progressByBookId.get(book.id);
                const pct =
                  prog && book.durationMs > 0
                    ? Math.min(
                        100,
                        Math.round((prog.positionMs / book.durationMs) * 100)
                      )
                    : 0;
                const isCurrent = currentUri === book.uri;
                return (
                  <div
                    key={book.id}
                    className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 transition hover:bg-[#161012]"
                  >
                    <div className="flex items-start gap-3.5">
                      <TrackArtwork
                        artHash={book.artHash}
                        mediaType="audiobook"
                        className="h-20 w-20"
                        iconSize={28}
                        rounded="xl"
                        isPlaying={isCurrent}
                      />
                      <div className="min-w-0 flex-1">
                        <div className="line-clamp-2 text-base font-bold text-white leading-snug">
                          {book.title}
                        </div>
                        <div className="mt-0.5 truncate text-xs text-[#A1A1AA]">
                          {book.artist}
                        </div>
                        <div className="mt-1.5 flex flex-wrap items-center gap-2 text-xs text-[#A1A1AA]">
                          <span>{pluralize(book.chapterCount, "chapter")}</span>
                          <span>·</span>
                          <span>{formatLongDuration(book.durationMs)}</span>
                          {prog && (
                            <span className="rounded bg-[#991B1B]/30 px-1.5 py-0.5 font-semibold text-[#F87171]">
                              {formatSpeed(prog.playbackSpeed)}
                            </span>
                          )}
                        </div>
                      </div>
                    </div>

                    {prog && (
                      <div className="mt-3">
                        <div className="mb-1 flex justify-between text-[11px] text-[#A1A1AA]">
                          <span>Ch. {formatChapterNum(prog.chapterIndex)}</span>
                          <span>{pct}%</span>
                        </div>
                        <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/10">
                          <div
                            className="h-full rounded-full bg-gradient-to-r from-[#991B1B] to-[#EF4444]"
                            style={{ width: `${pct}%` }}
                          />
                        </div>
                      </div>
                    )}

                    <div className="mt-3.5 flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() =>
                          void playAudiobook(book, prog?.positionMs)
                        }
                        className="flex min-h-[46px] flex-1 items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white transition hover:bg-[#991B1B]"
                      >
                        <Play size={15} className="fill-white" />
                        <span>
                          {prog
                            ? `Resume (${formatTime(prog.positionMs)})`
                            : "Listen"}
                        </span>
                      </button>
                      <button
                        type="button"
                        onClick={() => openChaptersForTrack(book)}
                        className="flex min-h-[46px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-3.5 text-xs font-semibold text-white transition hover:bg-[#24181B]"
                      >
                        <BookOpen size={15} className="text-[#F87171]" />
                        <span>Chapters</span>
                      </button>
                      <button
                        type="button"
                        onClick={() => openTrackActionMenu(book)}
                        className="flex h-[46px] w-[46px] shrink-0 items-center justify-center rounded-xl border border-[#2A1619] bg-[#161012] text-[#A1A1AA] transition hover:bg-[#24181B] hover:text-white"
                        aria-label={`More options for ${book.title}`}
                        title="More options"
                      >
                        <MoreHorizontal size={18} />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      ) : (
        /* Folders & Storage Management */
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {audiobookOnly && (
            <div className="sticky top-0 z-10 flex shrink-0 items-center justify-between gap-2 border-b border-[#2A1619] bg-black/95 px-4 py-2.5 backdrop-blur-md md:px-8">
              <button
                type="button"
                onClick={() => openBooksHome()}
                className="flex min-h-[44px] items-center gap-2 rounded-xl px-2 text-sm font-semibold text-white transition hover:bg-[#110C0D]"
              >
                <ArrowLeft size={18} />
                <span>Back to Books</span>
              </button>
              <button
                type="button"
                disabled={scanning}
                onClick={() => void rescanAll()}
                className="flex min-h-[44px] items-center gap-1.5 rounded-full border border-[#2A1619] bg-[#110C0D] px-3.5 text-xs font-semibold text-white transition hover:bg-[#161012] disabled:opacity-50"
              >
                <RefreshCw
                  size={14}
                  className={scanning ? "animate-spin text-[#EF4444]" : ""}
                />
                <span>{scanning ? "Scanning..." : "Rescan"}</span>
              </button>
            </div>
          )}
          <div className="flex-1 overflow-y-auto px-4 pt-4 pb-24 md:px-8 md:pb-8 marcy-scroll space-y-5">
            {/* Android-only runtime storage/notification permission prompt */}
            {permissionsMissing && (
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[#EF4444]/50 bg-[#220E11] p-4">
                <div className="flex items-start gap-3">
                  <ShieldAlert
                    size={20}
                    className="mt-0.5 shrink-0 text-[#F87171]"
                  />
                  <div>
                    <div className="text-sm font-bold text-white">
                      Android Permissions Needed
                    </div>
                    <p className="text-xs text-[#A1A1AA]">
                      Grant audio storage & foreground notification access for car
                      playback.
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => void requestPermissions()}
                  className="min-h-[44px] rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B]"
                >
                  Grant Permissions
                </button>
              </div>
            )}

            <div className="flex flex-wrap gap-2.5">
              <button
                type="button"
                onClick={() => void addFolder("music")}
                className="flex min-h-[48px] items-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-sm font-bold text-white transition hover:bg-[#991B1B]"
              >
                <FolderPlus size={17} />
                <span>Add Music Folder</span>
              </button>
              <button
                type="button"
                onClick={() => void addFolder("audiobook")}
                className="flex min-h-[48px] items-center gap-2 rounded-xl border border-[#2A1619] bg-[#110C0D] px-4 text-sm font-semibold text-white transition hover:bg-[#161012]"
              >
                <BookOpen size={17} className="text-[#F87171]" />
                <span>Add Audiobook Folder</span>
              </button>
              {!audiobookOnly && (
                <button
                  type="button"
                  onClick={() => setSpotifyImportOpen(true)}
                  className="flex min-h-[48px] items-center gap-2 rounded-xl border border-[#2A1619] bg-[#110C0D] px-4 text-sm font-semibold text-white transition hover:bg-[#161012]"
                >
                  <Download size={17} className="text-[#EF4444]" />
                  <span>Import from Spotify</span>
                </button>
              )}
              {/* Android-only MediaStore scanner import (alternative to SAF folder picking) */}
              {isAndroid && (
                <button
                  type="button"
                  onClick={() => void importMediaStore()}
                  className="flex min-h-[48px] items-center gap-2 rounded-xl border border-[#2A1619] bg-[#110C0D] px-4 text-sm font-semibold text-white transition hover:bg-[#161012]"
                >
                  <Smartphone size={17} className="text-[#F87171]" />
                  <span>Import MediaStore</span>
                </button>
              )}
            </div>

            <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
              <div>
                <h2 className="text-sm font-bold text-white">Library Layout</h2>
                <p className="mt-0.5 text-xs text-[#A1A1AA]">
                  {libraryModePref === "auto"
                    ? `Auto: currently showing ${
                        audiobookOnly ? "Books Only" : "Music & Books"
                      }.`
                    : libraryModePref === "audiobooks-only"
                      ? "Currently showing Books Only (music tabs and Spotify import hidden)."
                      : "Currently showing Music & Books (all music tabs and playlists visible)."}
                </p>
              </div>
              <div
                role="radiogroup"
                aria-label="Library Layout"
                className="grid grid-cols-3 gap-1.5 rounded-xl border border-[#2A1619] bg-[#0B0708] p-1"
              >
                {(
                  [
                    { value: "auto", label: "Auto" },
                    { value: "hybrid", label: "Music & Books" },
                    { value: "audiobooks-only", label: "Books Only" },
                  ] as { value: LibraryModePref; label: string }[]
                ).map((opt) => {
                  const active = libraryModePref === opt.value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      onClick={() => setLibraryModePref(opt.value)}
                      className={`min-h-[44px] rounded-lg px-2 text-xs font-bold transition ${
                        active
                          ? "bg-[#B91C1C] text-white shadow-[0_2px_10px_rgba(185,28,28,0.35)]"
                          : "text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
                      }`}
                    >
                      {opt.label}
                    </button>
                  );
                })}
              </div>
            </section>

          <section className="space-y-2.5">
            <h2 className="text-sm font-semibold uppercase tracking-wider text-[#A1A1AA]">
              Indexed Folders ({folders.length})
            </h2>
            {folders.length === 0 ? (
              <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-5 text-sm text-[#A1A1AA]">
                No folders added yet. Pick a music or audiobook folder above.
              </div>
            ) : (
              folders.map((folder) => (
                <div
                  key={folder.id}
                  className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4"
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-sm font-bold text-white">
                      {folder.name}
                    </div>
                    <div className="mt-0.5 truncate text-xs text-[#A1A1AA]">
                      {folder.uriOrPath}
                    </div>
                    <div className="mt-1 text-[11px] text-[#A1A1AA]">
                      Last scanned: {formatRelativeDate(folder.lastScannedAt)}
                    </div>
                  </div>

                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => void toggleFolderKind(folder)}
                      className="flex min-h-[42px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-3 text-xs font-bold text-[#F87171] hover:bg-[#231519]"
                      title="Tap to swap between Music and Audiobook classification"
                    >
                      <ArrowLeftRight size={14} />
                      <span className="uppercase">{folder.kind}</span>
                    </button>

                    <button
                      type="button"
                      onClick={() => void removeFolderById(folder.id)}
                      className="flex h-11 w-11 items-center justify-center rounded-xl border border-[#2A1619] bg-[#161012] text-[#A1A1AA] hover:border-[#EF4444]/60 hover:text-[#F87171]"
                      aria-label={`Remove ${folder.name}`}
                      title="Remove folder"
                    >
                      <Trash2 size={16} />
                    </button>
                  </div>
                </div>
              ))
            )}
          </section>

          {/* Android foreground-service / battery-optimization reliability status;
              refreshed on window focus in `useMarcyStore.init`. */}
          {isAndroid && (
            <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="flex items-start gap-2.5 min-w-0 flex-1">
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
                    <h2 className="text-sm font-bold text-white">
                      Car &amp; Background Reliability
                    </h2>
                    <p className="mt-0.5 text-xs text-[#A1A1AA]">
                      {batteryOptimizationIgnored
                        ? "Unrestricted battery access active for uninterrupted screen-off & Bluetooth car playback."
                        : "Marcy uses Android's foreground media service for screen-off & car playback. If your device still interrupts audio, open Battery Optimization Settings to set Marcy to Unrestricted."}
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
                  className="flex min-h-[44px] items-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white hover:bg-[#991B1B]"
                >
                  <BatteryCharging size={15} />
                  <span>Open Battery Optimization Settings</span>
                </button>
              )}
            </section>
          )}

          {/* Queue swipe gesture toggles persisted to localStorage via `useMarcyStore` */}
          <section className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-4 space-y-3">
            <h2 className="text-sm font-bold text-white">Queue Gestures</h2>
            <div className="flex items-center justify-between gap-3">
              <div className="min-w-0">
                <div className="text-xs font-semibold text-white">
                  Swipe right to queue next
                </div>
                <div className="text-[11px] text-[#A1A1AA]">
                  Stacks songs underneath each other in Up Next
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
                  Swipe right-to-left on a queued song to delete it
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

          <div className="pt-2">
            <button
              type="button"
              onClick={() => setDiagnosticsOpen(true)}
              className="flex min-h-[44px] items-center gap-2 rounded-xl border border-[#2A1619] bg-[#110C0D] px-4 text-xs font-semibold text-[#A1A1AA] hover:bg-[#161012] hover:text-white"
            >
              <Activity size={15} className="text-[#EF4444]" />
              <span>View Audio & Car Control Event Log</span>
            </button>
          </div>
          </div>
        </div>
      )}
    </div>
  );
}
