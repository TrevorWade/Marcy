/**
 * @file audiobooks.ts
 * Pure, DOM-free audiobook grouping, sorting, status, and adaptive library mode helpers.
 *
 * Cross-layer contract:
 * - Uses `import type` exclusively from `../api/library` and zero browser/DOM imports so
 *   Node 26 runs `node --test scripts/tests/audiobooks.test.mjs` directly without transpiling.
 * - Completion thresholds:
 *   - `"not-started"` when no progress exists or `positionMs <= 0`.
 *   - `"completed"` when `durationMs > 0` and either `positionMs / durationMs >= 0.98` or
 *     (`durationMs > 300_000` and `durationMs - positionMs <= 60_000`).
 *   - `"in-progress"` otherwise.
 */
import type {
  AudiobookProgress,
  RecentAudiobook,
  TrackRecord,
} from "../api/library";

/** User preference controlling whether Marcy presents an audiobooks-only or hybrid shell. */
export type LibraryModePref = "auto" | "hybrid" | "audiobooks-only";
/** Sub-navigation tab inside the Audiobooks library view. */
export type AudiobookSubTab = "all" | "series" | "authors";
/** Sort mode available inside audiobook views. */
export type AudiobookSortMode =
  | "series"
  | "artist"
  | "title"
  | "recent"
  | "duration";
/** Derived listening completion status for an audiobook. */
export type AudiobookStatus = "not-started" | "in-progress" | "completed";

/** Grouped series view model derived from audiobooks sharing a non-blank `series` tag. */
export interface AudiobookSeriesGroup {
  name: string;
  author: string;
  books: TrackRecord[];
  totalDurationMs: number;
  artHashes: string[];
  activeBook: TrackRecord | null;
  completedCount: number;
  progressPct: number;
}

/** Grouped author view model derived from audiobooks sharing a normalized author name. */
export interface AudiobookAuthorGroup {
  name: string;
  books: TrackRecord[];
  seriesNames: string[];
  totalDurationMs: number;
  artHash: string | null;
}

const COMPLETION_RATIO = 0.98;
const LONG_BOOK_THRESHOLD_MS = 300_000;
const FINAL_SECONDS_CUTOFF_MS = 60_000;

function compareTextInsensitive(a: string, b: string): number {
  return a.localeCompare(b, undefined, { sensitivity: "base" });
}

function normalizeText(value: string | null | undefined): string {
  return value ? value.trim() : "";
}

function pickCanonicalName(counts: Map<string, number>, firstSeen: string): string {
  let best = firstSeen;
  let bestCount = -1;
  for (const [name, count] of counts) {
    if (count > bestCount) {
      best = name;
      bestCount = count;
    }
  }
  return best;
}

/**
 * Resolves whether the shell should hide music navigation and operate in audiobooks-only mode.
 */
export function getEffectiveAudiobookOnly(
  pref: LibraryModePref,
  musicCount: number,
  audiobookCount: number
): boolean {
  if (pref === "audiobooks-only") return true;
  if (pref === "hybrid") return false;
  return musicCount === 0 && audiobookCount > 0;
}

/**
 * Derives an audiobook's listening status from its duration and saved resume progress.
 */
export function getAudiobookStatus(
  book: TrackRecord,
  progress: AudiobookProgress | undefined
): AudiobookStatus {
  if (!progress || progress.positionMs <= 0) {
    return "not-started";
  }
  if (book.durationMs > 0) {
    const ratio = progress.positionMs / book.durationMs;
    if (
      ratio >= COMPLETION_RATIO ||
      (book.durationMs > LONG_BOOK_THRESHOLD_MS &&
        book.durationMs - progress.positionMs <= FINAL_SECONDS_CUTOFF_MS)
    ) {
      return "completed";
    }
  }
  return "in-progress";
}

/**
 * Orders audiobooks by series name (case-insensitive, nulls last), then `seriesIndex`
 * ascending (nulls last, preserving decimals like `2.5`), then `trackNo` ascending
 * (nulls last), then `title` (case-insensitive).
 */
