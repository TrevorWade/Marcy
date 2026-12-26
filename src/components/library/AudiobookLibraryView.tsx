/**
 * @file AudiobookLibraryView.tsx
 * @description Upgraded audiobook library browser with `All Books`, `Series`,
 * and `Authors` underlined sub-tabs (Stitch Screens 2, 3, and 5).
 *
 * Also exports the shared audiobook row/card and stacked series cover
 * primitives reused by `SeriesDetailView` and `AudiobookAuthorView` so badges,
 * cover art, wrapping titles, status pills, and touch targets stay consistent.
 *
 * Cross-layer connections:
 * - Reads `tracks`, `recentBooks`, `audiobookSubTab`, `playback.currentTrack.uri`,
 *   and actions (`setAudiobookSubTab`, `openSeries`, `openAudiobookAuthor`,
 *   `playAudiobook`, `openChaptersForTrack`, `openTrackActionMenu`,
 *   `setLibraryTab`) from `useMarcyStore`.
 * - Delegates grouping, sorting, and completion status derivation to pure
 *   helpers in `src/utils/audiobooks.ts`.
 *
 * Critical invariants:
 * - Full wrapping audiobook and series titles — never `line-clamp-2` or
 *   `truncate` on titles.
 * - Real `TrackArtwork` (or `PlaylistCoverGrid` mosaic for multi-art series)
 *   on every card/row; `#N` series badges appear alongside artwork, never
 *   replacing it.
 * - Every interactive control maintains at least `min-h-[44px]` touch height.
 */
import { useMemo, useState } from "react";
import {
  BookOpen,
  CheckCircle2,
  ChevronRight,
  FolderOpen,
  MoreHorizontal,
  Play,
  Search as FilterIcon,
  X,
} from "lucide-react";
import type {
  AudiobookProgress,
  RecentAudiobook,
  TrackRecord,
} from "../../api/library";
import { useMarcyStore } from "../../store/useMarcyStore";
import {
  type AudiobookSeriesGroup,
  type AudiobookSortMode,
  type AudiobookStatus,
  type AudiobookSubTab,
  compareAudiobooksSeriesOrder,
  getAudiobookStatus,
  groupAudiobooksByAuthor,
  groupAudiobooksBySeries,
} from "../../utils/audiobooks";
import { formatChapterNum, pluralize } from "../../utils/chapters";
import { formatLongDuration, formatSpeed } from "../../utils/format";
import { PlaylistCoverGrid } from "../common/PlaylistCoverGrid";
import { TrackArtwork } from "../common/TrackArtwork";

const SUB_TABS: { id: AudiobookSubTab; label: string }[] = [
  { id: "all", label: "All Books" },
  { id: "series", label: "Series" },
  { id: "authors", label: "Authors" },
];

/** Builds an O(1) lookup map from track ID to saved audiobook progress. */
export function buildProgressMap(
  recentBooks: RecentAudiobook[]
): Map<number, AudiobookProgress> {
  const map = new Map<number, AudiobookProgress>();
  for (const item of recentBooks) {
    map.set(item.track.id, item.progress);
  }
  return map;
}

/** Computes a clamped 0..100 integer completion percentage for a book. */
export function computeBookProgressPct(
  book: TrackRecord,
  progress: AudiobookProgress | undefined
): number {
  if (!progress || progress.positionMs <= 0 || book.durationMs <= 0) return 0;
  return Math.min(
    100,
    Math.max(0, Math.round((progress.positionMs / book.durationMs) * 100))
  );
}

/** Formats a nullable `seriesIndex` as `#N` (preserving decimals like `#2.5`). */
export function formatBookIndexBadge(seriesIndex: number | null): string | null {
  if (seriesIndex === null || !Number.isFinite(seriesIndex)) return null;
  return `#${seriesIndex}`;
}

/** Computes the status summary label for a series shelf card. */
export function getSeriesStatusSummary(
  group: AudiobookSeriesGroup,
  progressMap: Map<number, AudiobookProgress>
): { label: string; isCompleted: boolean } {
  if (group.books.length > 0 && group.completedCount === group.books.length) {
    return { label: "Completed", isCompleted: true };
  }
  if (group.activeBook) {
    const activeProg = progressMap.get(group.activeBook.id);
    const activeStatus = getAudiobookStatus(group.activeBook, activeProg);
    const bookLabel =
      group.activeBook.seriesIndex !== null
        ? String(group.activeBook.seriesIndex)
        : String(group.books.indexOf(group.activeBook) + 1);
    if (activeStatus === "in-progress") {
      const pct = computeBookProgressPct(group.activeBook, activeProg);
      return { label: `On Book ${bookLabel} (${pct}%)`, isCompleted: false };
    }
    if (group.completedCount > 0) {
      return {
        label: `On Book ${bookLabel} (${group.progressPct}%)`,
        isCompleted: false,
      };
    }
  }
  return { label: "Not started", isCompleted: false };
}

