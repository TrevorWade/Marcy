/**
 * @file AudiobookAuthorView.tsx
 * @description Full-screen drill-down for an audiobook author showing their
 * series shelf and standalone books in reading order.
 *
 * Cross-layer connections:
 * - Reads `tracks`, `recentBooks`, `playback.currentTrack.uri`, and actions
 *   (`clearDrilldown`, `openSeries`, `playAudiobook`, `openChaptersForTrack`,
 *   `openTrackActionMenu`) from `useMarcyStore`.
 * - Uses `groupAudiobooksByAuthor` and `groupAudiobooksBySeries` from
 *   `src/utils/audiobooks.ts`.
 *
 * Critical invariants:
 * - Full wrapping author, series, and book titles (never `line-clamp-2` or
 *   `truncate` on titles).
 * - Real `TrackArtwork` on every book card/row.
 * - Minimum `min-h-[44px]` touch height on all interactive controls.
 */
import { useMemo } from "react";
import { ArrowLeft, BookOpen } from "lucide-react";
import { useMarcyStore } from "../../store/useMarcyStore";
import {
  getAudiobookStatus,
  groupAudiobooksByAuthor,
  groupAudiobooksBySeries,
} from "../../utils/audiobooks";
import { pluralize } from "../../utils/chapters";
import { formatLongDuration } from "../../utils/format";
import { TrackArtwork } from "../common/TrackArtwork";
import {
  AudiobookCompactRow,
  AudiobookExpandedCard,
  SeriesShelfCard,
  buildProgressMap,
} from "./AudiobookLibraryView";

/** Props for {@link AudiobookAuthorView}. */
export interface AudiobookAuthorViewProps {
  /** Case-insensitive author name to match against indexed audiobooks. */
  authorName: string;
}

/**
 * Full-screen audiobook author detail page with sticky `< Authors` bar,
 * author summary hero, series cards, and standalone books list.
 */
export function AudiobookAuthorView({ authorName }: AudiobookAuthorViewProps) {
  const tracks = useMarcyStore((s) => s.tracks);
  const recentBooks = useMarcyStore((s) => s.recentBooks);
  const currentUri = useMarcyStore(
    (s) => s.playback?.currentTrack?.uri ?? null
  );
  const clearDrilldown = useMarcyStore((s) => s.clearDrilldown);
  const openSeries = useMarcyStore((s) => s.openSeries);
  const playAudiobook = useMarcyStore((s) => s.playAudiobook);
  const openChaptersForTrack = useMarcyStore((s) => s.openChaptersForTrack);
  const openTrackActionMenu = useMarcyStore((s) => s.openTrackActionMenu);

  const progressMap = useMemo(
    () => buildProgressMap(recentBooks),
    [recentBooks]
  );

  const authorGroup = useMemo(() => {
    const audiobooks = tracks.filter((t) => t.mediaType === "audiobook");
    const authors = groupAudiobooksByAuthor(audiobooks);
    const target = authorName.trim().toLowerCase();
    return authors.find((a) => a.name.trim().toLowerCase() === target) ?? null;
  }, [tracks, authorName]);

  const grouped = useMemo(() => {
    if (!authorGroup) return { series: [], standalone: [] };
    return groupAudiobooksBySeries(authorGroup.books, progressMap);
  }, [authorGroup, progressMap]);

  if (!authorGroup) {
    return (
      <div className="flex h-full min-h-0 flex-col bg-black">
        <div className="sticky top-0 z-10 flex items-center gap-2 border-b border-[#2A1619] bg-[#1D070B]/90 px-3 py-2 backdrop-blur-md">
          <button
            type="button"
            onClick={clearDrilldown}
            className="flex min-h-[44px] items-center gap-1.5 rounded-full px-3 text-sm font-semibold text-white transition hover:bg-white/10"
          >
            <ArrowLeft size={19} />
            <span>Authors</span>
          </button>
        </div>

        <div className="flex flex-1 flex-col items-center justify-center px-6 text-center">
          <BookOpen
            size={36}
            className="mb-3 text-[#F87171]/80"
            aria-hidden="true"
          />
          <h1 className="break-words text-lg font-bold text-white">
            Author not found
          </h1>
          <p className="mt-1 max-w-xs text-xs text-[#A1A1AA]">
            No audiobooks by &ldquo;{authorName}&rdquo; are currently indexed.
          </p>
          <button
            type="button"
            onClick={clearDrilldown}
            className="mt-5 min-h-[44px] rounded-full bg-[#B91C1C] px-5 text-xs font-bold text-white transition hover:bg-[#991B1B]"
          >
            Back to Authors
          </button>
        </div>
      </div>
    );
  }

  const countsLabel =
    grouped.series.length > 0
      ? `${pluralize(grouped.series.length, "series", "series")} · ${pluralize(authorGroup.books.length, "book")} · ${formatLongDuration(authorGroup.totalDurationMs)} total`
      : `${pluralize(authorGroup.books.length, "book")} · ${formatLongDuration(authorGroup.totalDurationMs)} total`;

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
          <span>Authors</span>
        </button>
      </div>

      {/* Author Header */}
      <div className="bg-gradient-to-b from-[#2E0B11] via-[#120608] to-black px-5 pt-3 pb-6 md:px-8">
        <div className="flex items-center gap-4">
          <TrackArtwork
            artHash={authorGroup.artHash}
            mediaType="audiobook"
            alt={authorGroup.name}
            className="h-20 w-20 sm:h-24 sm:w-24"
            iconSize={32}
            rounded="full"
          />
          <div className="min-w-0 flex-1">
            <div className="text-xs font-semibold uppercase tracking-wider text-[#F87171]">
              Author
            </div>
            <h1 className="mt-1 break-words text-2xl font-bold leading-tight text-white sm:text-3xl">
              {authorGroup.name}
            </h1>
            <p className="mt-1 text-xs tabular-nums text-[#A1A1AA]">
              {countsLabel}
            </p>
          </div>
        </div>
      </div>

      <div className="space-y-6 px-4 pt-2 pb-24 md:px-8 md:pb-8">
        {grouped.series.length > 0 && (
          <section className="space-y-3">
            <h2 className="px-1 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
              Series
            </h2>
            <div className="grid gap-3 md:grid-cols-2">
              {grouped.series.map((s) => (
                <SeriesShelfCard
                  key={s.name}
                  group={s}
                  progressMap={progressMap}
                  onOpenSeries={openSeries}
                />
              ))}
            </div>
          </section>
        )}

        {grouped.standalone.length > 0 && (
          <section className="space-y-2.5">
            <h2 className="px-1 text-xs font-bold uppercase tracking-wider text-[#A1A1AA]">
              Standalone Books
            </h2>
            <div className="space-y-2.5">
              {grouped.standalone.map((book) => {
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
                      showAuthor={false}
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
                    showAuthor={false}
                    onPlay={(b, pos) => void playAudiobook(b, pos)}
                    onOpenChapters={openChaptersForTrack}
                    onOpenMenu={openTrackActionMenu}
                  />
                );
              })}
            </div>
          </section>
        )}
      </div>
    </div>
  );
}
