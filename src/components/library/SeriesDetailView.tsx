/**
 * @file SeriesDetailView.tsx
 * @description Full-screen drill-down for an audiobook series (Stitch Screen 4).
 *
 * Cross-layer connections:
 * - Reads `tracks`, `recentBooks`, `playback.currentTrack.uri`, and actions
 *   (`clearDrilldown`, `playAudiobook`, `openChaptersForTrack`,
 *   `openTrackActionMenu`) from `useMarcyStore`.
 * - Matches `seriesName` case-insensitively across indexed audiobooks via
 *   `groupAudiobooksBySeries`.
 *
 * Critical invariants:
 * - Full wrapping series and book titles (never `line-clamp-2` or `truncate`).
 * - Real `TrackArtwork` on every book row/card; `Book N` / `#N` badges sit
 *   alongside artwork, never replacing it.
 * - Minimum `min-h-[44px]` touch height on back button, primary CTA, and row
 *   actions.
 */
import { useMemo } from "react";
import { ArrowLeft, BookOpen, Play } from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";
import {
  getAudiobookStatus,
  groupAudiobooksBySeries,
} from "../../utils/audiobooks";
import { pluralize } from "../../utils/chapters";
import { formatLongDuration } from "../../utils/format";
import {
  AudiobookCompactRow,
  AudiobookExpandedCard,
  StackedSeriesCover,
  buildProgressMap,
} from "./AudiobookLibraryView";

/** Props for {@link SeriesDetailView}. */
export interface SeriesDetailViewProps {
  /** Case-insensitive series name to match against indexed audiobooks. */
  seriesName: string;
}

/**
 * Full-screen series detail page with sticky `< Series` bar, crimson-to-black
 * hero banner, overall progress bar, primary Resume/Start CTA, and ordered
 * `Book 1`–`Book N` reading list.
 */
