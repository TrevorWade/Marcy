import type { ChapterRecord } from "../api/library";

export function formatChapterNum(index: number): string {
  return String(Math.max(0, Math.floor(index))).padStart(2, "0");
}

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

export function pluralize(
  count: number,
  singular: string,
  plural = `${singular}s`
): string {
  return `${count} ${count === 1 ? singular : plural}`;
}