/**
 * Stacked cover art frame for series cards and the series detail hero.
 * Uses offset wine/border layers behind `PlaylistCoverGrid` (when 2+ unique
 * covers exist) or `TrackArtwork` (for 0–1 covers so empty art shows BookOpen).
 */
export function StackedSeriesCover({
  artHashes,
  bookCount,
  alt,
  className = "h-20 w-20",
  iconSize = 26,
  rounded = "xl",
}: {
  artHashes: string[];
  bookCount: number;
  alt: string;
  className?: string;
  iconSize?: number;
  rounded?: "lg" | "xl" | "2xl";
}) {
  const showLayers = bookCount >= 2 || artHashes.length >= 2;
  const roundCls =
    rounded === "2xl"
      ? "rounded-2xl"
      : rounded === "lg"
        ? "rounded-lg"
        : "rounded-xl";

  return (
    <div className={`relative shrink-0 ${className} ${showLayers ? "pr-2 pt-2" : ""}`}>
      {showLayers && (
        <>
          <div
            aria-hidden="true"
            className={`absolute top-0 right-0 bottom-2 left-2 border border-[#2A1619] bg-[#140E10] ${roundCls}`}
          />
          <div
            aria-hidden="true"
            className={`absolute top-1 right-1 bottom-1 left-1 border border-[#3B1B20] bg-[#221215] ${roundCls}`}
          />
        </>
      )}
      <div className="relative h-full w-full">
        {artHashes.length >= 2 ? (
          <PlaylistCoverGrid
            artHashes={artHashes}
            alt={alt}
            className="h-full w-full border border-[#2A1619]"
            iconSize={iconSize}
            rounded={rounded}
          />
        ) : (
          <TrackArtwork
            artHash={artHashes[0] ?? null}
            mediaType="audiobook"
            alt={alt}
            className="h-full w-full"
            iconSize={iconSize}
            rounded={rounded}
          />
        )}
      </div>
    </div>
  );
}

/** Shared status pill rendering for audiobook rows and cards. */
function AudiobookStatusPill({
  status,
  pct,
  isUpNext = false,
}: {
  status: AudiobookStatus;
  pct: number;
  isUpNext?: boolean;
}) {
  if (status === "completed") {
    return (
      <span className="inline-flex items-center gap-1 rounded-full border border-emerald-500/30 bg-emerald-500/15 px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide text-emerald-300">
        <CheckCircle2 size={11} className="text-[#22C55E]" />
        <span>Completed</span>
      </span>
    );
  }
  if (status === "in-progress") {
    return (
      <span className="inline-flex items-center rounded-full border border-[#991B1B]/60 bg-[#221215] px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide tabular-nums text-[#F87171]">
        In Progress · {pct}%
      </span>
    );
  }
  if (isUpNext) {
    return (
      <span className="inline-flex items-center rounded-full border border-[#991B1B]/50 bg-[#221215] px-2 py-0.5 text-[10px] font-bold uppercase tracking-wide text-[#F87171]">
        Up Next
      </span>
    );
  }
  return null;
}

/**
 * Expanded audiobook card used for in-progress books (Screen 2 & Screen 4).
 * Displays `#N` badge alongside real artwork, unwrapped title, chapter / % /
 * duration / speed line, progress bar, and Resume / Chapters / `•••` actions.
 */