export function compareAudiobooksSeriesOrder(
  a: TrackRecord,
  b: TrackRecord
): number {
  const sa = normalizeText(a.series);
  const sb = normalizeText(b.series);
  if (sa !== sb) {
    if (!sa) return 1;
    if (!sb) return -1;
    const cmp = compareTextInsensitive(sa, sb);
    if (cmp !== 0) return cmp;
  }

  const ia = a.seriesIndex;
  const ib = b.seriesIndex;
  if (ia !== ib) {
    if (ia === null || ia === undefined) return 1;
    if (ib === null || ib === undefined) return -1;
    return ia - ib;
  }

  const ta = a.trackNo;
  const tb = b.trackNo;
  if (ta !== tb) {
    if (ta === null || ta === undefined) return 1;
    if (tb === null || tb === undefined) return -1;
    return ta - tb;
  }

  return compareTextInsensitive(a.title, b.title);
}

/**
 * Groups audiobooks with non-blank `series` tags case-insensitively and separates standalone books.
 */
export function groupAudiobooksBySeries(
  books: TrackRecord[],
  progressById: Map<number, AudiobookProgress>
): { series: AudiobookSeriesGroup[]; standalone: TrackRecord[] } {
  const buckets = new Map<
    string,
    { firstSeen: string; nameCounts: Map<string, number>; books: TrackRecord[] }
  >();
  const standalone: TrackRecord[] = [];

  for (const book of books) {
    const trimmed = normalizeText(book.series);
    if (!trimmed) {
      standalone.push(book);
      continue;
    }
    const key = trimmed.toLowerCase();
    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = {
        firstSeen: trimmed,
        nameCounts: new Map<string, number>(),
        books: [],
      };
      buckets.set(key, bucket);
    }
    bucket.nameCounts.set(trimmed, (bucket.nameCounts.get(trimmed) ?? 0) + 1);
    bucket.books.push(book);
  }

  const series: AudiobookSeriesGroup[] = [];
  for (const bucket of buckets.values()) {
    const orderedBooks = [...bucket.books].sort(compareAudiobooksSeriesOrder);
    let author = "";
    let totalDurationMs = 0;
    let listenedMs = 0;
    let completedCount = 0;
    let firstInProgress: TrackRecord | null = null;
    let firstNotStarted: TrackRecord | null = null;
    const seenHashes = new Set<string>();
    const artHashes: string[] = [];

    for (const book of orderedBooks) {
      if (!author) {
        author = normalizeText(book.artist) || normalizeText(book.albumArtist);
      }
      const dur = Math.max(0, book.durationMs);
      totalDurationMs += dur;

      if (
        book.artHash &&
        artHashes.length < 4 &&
        !seenHashes.has(book.artHash)
      ) {
        seenHashes.add(book.artHash);
        artHashes.push(book.artHash);
      }

      const progress = progressById.get(book.id);
      const status = getAudiobookStatus(book, progress);
      if (status === "completed") {
        completedCount += 1;
        listenedMs += dur;
      } else if (status === "in-progress") {
        if (!firstInProgress) firstInProgress = book;
        if (progress && progress.positionMs > 0 && dur > 0) {
          listenedMs += Math.min(dur, Math.max(0, progress.positionMs));
        }
      } else if (!firstNotStarted) {
        firstNotStarted = book;
      }
    }

    const progressPct =
      orderedBooks.length > 0 && completedCount === orderedBooks.length
        ? 100
        : totalDurationMs > 0
          ? Math.min(100, Math.max(0, Math.round((listenedMs / totalDurationMs) * 100)))
          : 0;

    series.push({
      name: pickCanonicalName(bucket.nameCounts, bucket.firstSeen),
      author: author || "Unknown Author",
      books: orderedBooks,
      totalDurationMs,
      artHashes,
      activeBook: firstInProgress ?? firstNotStarted ?? null,
      completedCount,
      progressPct,
    });
  }

  series.sort((a, b) => compareTextInsensitive(a.name, b.name));
  standalone.sort(compareAudiobooksSeriesOrder);

  return { series, standalone };
}

/**
 * Groups audiobooks case-insensitively by author name, deduplicating series names and
 * aggregating total duration and representative cover art.
 */