export function SeriesDetailView({ seriesName }: SeriesDetailViewProps) {
  const tracks = useMarcyStore((s) => s.tracks);
  const recentBooks = useMarcyStore((s) => s.recentBooks);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );
  const clearDrilldown = useMarcyStore((s) => s.clearDrilldown);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);

  const progressMap = useMemo(
    () => buildProgressMap(recentBooks),
    [recentBooks]
  );

  const seriesGroup = useMemo(() => {
    const audiobooks = tracks.filter((t) => t.mediaType === "audiobook");
    const { series } = groupAudiobooksBySeries(audiobooks, progressMap);
    const target = seriesName.trim().toLowerCase();
    return series.find((g) => g.name.trim().toLowerCase() === target) ?? null;
  }, [tracks, progressMap, seriesName]);

  if (!seriesGroup) {
    return (
      <div className="flex h-full min-h-0 flex-col bg-black">
        <div className="sticky top-0 z-10 flex items-center gap-2 border-b border-[#2A1619] bg-[#1D070B]/90 px-3 py-2 backdrop-blur-md">
          <button
            type="button"
            onClick={clearDrilldown}
            className="flex min-h-[44px] items-center gap-1.5 rounded-full px-3 text-sm font-semibold text-white transition hover:bg-white/10"
          >
            <ArrowLeft size={19} />
            <span>Series</span>
          </button>
        </div>

        <div className="flex flex-1 flex-col items-center justify-center px-6 text-center">
          <BookOpen
            size={36}
            className="mb-3 text-[#F87171]/80"
            aria-hidden="true"
          />
          <h1 className="break-words text-lg font-bold text-white">
            Series not found
          </h1>
          <p className="mt-1 max-w-xs text-xs text-[#A1A1AA]">
            &ldquo;{seriesName}&rdquo; may have been removed or moved to Music.
          </p>
          <button
            type="button"
            onClick={clearDrilldown}
            className="mt-5 min-h-[44px] rounded-full bg-[#B91C1C] px-5 text-xs font-bold text-white transition hover:bg-[#991B1B]"
          >
            Back to Series
          </button>
        </div>
      </div>
    );
  }

  const allCompleted =
    seriesGroup.books.length > 0 &&
    seriesGroup.completedCount === seriesGroup.books.length;

  const statuses = seriesGroup.books.map((book) =>
    getAudiobookStatus(book, progressMap.get(book.id))
  );

  const hasAnyProgress =
    seriesGroup.completedCount > 0 || statuses.includes("in-progress");

  // Highlight the first non-started book after the active/completed position
  // (falling back to the first non-started book when an earlier book was skipped).
  let upNextBookId: number | null = null;
  if (hasAnyProgress && !allCompleted) {
    let lastActiveOrDoneIdx = -1;
    for (let i = 0; i < statuses.length; i += 1) {
      if (statuses[i] !== "not-started") {
        lastActiveOrDoneIdx = i;
      }
    }
    const afterIdx = statuses.findIndex(
      (st, idx) => idx > lastActiveOrDoneIdx && st === "not-started"
    );
    if (afterIdx !== -1) {
      upNextBookId = seriesGroup.books[afterIdx].id;
    } else {
      const anyNotStartedIdx = statuses.findIndex((st) => st === "not-started");
      if (anyNotStartedIdx !== -1) {
        upNextBookId = seriesGroup.books[anyNotStartedIdx].id;
      }
    }
  }

  const ctaBook = allCompleted
    ? seriesGroup.books[0]
    : (seriesGroup.activeBook ?? seriesGroup.books[0]);
  const ctaProgress = ctaBook ? progressMap.get(ctaBook.id) : undefined;
  const ctaStatus = ctaBook
    ? getAudiobookStatus(ctaBook, ctaProgress)
    : "not-started";
  const ctaBookIndex = ctaBook ? seriesGroup.books.indexOf(ctaBook) : 0;
  const ctaBookLabel =
    ctaBook && ctaBook.seriesIndex !== null
      ? String(ctaBook.seriesIndex)
      : String(ctaBookIndex + 1);

  const ctaText = allCompleted
    ? "Listen Again"
    : ctaStatus === "in-progress"
      ? `Continue Book ${ctaBookLabel}`
      : `Start Book ${ctaBookLabel}`;

  const handlePrimaryCta = () => {
    if (!ctaBook) return;
    if (allCompleted) {
      void playAudiobook(ctaBook, 0);
      return;
    }
    void playAudiobook(
      ctaBook,
      ctaStatus === "in-progress" ? ctaProgress?.positionMs : 0
    );
  };

  return (
    <div className="relative min-h-0 flex-1 overflow-y-auto bg-black marcy-scroll">
      {/* Sticky Top Bar */}
      <div className="sticky top-0 z-10 flex items-center gap-2 bg-[#1D070B]/90 px-3 py-2 backdrop-blur-md">
        <button
          type="button"
          onClick={clearDrilldown}
          className="flex min-h-[44px] shrink-0 items-center gap-1.5 rounded-full px-3 text-sm font-semibold text-white transition hover:bg-white/10"
        >
          <ArrowLeft size={19} />
          <span>Series</span>
        </button>
      </div>

      {/* Crimson-to-Black Gradient Hero */}
      <div className="bg-gradient-to-b from-[#2E0B11] via-[#120608] to-black px-5 pt-3 pb-6 md:px-8">
        <div className="flex flex-col items-center gap-5 sm:flex-row sm:items-end">
          <StackedSeriesCover
            artHashes={seriesGroup.artHashes}
            bookCount={seriesGroup.books.length}
            alt={seriesGroup.name}
            className="h-40 w-40 sm:h-48 sm:w-48"
            iconSize={48}
            rounded="2xl"
          />

          <div className="w-full min-w-0 flex-1 text-center sm:text-left">
            <div className="text-xs font-semibold uppercase tracking-wider text-[#F87171]">
              Series
            </div>
            <h1 className="mt-1 break-words text-2xl font-bold leading-tight tracking-tight text-white sm:text-3xl">
              {seriesGroup.name}
            </h1>
            <div className="mt-1.5 break-words text-sm font-medium text-[#A1A1AA]">
              {seriesGroup.author}
            </div>
            <div className="mt-1 text-xs tabular-nums text-[#A1A1AA]">
              {pluralize(seriesGroup.books.length, "book")} ·{" "}
              {formatLongDuration(seriesGroup.totalDurationMs)} total
            </div>

            {hasAnyProgress && (
              <div className="mt-4 space-y-1.5">
                <div className="flex items-center justify-between text-xs tabular-nums">
                  <span
                    className={
                      allCompleted
                        ? "font-semibold text-emerald-300"
                        : "font-semibold text-[#F87171]"
                    }
                  >
                    {allCompleted
                      ? "Series Completed"
                      : `${seriesGroup.completedCount} of ${seriesGroup.books.length} completed`}
                  </span>
                  <span className="text-[#A1A1AA]">
                    {seriesGroup.progressPct}%
                  </span>
                </div>
                <div className="h-2 w-full overflow-hidden rounded-full bg-white/10">
                  <div
                    className={`h-full rounded-full transition-[width] ${
                      allCompleted
                        ? "bg-[#22C55E]"
                        : "bg-gradient-to-r from-[#991B1B] to-[#EF4444]"
                    }`}
                    style={{ width: `${seriesGroup.progressPct}%` }}
                  />
                </div>
              </div>
            )}
          </div>
        </div>

        <button
          type="button"
          disabled={!ctaBook}
          onClick={handlePrimaryCta}
          className="mt-5 flex min-h-[48px] w-full items-center justify-center gap-2 rounded-full bg-[#B91C1C] px-6 text-sm font-bold text-white shadow-[0_6px_22px_rgba(185,28,28,0.5)] transition hover:bg-[#991B1B] active:scale-[0.99] disabled:opacity-40"
        >
          <Play size={18} className="fill-white" />
          <span>{ctaText}</span>
        </button>
      </div>

      {/* Ordered Reading List */}
      <section className="px-4 pt-2 pb-24 md:px-8 md:pb-8">
        <h2 className="mb-3 px-1 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
          Reading Order
        </h2>
        <div className="space-y-2.5">
          {seriesGroup.books.map((book, idx) => {
            const progress = progressMap.get(book.id);
            const status = statuses[idx];
            const isCurrent = currentUri === book.uri;
            const isUpNext = book.id === upNextBookId;
            const bookBadge =
              book.seriesIndex !== null
                ? `Book ${book.seriesIndex}`
                : `Book ${idx + 1}`;

            if (status === "in-progress") {
              return (
                <AudiobookExpandedCard
                  key={book.id}
                  book={book}
                  progress={progress}
                  status={status}
                  isCurrent={isCurrent}
                  badgeOverride={bookBadge}
                  showAuthor={false}
                  showStatusPill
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
                isUpNext={isUpNext}
                badgeOverride={bookBadge}
                showAuthor={false}
                onPlay={(b, pos) => void playAudiobook(b, pos)}
                onOpenChapters={openChaptersForTrack}
                onOpenMenu={openTrackActionMenu}
              />
            );
          })}
        </div>
      </section>
    </div>
  );
}