export function AudiobookExpandedCard({
  book,
  progress,
  status,
  isCurrent,
  badgeOverride,
  showAuthor = true,
  showSeriesLabel = false,
  showStatusPill = false,
  onPlay,
  onOpenChapters,
  onOpenMenu,
}: {
  book: TrackRecord;
  progress: AudiobookProgress | undefined;
  status: AudiobookStatus;
  isCurrent: boolean;
  badgeOverride?: string | null;
  showAuthor?: boolean;
  showSeriesLabel?: boolean;
  showStatusPill?: boolean;
  onPlay: (book: TrackRecord, startPosMs?: number) => void;
  onOpenChapters: (book: TrackRecord) => void;
  onOpenMenu: (book: TrackRecord) => void;
}) {
  const pct = computeBookProgressPct(book, progress);
  const badge =
    badgeOverride !== undefined
      ? badgeOverride
      : formatBookIndexBadge(book.seriesIndex);
  const speedText = progress ? formatSpeed(progress.playbackSpeed) : null;
  const chapterLabel = progress
    ? `Ch. ${formatChapterNum(progress.chapterIndex)}`
    : null;
  const subtitleText = book.subtitle?.trim() || null;
  const seriesText = showSeriesLabel ? book.series?.trim() || null : null;

  return (
    <div
      className={`rounded-2xl border p-4 transition ${
        isCurrent
          ? "border-[#991B1B]/80 bg-[#161012]"
          : "border-[#2A1619] bg-[#110C0D] hover:bg-[#161012]"
      }`}
    >
      <div className="flex items-start gap-3.5">
        <TrackArtwork
          artHash={book.artHash}
          mediaType="audiobook"
          alt={book.title}
          className="h-20 w-20"
          iconSize={28}
          rounded="xl"
          isPlaying={isCurrent}
        />

        <div className="min-w-0 flex-1">
          {(badge || showStatusPill || seriesText) && (
            <div className="mb-1 flex flex-wrap items-center gap-1.5">
              {badge && (
                <span className="inline-flex items-center rounded-md border border-[#991B1B]/50 bg-[#221215] px-1.5 py-0.5 text-[10px] font-bold tabular-nums text-[#F87171]">
                  {badge}
                </span>
              )}
              {showStatusPill && (
                <AudiobookStatusPill status={status} pct={pct} />
              )}
              {seriesText && (
                <span className="text-[11px] font-medium text-[#A1A1AA]">
                  {seriesText}
                </span>
              )}
            </div>
          )}

          <div className="break-words text-base font-bold leading-snug text-white">
            {book.title}
          </div>

          {subtitleText && (
            <div className="mt-0.5 break-words text-xs leading-snug text-[#A1A1AA]">
              {subtitleText}
            </div>
          )}

          {showAuthor && (
            <div className="mt-0.5 break-words text-xs text-[#A1A1AA]">
              {book.artist || "Unknown Author"}
            </div>
          )}

          <div className="mt-1.5 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs tabular-nums text-[#A1A1AA]">
            {status === "in-progress" ? (
              <>
                {!showStatusPill && (
                  <>
                    <span>In Progress</span>
                    <span aria-hidden="true">·</span>
                  </>
                )}
                {chapterLabel && (
                  <>
                    <span>{chapterLabel}</span>
                    <span aria-hidden="true">·</span>
                  </>
                )}
                {!showStatusPill && (
                  <>
                    <span>{pct}%</span>
                    <span aria-hidden="true">·</span>
                  </>
                )}
                <span>{formatLongDuration(book.durationMs)}</span>
                {speedText && (
                  <>
                    <span aria-hidden="true">·</span>
                    <span className="rounded border border-[#991B1B]/40 bg-[#221215] px-1.5 py-0.5 font-semibold text-[#F87171]">
                      {speedText}
                    </span>
                  </>
                )}
              </>
            ) : (
              <>
                <span>{pluralize(book.chapterCount, "chapter")}</span>
                <span aria-hidden="true">·</span>
                <span>{formatLongDuration(book.durationMs)}</span>
              </>
            )}
          </div>
        </div>
      </div>

      {progress && (
        <div className="mt-3">
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/10">
            <div
              className={`h-full rounded-full transition-[width] ${
                status === "completed"
                  ? "bg-[#22C55E]"
                  : "bg-gradient-to-r from-[#991B1B] to-[#EF4444]"
              }`}
              style={{ width: `${status === "completed" ? 100 : pct}%` }}
            />
          </div>
        </div>
      )}

      <div className="mt-3.5 flex items-center gap-2">
        <button
          type="button"
          onClick={() => onPlay(book, progress?.positionMs)}
          className="flex min-h-[44px] flex-1 items-center justify-center gap-2 rounded-xl bg-[#B91C1C] px-4 text-xs font-bold text-white shadow-[0_4px_16px_rgba(185,28,28,0.35)] transition hover:bg-[#991B1B]"
        >
          <Play size={15} className="fill-white" />
          <span>{status === "in-progress" ? "Resume" : "Listen"}</span>
        </button>

        <button
          type="button"
          onClick={() => onOpenChapters(book)}
          className="flex min-h-[44px] items-center gap-1.5 rounded-xl border border-[#2A1619] bg-[#161012] px-3.5 text-xs font-semibold text-white transition hover:bg-[#221215]"
        >
          <BookOpen size={15} className="text-[#F87171]" />
          <span>Chapters</span>
        </button>

        <button
          type="button"
          onClick={() => onOpenMenu(book)}
          className="flex h-[44px] w-[44px] shrink-0 items-center justify-center rounded-xl border border-[#2A1619] bg-[#161012] text-[#A1A1AA] transition hover:bg-[#221215] hover:text-white"
          aria-label={`More options for ${book.title}`}
          title="More options"
        >
          <MoreHorizontal size={18} />
        </button>
      </div>
    </div>
  );
}