export function groupAudiobooksByAuthor(
  books: TrackRecord[]
): AudiobookAuthorGroup[] {
  const buckets = new Map<
    string,
    {
      firstSeen: string;
      nameCounts: Map<string, number>;
      books: TrackRecord[];
    }
  >();

  for (const book of books) {
    const rawAuthor =
      normalizeText(book.artist) || normalizeText(book.albumArtist);
    const display = rawAuthor || "Unknown Author";
    const key = display.toLowerCase();
    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = {
        firstSeen: display,
        nameCounts: new Map<string, number>(),
        books: [],
      };
      buckets.set(key, bucket);
    }
    bucket.nameCounts.set(display, (bucket.nameCounts.get(display) ?? 0) + 1);
    bucket.books.push(book);
  }

  const authors: AudiobookAuthorGroup[] = [];
  for (const bucket of buckets.values()) {
    const orderedBooks = [...bucket.books].sort(compareAudiobooksSeriesOrder);
    const seriesByKey = new Map<
      string,
      { firstSeen: string; counts: Map<string, number> }
    >();
    let totalDurationMs = 0;
    let artHash: string | null = null;

    for (const book of orderedBooks) {
      totalDurationMs += Math.max(0, book.durationMs);
      if (!artHash && book.artHash) {
        artHash = book.artHash;
      }
      const trimmedSeries = normalizeText(book.series);
      if (trimmedSeries) {
        const sKey = trimmedSeries.toLowerCase();
        let sBucket = seriesByKey.get(sKey);
        if (!sBucket) {
          sBucket = {
            firstSeen: trimmedSeries,
            counts: new Map<string, number>(),
          };
          seriesByKey.set(sKey, sBucket);
        }
        sBucket.counts.set(
          trimmedSeries,
          (sBucket.counts.get(trimmedSeries) ?? 0) + 1
        );
      }
    }

    const seriesNames = Array.from(seriesByKey.values())
      .map((s) => pickCanonicalName(s.counts, s.firstSeen))
      .sort(compareTextInsensitive);

    authors.push({
      name: pickCanonicalName(bucket.nameCounts, bucket.firstSeen),
      books: orderedBooks,
      seriesNames,
      totalDurationMs,
      artHash,
    });
  }

  authors.sort((a, b) => compareTextInsensitive(a.name, b.name));
  return authors;
}

/**
 * Derives the "Up Next" audiobook queue: excludes all `in-progress` and `completed` books,
 * prioritizes the next `not-started` book from each recently active series (most recently
 * updated first), and fills remaining slots up to `limit` in `compareAudiobooksSeriesOrder`.
 */
export function deriveUpNextBooks(
  books: TrackRecord[],
  recentBooks: RecentAudiobook[],
  progressById: Map<number, AudiobookProgress>,
  limit = 6
): TrackRecord[] {
  if (limit <= 0) return [];

  const mergedProgress = new Map<number, AudiobookProgress>(progressById);
  for (const recent of recentBooks) {
    if (!mergedProgress.has(recent.track.id)) {
      mergedProgress.set(recent.track.id, recent.progress);
    }
  }

  const excludedIds = new Set<number>();
  const orderedBooks = [...books].sort(compareAudiobooksSeriesOrder);
  const seriesBuckets = new Map<string, TrackRecord[]>();

  for (const book of orderedBooks) {
    const status = getAudiobookStatus(book, mergedProgress.get(book.id));
    if (status !== "not-started") {
      excludedIds.add(book.id);
    }
    const seriesKey = normalizeText(book.series).toLowerCase();
    if (seriesKey) {
      let list = seriesBuckets.get(seriesKey);
      if (!list) {
        list = [];
        seriesBuckets.set(seriesKey, list);
      }
      list.push(book);
    }
  }

  for (const recent of recentBooks) {
    const status = getAudiobookStatus(
      recent.track,
      mergedProgress.get(recent.track.id)
    );
    if (status !== "not-started") {
      excludedIds.add(recent.track.id);
    }
  }

  const result: TrackRecord[] = [];
  const pickedIds = new Set<number>();
  const seenSeries = new Set<string>();

  const recentSorted = [...recentBooks].sort(
    (a, b) => b.progress.updatedAt - a.progress.updatedAt
  );

  for (const recent of recentSorted) {
    if (result.length >= limit) break;
    const seriesKey = normalizeText(recent.track.series).toLowerCase();
    if (!seriesKey || seenSeries.has(seriesKey)) continue;
    seenSeries.add(seriesKey);

    const seriesBooks = seriesBuckets.get(seriesKey);
    if (!seriesBooks) continue;
    const nextUnread = seriesBooks.find(
      (b) => !excludedIds.has(b.id) && !pickedIds.has(b.id)
    );
    if (nextUnread) {
      result.push(nextUnread);
      pickedIds.add(nextUnread.id);
    }
  }

  for (const book of orderedBooks) {
    if (result.length >= limit) break;
    if (!excludedIds.has(book.id) && !pickedIds.has(book.id)) {
      result.push(book);
      pickedIds.add(book.id);
    }
  }

  return result;
}
