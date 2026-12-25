/**
 * @file chapters.ts
 * Pure helpers for resolving and formatting audiobook chapter markers (`ChapterRecord`).
 *
 * Consumers:
 * - `useMarcyStore` (`nextChapter`, `previousChapter`)
 * - `useSleepTimerStore` (`startEndOfChapter`, `tickSleepTimer`)
 * - Chapter/bookmark drawers and audiobook player displays.
 */
import type { ChapterRecord } from "../api/library";

/** Zero-pads a chapter index (floored, clamped >= 0) to at least two digits (e.g., `1` -> `"01"`). */
export function formatChapterNum(index: number): string {
  return String(Math.max(0, Math.floor(index))).padStart(2, "0");
}

/**
 * Finds the active chapter for `positionMs` (`ms`) within an ordered list of chapters.
 *
 * Boundary semantics:
 * - Matches the first chapter where `startMs <= positionMs` and either `endMs <= startMs`
 *   (open-ended/unknown end marker) or `positionMs < endMs`.
 * - Falls back to the last chapter if `positionMs >= last.startMs`, otherwise `chapters[0]`.
 * - Returns `null` when `chapters` is empty.
 */
export function findActiveChapter(
  chapters: ChapterRecord[],
  positionMs: number
): ChapterRecord | null {
  if (chapters.length === 0) return null;
  for (let i = 0; i < chapters.length; i += 1) {
    const ch = chapters[i];
    if (
      positionMs >= ch.startMs &&
      (ch.endMs <= ch.startMs || positionMs < ch.endMs)
    ) {
      return ch;
    }
  }
  const last = chapters[chapters.length - 1];
  if (positionMs >= last.startMs) return last;
  return chapters[0];
}

/**
 * Formats a chapter heading for display, avoiding duplicate numbering when the embedded title
 * already starts with `"Chapter NN"`, `"Ch. NN"`, or `"NN"`.
 */
export function formatChapterDisplay(ch: ChapterRecord): string {
  const num = formatChapterNum(ch.index);
  const title = ch.title?.trim() || "";
  if (!title) return `Chapter ${num}`;
  const lower = title.toLowerCase();
  if (
    lower.startsWith(`chapter ${num}`) ||
    lower.startsWith(`ch. ${num}`) ||
    lower.startsWith(`${num}`)
  ) {
    return title;
  }
  return `Ch. ${num} · ${title}`;
}

/** Formats a count with its singular or plural label (defaults to `${singular}s`). */
export function pluralize(
  count: number,
  singular: string,
  plural = `${singular}s`
): string {
  return `${count} ${count === 1 ? singular : plural}`;
}