/**
 * Compact scannable row used for unstarted and completed audiobooks across
 * `All Books`, `Series`, `SeriesDetailView`, and `AudiobookAuthorView`.
 */
export function AudiobookCompactRow({
  book,
  progress,
  status,
  isCurrent,
  isUpNext = false,
  badgeOverride,
  showAuthor = false,
  showSeriesLabel = false,
  onPlay,
  onOpenChapters,
  onOpenMenu,
}: {
  book: TrackRecord;
  progress: AudiobookProgress | undefined;
  status: AudiobookStatus;
  isCurrent: boolean;
  isUpNext?: boolean;
  badgeOverride?: string | null;
  showAuthor?: boolean;
  showSeriesLabel?: boolean;
  onPlay: (book: TrackRecord, startPosMs?: number) => void;
  onOpenChapters: (book: TrackRecord) => void;
  onOpenMenu: (book: TrackRecord) => void;
}) {
  const pct = computeBookProgressPct(book, progress);
  const badge =
    badgeOverride !== undefined
      ? badgeOverride
      : formatBookIndexBadge(book.seriesIndex);
  const subtitleText = book.subtitle?.trim() || null;
  const seriesText = showSeriesLabel ? book.series?.trim() || null : null;

  return (
    <div
      className={`flex items-start gap-3 rounded-2xl border px-3 py-2.5 transition ${
        isCurrent
          ? "border-[#991B1B]/80 bg-[#161012]"
          : "border-[#2A1619]/70 bg-[#110C0D] hover:bg-[#161012]"
      }`}
    >
      <button
        type="button"
        onClick={() => onPlay(book, status === "completed" ? 0 : progress?.positionMs)}
        className="flex min-w-0 flex-1 items-start gap-3 text-left"
      >
        <TrackArtwork
          artHash={book.artHash}
          mediaType="audiobook"
          alt={book.title}
          className="h-14 w-14"
          iconSize={22}
          rounded="lg"
          isPlaying={isCurrent}
        />

        <div className="min-w-0 flex-1">
          {(badge || status === "completed" || isUpNext || seriesText) && (
            <div className="mb-1 flex flex-wrap items-center gap-1.5">
              {badge && (
                <span className="inline-flex items-center rounded-md border border-[#2A1619] bg-[#161012] px-1.5 py-0.5 text-[10px] font-bold tabular-nums text-[#F87171]">
                  {badge}
                </span>
              )}
              <AudiobookStatusPill
                status={status}
                pct={pct}
                isUpNext={isUpNext}
              />
              {seriesText && (
                <span className="text-[11px] font-medium text-[#A1A1AA]">
                  {seriesText}
                </span>
              )}
            </div>
          )}

          <div
            className={`break-words text-sm font-bold leading-snug ${
              isCurrent ? "text-[#F87171]" : "text-white"
            }`}
          >
            {book.title}
          </div>

          {subtitleText && (
            <div className="mt-0.5 break-words text-xs leading-snug text-[#A1A1AA]">
              {subtitleText}
            </div>
          )}

          <div className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs tabular-nums text-[#A1A1AA]">
            {showAuthor && (
              <>
                <span className="break-words">
                  {book.artist || "Unknown Author"}
                </span>
                <span aria-hidden="true">·</span>
              </>
            )}
            <span>{pluralize(book.chapterCount, "chapter")}</span>
            <span aria-hidden="true">·</span>
            <span>{formatLongDuration(book.durationMs)}</span>
          </div>
        </div>
      </button>

      <div className="flex shrink-0 items-center gap-0.5 self-center">
        <button
          type="button"
          onClick={() => onOpenChapters(book)}
          className="flex h-11 w-11 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-[#221215] hover:text-white"
          aria-label={`Chapters for ${book.title}`}
          title="Chapters"
        >
          <BookOpen size={17} />
        </button>

        <button
          type="button"
          onClick={() => onOpenMenu(book)}
          className="flex h-11 w-11 items-center justify-center rounded-full text-[#A1A1AA] transition hover:bg-[#221215] hover:text-white"
          aria-label={`More options for ${book.title}`}
          title="More options"
        >
          <MoreHorizontal size={17} />
        </button>

        <button
          type="button"
          onClick={() =>
            onPlay(book, status === "completed" ? 0 : progress?.positionMs)
          }
          className={`flex h-11 w-11 items-center justify-center rounded-full transition active:scale-95 ${
            status === "completed"
              ? "border border-emerald-500/30 bg-emerald-500/15 text-emerald-300 hover:bg-emerald-500/25"
              : "bg-[#B91C1C] text-white shadow-[0_4px_14px_rgba(185,28,28,0.4)] hover:bg-[#991B1B]"
          }`}
          aria-label={`Play ${book.title}`}
          title={status === "completed" ? "Listen again" : "Play"}
        >
          <Play size={16} className="ml-0.5 fill-current" />
        </button>
      </div>
    </div>
  );
}

/**
 * Reusable series shelf card with stacked cover visual, wrapping title,
 * author, total duration, progress bar, and reading status label.
 */
export function SeriesShelfCard({
  group,
  progressMap,
  onOpenSeries,
}: {
  group: AudiobookSeriesGroup;
  progressMap: Map<number, AudiobookProgress>;
  onOpenSeries: (name: string) => void;
}) {
  const statusInfo = getSeriesStatusSummary(group, progressMap);

  return (
    <button
      type="button"
      onClick={() => onOpenSeries(group.name)}
      className="flex min-h-[44px] w-full items-center gap-4 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3.5 text-left transition hover:bg-[#161012]"
    >
      <StackedSeriesCover
        artHashes={group.artHashes}
        bookCount={group.books.length}
        alt={group.name}
        className="h-20 w-20"
        iconSize={28}
        rounded="xl"
      />

      <div className="min-w-0 flex-1">
        <div className="break-words text-base font-bold leading-snug text-white">
          {group.name}
        </div>
        <div className="mt-0.5 break-words text-xs text-[#A1A1AA]">
          {group.author}
        </div>
        <div className="mt-1 text-xs tabular-nums text-[#A1A1AA]">
          {pluralize(group.books.length, "book")} ·{" "}
          {formatLongDuration(group.totalDurationMs)} total
        </div>

        <div className="mt-2.5 flex items-center gap-2.5">
          <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-white/10">
            <div
              className={`h-full rounded-full ${
                statusInfo.isCompleted
                  ? "bg-[#22C55E]"
                  : "bg-gradient-to-r from-[#991B1B] to-[#EF4444]"
              }`}
              style={{ width: `${group.progressPct}%` }}
            />
          </div>
          <span
            className={`shrink-0 text-[11px] font-semibold tabular-nums ${
              statusInfo.isCompleted
                ? "text-emerald-300"
                : group.progressPct > 0
                  ? "text-[#F87171]"
                  : "text-[#A1A1AA]"
            }`}
          >
            {statusInfo.label}
          </span>
        </div>
      </div>

      <ChevronRight size={18} className="shrink-0 text-[#A1A1AA]" />
    </button>
  );
}

/**
 * Clickable series section header rendered above grouped books in `All Books`.
 */
function SeriesSectionHeader({
  name,
  author,
  bookCount,
  onOpenSeries,
}: {
  name: string;
  author: string;
  bookCount: number;
  onOpenSeries: (name: string) => void;
}) {
  return (
    <button
      type="button"
      onClick={() => onOpenSeries(name)}
      className="flex min-h-[44px] w-full items-center justify-between gap-2 rounded-xl px-1.5 py-2 text-left transition hover:bg-[#140E10]"
    >
      <div className="min-w-0 flex-1 break-words text-xs font-bold uppercase tracking-wider text-[#F87171]">
        <span className="text-white">{name}</span>
        <span className="mx-1.5 text-[#A1A1AA]">·</span>
        <span className="font-semibold normal-case tracking-normal text-[#A1A1AA]">
          {author}
        </span>
        <span className="mx-1.5 text-[#A1A1AA]">·</span>
        <span className="font-semibold normal-case tracking-normal tabular-nums text-[#A1A1AA]">
          {pluralize(bookCount, "book")}
        </span>
      </div>
      <ChevronRight size={16} className="shrink-0 text-[#A1A1AA]" />
    </button>
  );
}

/**
 * Shared audiobook library view rendered inside `LibraryPage` for both
 * audiobook-only mode (Screen 2 & 3) and the hybrid `Audiobooks` chip (Screen 5).
 */
export function AudiobookLibraryView() {
  const tracks = useMarcyStore((s) => s.tracks);
  const recentBooks = useMarcyStore((s) => s.recentBooks);
  const audiobookSubTab = useMarcyStore((s) => s.audiobookSubTab);
  const setAudiobookSubTab = useMarcyStore((s) => s.setAudiobookSubTab);
  const openSeries = useMarcyStore((s) => s.openSeries);
  const openAudiobookAuthor = useMarcyStore((s) => s.openAudiobookAuthor);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);
  const setLibraryTab = useMarcyStore((s) => s.setLibraryTab);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );

  const [filterQuery, setFilterQuery] = useState("");
  const [sortMode, setSortMode] = useState<AudiobookSortMode>("series");

  const audiobooks = useMemo(
    () => tracks.filter((t) => t.mediaType === "audiobook"),
    [tracks]
  );

  const progressMap = useMemo(
    () => buildProgressMap(recentBooks),
    [recentBooks]
  );

  const filteredAudiobooks = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    const list = q
      ? audiobooks.filter(
          (b) =>
            b.title.toLowerCase().includes(q) ||
            (b.subtitle?.toLowerCase().includes(q) ?? false) ||
            (b.series?.toLowerCase().includes(q) ?? false) ||
            b.artist.toLowerCase().includes(q) ||
            b.albumArtist.toLowerCase().includes(q)
        )
      : [...audiobooks];

    switch (sortMode) {
      case "series":
        list.sort(compareAudiobooksSeriesOrder);
        break;
      case "artist":
        list.sort((a, b) => {
          const aa = (a.artist || a.albumArtist || "").trim();
          const ab = (b.artist || b.albumArtist || "").trim();
          const cmp = aa.localeCompare(ab, undefined, { sensitivity: "base" });
          if (cmp !== 0) return cmp;
          return compareAudiobooksSeriesOrder(a, b);
        });
        break;
      case "title":
        list.sort((a, b) =>
          a.title.localeCompare(b.title, undefined, { sensitivity: "base" })
        );
        break;
      case "recent":
        list.sort((a, b) => b.mtime - a.mtime || b.id - a.id);
        break;
      case "duration":
        list.sort(
          (a, b) =>
            b.durationMs - a.durationMs ||
            a.title.localeCompare(b.title, undefined, { sensitivity: "base" })
        );
        break;
    }
    return list;
  }, [audiobooks, filterQuery, sortMode]);

  const allSeriesGroups = useMemo(
    () => groupAudiobooksBySeries(audiobooks, progressMap),
    [audiobooks, progressMap]
  );

  const filteredSeriesGroups = useMemo(
    () => groupAudiobooksBySeries(filteredAudiobooks, progressMap),
    [filteredAudiobooks, progressMap]
  );

  const authorGroups = useMemo(
    () => groupAudiobooksByAuthor(audiobooks),
    [audiobooks]
  );

  const filteredAuthorGroups = useMemo(
    () => groupAudiobooksByAuthor(filteredAudiobooks),
    [filteredAudiobooks]
  );

  const renderBookItem = (
    book: TrackRecord,
    opts?: { showAuthor?: boolean; showSeriesLabel?: boolean }
  ) => {
    const progress = progressMap.get(book.id);
    const status = getAudiobookStatus(book, progress);
    const isCurrent = currentUri === book.uri;

    if (status === "in-progress") {
      return (
        <AudiobookExpandedCard
          key={book.id}
          book={book}
          progress={progress}
          status={status}
          isCurrent={isCurrent}
          showAuthor={opts?.showAuthor ?? false}
          showSeriesLabel={opts?.showSeriesLabel ?? false}
          onPlay={(b, pos) => void playAudiobook(b, pos)}
          onOpenChapters={openChaptersForTrack}
          onOpenMenu={openTrackActionMenu}
        />
      );
    }

    return (
      <AudiobookCompactRow
        key={book.id}
        book={book}
        progress={progress}
        status={status}
        isCurrent={isCurrent}
        showAuthor={opts?.showAuthor ?? false}
        showSeriesLabel={opts?.showSeriesLabel ?? false}
        onPlay={(b, pos) => void playAudiobook(b, pos)}
        onOpenChapters={openChaptersForTrack}
        onOpenMenu={openTrackActionMenu}
      />
    );
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Underlined Sub-Tab Bar */}
      <div
        role="tablist"
        aria-label="Audiobook library views"
        className="flex shrink-0 border-b border-[#2A1619] bg-black px-4 md:px-8"
      >
        {SUB_TABS.map((tab) => {
          const active = audiobookSubTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => setAudiobookSubTab(tab.id)}
              className={`min-h-[44px] flex-1 border-b-2 px-3 text-sm font-bold transition sm:flex-none sm:px-5 ${
                active
                  ? "border-[#EF4444] text-white"
                  : "border-transparent text-[#A1A1AA] hover:text-white"
              }`}
            >
              {tab.label}
            </button>
          );
        })}
      </div>

      {/* Sub-Tab Content */}
      <div className="flex-1 overflow-y-auto px-4 pt-4 pb-24 md:px-8 md:pb-8 marcy-scroll space-y-5">
        {audiobooks.length === 0 ? (
          <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center">
            <BookOpen
              size={30}
              className="mx-auto mb-2.5 text-[#F87171]/80"
              aria-hidden="true"
            />
            <div className="text-base font-bold text-white">
              No audiobooks yet
            </div>
            <p className="mt-1 text-xs text-[#A1A1AA]">
              Add an Audiobook folder to scan `.m4b`, `.m4a`, or `.mp3` books
              and chapters.
            </p>
            <button
              type="button"
              onClick={() => setLibraryTab("folders")}
              className="mt-4 inline-flex min-h-[44px] items-center gap-2 rounded-full bg-[#B91C1C] px-5 text-xs font-bold text-white shadow-[0_4px_16px_rgba(185,28,28,0.4)] transition hover:bg-[#991B1B]"
            >
              <FolderOpen size={15} />
              <span>Open Folders</span>
            </button>
          </div>
        ) : audiobookSubTab === "all" ? (
          /* All Books (Stitch Screen 2) */
          <div className="space-y-4">
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[160px] flex-1 sm:max-w-sm">
                <FilterIcon
                  size={15}
                  className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-[#A1A1AA]"
                />
                <input
                  type="text"
                  value={filterQuery}
                  onChange={(e) => setFilterQuery(e.target.value)}
                  placeholder="Filter audiobooks..."
                  aria-label="Filter audiobooks"
                  className="min-h-[44px] w-full rounded-full border border-[#2A1619] bg-[#110C0D] pl-10 pr-10 text-xs text-white placeholder-[#A1A1AA] outline-none focus:border-[#EF4444]"
                />
                {filterQuery && (
                  <button
                    type="button"
                    onClick={() => setFilterQuery("")}
                    aria-label="Clear filter"
                    className="absolute right-0 top-1/2 flex h-11 w-11 -translate-y-1/2 items-center justify-center rounded-full text-[#A1A1AA] hover:text-white"
                  >
                    <X size={15} />
                  </button>
                )}
              </div>

              <select
                value={sortMode}
                onChange={(e) => setSortMode(e.target.value as AudiobookSortMode)}
                aria-label="Sort audiobooks"
                className="min-h-[44px] rounded-full border border-[#2A1619] bg-[#110C0D] px-3.5 text-xs font-semibold text-white outline-none focus:border-[#EF4444]"
              >
                <option value="series">Series Order</option>
                <option value="artist">Author</option>
                <option value="title">Title A–Z</option>
                <option value="recent">Recently Added</option>
                <option value="duration">Duration</option>
              </select>
            </div>

            {filteredAudiobooks.length === 0 ? (
              <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-6 text-center">
                <div className="text-sm font-semibold text-white">
                  No audiobooks match &ldquo;{filterQuery.trim()}&rdquo;.
                </div>
                <button
                  type="button"
                  onClick={() => setFilterQuery("")}
                  className="mt-3 min-h-[44px] rounded-full border border-[#2A1619] bg-[#161012] px-4 text-xs font-semibold text-white hover:bg-[#221215]"
                >
                  Clear filter
                </button>
              </div>
            ) : sortMode === "series" ? (
              <div className="space-y-6">
                {filteredSeriesGroups.series.map((group) => (
                  <section key={group.name} className="space-y-2.5">
                    <SeriesSectionHeader
                      name={group.name}
                      author={group.author}
                      bookCount={group.books.length}
                      onOpenSeries={openSeries}
                    />
                    <div className="space-y-2.5">
                      {group.books.map((book) =>
                        renderBookItem(book, {
                          showAuthor: false,
                          showSeriesLabel: false,
                        })
                      )}
                    </div>
                  </section>
                ))}

                {filteredSeriesGroups.standalone.length > 0 && (
                  <section className="space-y-2.5">
                    <h2 className="px-1.5 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
                      Standalone Books
                    </h2>
                    <div className="space-y-2.5">
                      {filteredSeriesGroups.standalone.map((book) =>
                        renderBookItem(book, {
                          showAuthor: true,
                          showSeriesLabel: false,
                        })
                      )}
                    </div>
                  </section>
                )}
              </div>
            ) : sortMode === "artist" ? (
              <div className="space-y-6">
                {filteredAuthorGroups.map((authorGroup) => {
                  const grouped = groupAudiobooksBySeries(
                    authorGroup.books,
                    progressMap
                  );
                  return (
                    <section key={authorGroup.name} className="space-y-3">
                      <button
                        type="button"
                        onClick={() => openAudiobookAuthor(authorGroup.name)}
                        className="flex min-h-[44px] w-full items-center justify-between gap-2 border-b border-[#2A1619] px-1 pb-2 text-left transition hover:text-[#F87171]"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="break-words text-sm font-bold text-white">
                            {authorGroup.name}
                          </div>
                          <div className="text-[11px] tabular-nums text-[#A1A1AA]">
                            {pluralize(authorGroup.books.length, "book")} ·{" "}
                            {formatLongDuration(authorGroup.totalDurationMs)}
                          </div>
                        </div>
                        <ChevronRight size={16} className="shrink-0 text-[#A1A1AA]" />
                      </button>

                      {grouped.series.map((s) => (
                        <div key={`${authorGroup.name}-${s.name}`} className="space-y-2">
                          <SeriesSectionHeader
                            name={s.name}
                            author={s.author}
                            bookCount={s.books.length}
                            onOpenSeries={openSeries}
                          />
                          <div className="space-y-2.5">
                            {s.books.map((book) =>
                              renderBookItem(book, {
                                showAuthor: false,
                                showSeriesLabel: false,
                              })
                            )}
                          </div>
                        </div>
                      ))}

                      {grouped.standalone.length > 0 && (
                        <div className="space-y-2.5">
                          {grouped.series.length > 0 && (
                            <h3 className="px-1.5 text-[11px] font-bold uppercase tracking-wider text-[#A1A1AA]">
                              Standalone Books
                            </h3>
                          )}
                          {grouped.standalone.map((book) =>
                            renderBookItem(book, {
                              showAuthor: false,
                              showSeriesLabel: false,
                            })
                          )}
                        </div>
                      )}
                    </section>
                  );
                })}
              </div>
            ) : (
              <div className="space-y-2.5">
                {filteredAudiobooks.map((book) =>
                  renderBookItem(book, {
                    showAuthor: true,
                    showSeriesLabel: true,
                  })
                )}
              </div>
            )}
          </div>
        ) : audiobookSubTab === "series" ? (
          /* Series Shelf (Stitch Screen 3) */
          <div className="space-y-6">
            {allSeriesGroups.series.length > 0 ? (
              <section className="space-y-3">
                <div className="grid gap-3 md:grid-cols-2">
                  {allSeriesGroups.series.map((group) => (
                    <SeriesShelfCard
                      key={group.name}
                      group={group}
                      progressMap={progressMap}
                      onOpenSeries={openSeries}
                    />
                  ))}
                </div>
              </section>
            ) : (
              <div className="rounded-2xl border border-[#2A1619] bg-[#110C0D] p-5 text-sm text-[#A1A1AA]">
                No multi-book series tagged yet.
              </div>
            )}

            {allSeriesGroups.standalone.length > 0 && (
              <section className="space-y-2.5">
                <h2 className="px-1 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
                  Standalone Books
                </h2>
                <div className="space-y-2.5">
                  {allSeriesGroups.standalone.map((book) =>
                    renderBookItem(book, {
                      showAuthor: true,
                      showSeriesLabel: false,
                    })
                  )}
                </div>
              </section>
            )}
          </div>
        ) : (
          /* Authors Sub-Tab */
          <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
            {authorGroups.map((author) => (
              <button
                key={author.name}
                type="button"
                onClick={() => openAudiobookAuthor(author.name)}
                className="flex min-h-[44px] w-full items-center gap-3.5 rounded-2xl border border-[#2A1619] bg-[#110C0D] p-3.5 text-left transition hover:bg-[#161012]"
              >
                <TrackArtwork
                  artHash={author.artHash}
                  mediaType="audiobook"
                  alt={author.name}
                  className="h-16 w-16"
                  iconSize={24}
                  rounded="full"
                />
                <div className="min-w-0 flex-1">
                  <div className="break-words text-base font-bold leading-snug text-white">
                    {author.name}
                  </div>
                  <div className="mt-1 text-xs tabular-nums text-[#A1A1AA]">
                    {author.seriesNames.length > 0
                      ? `${pluralize(author.seriesNames.length, "series", "series")} · `
                      : ""}
                    {pluralize(author.books.length, "book")} ·{" "}
                    {formatLongDuration(author.totalDurationMs)}
                  </div>
                </div>
                <ChevronRight size={18} className="shrink-0 text-[#A1A1AA]" />
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
