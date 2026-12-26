import test from "node:test";
import assert from "node:assert/strict";
import {
  getEffectiveAudiobookOnly,
  getAudiobookStatus,
  compareAudiobooksSeriesOrder,
  groupAudiobooksBySeries,
  groupAudiobooksByAuthor,
  deriveUpNextBooks,
} from "../../src/utils/audiobooks.ts";

let nextId = 1;

function makeBook(overrides = {}) {
  const id = overrides.id ?? nextId++;
  return {
    id,
    folderId: 1,
    uri: `file:///books/book-${id}.m4b`,
    fileName: `book-${id}.m4b`,
    mediaType: "audiobook",
    title: `Book ${id}`,
    artist: "Author A",
    albumArtist: "Author A",
    album: `Book ${id}`,
    trackNo: null,
    discNo: null,
    durationMs: 3_600_000, // 1 hour
    artHash: null,
    mtime: 0,
    sizeBytes: 1_000,
    lrcUri: null,
    chapterCount: 0,
    series: null,
    seriesIndex: null,
    subtitle: null,
    parentDir: null,
    mediaTypeOverride: null,
    metadataVersion: 1,
    ...overrides,
  };
}

function makeProgress(trackId, positionMs, updatedAt = 1000, overrides = {}) {
  return {
    trackId,
    positionMs,
    chapterIndex: 0,
    playbackSpeed: 1,
    updatedAt,
    ...overrides,
  };
}

test("getEffectiveAudiobookOnly resolves auto, hybrid, and audiobooks-only modes", () => {
  assert.equal(getEffectiveAudiobookOnly("auto", 0, 7), true);
  assert.equal(getEffectiveAudiobookOnly("auto", 5, 7), false);
  assert.equal(getEffectiveAudiobookOnly("auto", 0, 0), false);
  assert.equal(getEffectiveAudiobookOnly("audiobooks-only", 5, 0), true);
  assert.equal(getEffectiveAudiobookOnly("audiobooks-only", 5, 7), true);
  assert.equal(getEffectiveAudiobookOnly("hybrid", 0, 7), false);
  assert.equal(getEffectiveAudiobookOnly("hybrid", 0, 0), false);
});

test("getAudiobookStatus handles unstarted, in-progress, 98% cutoff, and last-60s rule", () => {
  const hourBook = makeBook({ id: 100, durationMs: 3_600_000 });
  assert.equal(getAudiobookStatus(hourBook, undefined), "not-started");
  assert.equal(getAudiobookStatus(hourBook, makeProgress(100, 0)), "not-started");
  assert.equal(getAudiobookStatus(hourBook, makeProgress(100, -5)), "not-started");
  assert.equal(getAudiobookStatus(hourBook, makeProgress(100, 1_800_000)), "in-progress");
  assert.equal(getAudiobookStatus(hourBook, makeProgress(100, 3_528_000)), "completed"); // exact 98%
  assert.equal(getAudiobookStatus(hourBook, makeProgress(100, 3_550_000)), "completed"); // within last 60s
  assert.equal(getAudiobookStatus(hourBook, makeProgress(100, 3_500_000)), "in-progress"); // 100s left, 97.2%

  // Long book (>5 min) where last 60s is < 98%
  const tenMinBook = makeBook({ id: 101, durationMs: 600_000 });
  assert.equal(getAudiobookStatus(tenMinBook, makeProgress(101, 540_000)), "completed"); // 90%, exactly 60s left
  assert.equal(getAudiobookStatus(tenMinBook, makeProgress(101, 539_999)), "in-progress"); // >60s left, <98%

  // Short book (2 min): last-60s rule must NOT apply; only >= 98% completes it
  const twoMinBook = makeBook({ id: 102, durationMs: 120_000 });
  assert.equal(getAudiobookStatus(twoMinBook, makeProgress(102, 90_000)), "in-progress"); // duration - 30s (75%)
  assert.equal(getAudiobookStatus(twoMinBook, makeProgress(102, 117_600)), "completed"); // exact 98%

  // Exact 5 min boundary (durationMs === 300_000 is NOT > 300_000)
  const fiveMinBook = makeBook({ id: 103, durationMs: 300_000 });
  assert.equal(getAudiobookStatus(fiveMinBook, makeProgress(103, 240_000)), "in-progress"); // 80%, 60s left

  // Zero-duration book with positive progress is in-progress
  const zeroDurBook = makeBook({ id: 104, durationMs: 0 });
  assert.equal(getAudiobookStatus(zeroDurBook, makeProgress(104, 15_000)), "in-progress");
});

test("compareAudiobooksSeriesOrder orders 1 < 2 < 2.5 < 3 < null with trackNo and title tiebreaks", () => {
  const b1 = makeBook({ id: 1, series: "Stormlight", seriesIndex: 1, title: "Book 1" });
  const b2 = makeBook({ id: 2, series: "Stormlight", seriesIndex: 2, title: "Book 2" });
  const b25 = makeBook({ id: 3, series: "stormlight", seriesIndex: 2.5, title: "Edgedancer" });
  const b3 = makeBook({ id: 4, series: "Stormlight", seriesIndex: 3, title: "Book 3" });
  const bNullB = makeBook({ id: 5, series: "Stormlight", seriesIndex: null, trackNo: 2, title: "Zulu" });
  const bNullA = makeBook({ id: 6, series: "Stormlight", seriesIndex: null, trackNo: 2, title: "Alpha" });
  const bNullFirst = makeBook({ id: 7, series: "Stormlight", seriesIndex: null, trackNo: 1, title: "Intro" });
  const bNoSeries = makeBook({ id: 8, series: null, seriesIndex: null, title: "Standalone" });
  const bOtherSeries = makeBook({ id: 9, series: "Mistborn", seriesIndex: 1, title: "Final Empire" });

  const sorted = [bNoSeries, bNullB, b3, bNullFirst, b25, bOtherSeries, b2, bNullA, b1].sort(
    compareAudiobooksSeriesOrder
  );

  assert.deepEqual(
    sorted.map((b) => b.id),
    [9, 1, 2, 3, 4, 7, 6, 5, 8]
  );
});

test("groupAudiobooksBySeries groups case-insensitively, sorts decimal novellas, computes progress and activeBook", () => {
  const b3 = makeBook({ id: 13, series: "Dune", seriesIndex: 3, durationMs: 1_000_000, artHash: "hash3", artist: "Frank Herbert" });
  const b1 = makeBook({ id: 11, series: "Dune", seriesIndex: 1, durationMs: 1_000_000, artHash: "hash1", artist: "Frank Herbert" });
  const b25 = makeBook({ id: 15, series: "dune", seriesIndex: 2.5, durationMs: 1_000_000, artHash: "hash1", artist: "Frank Herbert" });
  const b2 = makeBook({ id: 12, series: "DUNE", seriesIndex: 2, durationMs: 1_000_000, artHash: "hash2", artist: "Frank Herbert" });
  const bNull = makeBook({ id: 14, series: "Dune", seriesIndex: null, durationMs: 1_000_000, artHash: "hash4", artist: "Frank Herbert" });
  const solo = makeBook({ id: 20, series: "   ", title: "Solo Book", artist: "Other" });
  const soloNull = makeBook({ id: 21, series: null, title: "Alpha Solo", artist: "Other" });

  const allDone1 = makeBook({ id: 31, series: "Completed", seriesIndex: 1, durationMs: 1_000_000, artist: "Done Author" });
  const allDone2 = makeBook({ id: 32, series: "Completed", seriesIndex: 2, durationMs: 1_000_000, artist: "Done Author" });

  const progressById = new Map([
    [11, makeProgress(11, 990_000)], // completed (99%)
    [12, makeProgress(12, 500_000)], // in-progress (50%)
    [31, makeProgress(31, 985_000)], // completed
    [32, makeProgress(32, 990_000)], // completed
  ]);

  const { series, standalone } = groupAudiobooksBySeries(
    [solo, b3, bNull, b25, allDone2, b1, b2, soloNull, allDone1],
    progressById
  );

  assert.equal(series.length, 2);
  assert.equal(series[0].name, "Completed");
  assert.equal(series[0].completedCount, 2);
  assert.equal(series[0].activeBook, null);
  assert.equal(series[0].progressPct, 100);

  const dune = series[1];
  assert.equal(dune.name.toLowerCase(), "dune");
  assert.equal(dune.author, "Frank Herbert");
  assert.deepEqual(
    dune.books.map((b) => b.seriesIndex),
    [1, 2, 2.5, 3, null]
  );
  assert.equal(dune.totalDurationMs, 5_000_000);
  assert.deepEqual(dune.artHashes, ["hash1", "hash2", "hash3", "hash4"]);
  assert.equal(dune.completedCount, 1);
  assert.equal(dune.activeBook?.id, 12); // prefers in-progress
  // Book 1 completed counts full 1_000_000 + Book 2 500_000 = 1_500_000 / 5_000_000 = 30%
  assert.equal(dune.progressPct, 30);

  // Standalone books sorted by series order (title tiebreak)
  assert.deepEqual(
    standalone.map((b) => b.id),
    [21, 20]
  );
});

test("groupAudiobooksBySeries selects first not-started book when none are in-progress", () => {
  const b1 = makeBook({ id: 41, series: "Trilogy", seriesIndex: 1, durationMs: 1_000_000 });
  const b2 = makeBook({ id: 42, series: "Trilogy", seriesIndex: 2, durationMs: 1_000_000 });
  const b3 = makeBook({ id: 43, series: "Trilogy", seriesIndex: 3, durationMs: 1_000_000 });

  const progressById = new Map([
    [41, makeProgress(41, 1_000_000)],
  ]);

  const { series } = groupAudiobooksBySeries([b3, b1, b2], progressById);
  assert.equal(series[0].activeBook?.id, 42);
  assert.equal(series[0].completedCount, 1);
});

test("groupAudiobooksByAuthor groups case-insensitively with deduplicated seriesNames", () => {
  const books = [
    makeBook({ id: 51, artist: "Brandon Sanderson", series: "Mistborn", seriesIndex: 1, durationMs: 1000, artHash: null }),
    makeBook({ id: 52, artist: "brandon sanderson", series: "mistborn", seriesIndex: 2, durationMs: 2000, artHash: "art-bs" }),
    makeBook({ id: 53, artist: "BRANDON SANDERSON", series: "Stormlight", seriesIndex: 1, durationMs: 3000, artHash: "art-bs-2" }),
    makeBook({ id: 54, artist: "Brandon Sanderson", series: null, durationMs: 4000, artHash: null }),
    makeBook({ id: 55, artist: "Andy Weir", series: null, durationMs: 5000, artHash: "art-aw" }),
    makeBook({ id: 56, artist: "   ", albumArtist: "", series: null, durationMs: 500, artHash: null }),
  ];

  const authors = groupAudiobooksByAuthor(books);
  assert.deepEqual(
    authors.map((a) => a.name.toLowerCase()),
    ["andy weir", "brandon sanderson", "unknown author"]
  );

  const sanderson = authors[1];
  assert.equal(sanderson.books.length, 4);
  assert.equal(sanderson.seriesNames.length, 2);
  assert.deepEqual(
    sanderson.seriesNames.map((s) => s.toLowerCase()),
    ["mistborn", "stormlight"]
  );
  assert.equal(sanderson.totalDurationMs, 10_000);
  assert.equal(sanderson.artHash, "art-bs");
});

test("deriveUpNextBooks prioritizes active series unread books, skips completed even with >10 started books, and fills in series order", () => {
  const books = [];
  const recentBooks = [];
  const progressById = new Map();

  // Create 12 completed standalone books with saved progress (>10 books!)
  for (let i = 1; i <= 12; i++) {
    const b = makeBook({
      id: 200 + i,
      title: `Completed Solo ${i}`,
      series: null,
      durationMs: 1_000_000,
    });
    const p = makeProgress(b.id, 995_000, 10_000 + i);
    books.push(b);
    progressById.set(b.id, p);
    recentBooks.push({ track: b, progress: p });
  }

  // Older active series: Foundation
  const f1 = makeBook({ id: 301, series: "Foundation", seriesIndex: 1, title: "Foundation 1" });
  const f2 = makeBook({ id: 302, series: "Foundation", seriesIndex: 2, title: "Foundation 2" });
  const f1p = makeProgress(301, 500_000, 2_000); // in-progress
  books.push(f1, f2);
  progressById.set(301, f1p);
  recentBooks.push({ track: f1, progress: f1p });

  // Most recently updated active series: Expanse (book 1 completed, book 2 unread)
  const e1 = makeBook({ id: 401, series: "Expanse", seriesIndex: 1, title: "Expanse 1" });
  const e2 = makeBook({ id: 402, series: "Expanse", seriesIndex: 2, title: "Expanse 2" });
  const e3 = makeBook({ id: 403, series: "Expanse", seriesIndex: 3, title: "Expanse 3" });
  const e1p = makeProgress(401, 3_580_000, 50_000); // completed (within last 60s), most recent
  books.push(e1, e2, e3);
  progressById.set(401, e1p);
  recentBooks.push({ track: e1, progress: e1p });

  // Unstarted series & standalone to fill remaining slots
  const z1 = makeBook({ id: 501, series: "Alpha", seriesIndex: 1, title: "Alpha 1" });
  const z2 = makeBook({ id: 502, series: "Beta", seriesIndex: 1, title: "Beta 1" });
  const z3 = makeBook({ id: 503, series: null, title: "Zeta Standalone" });
  const z4 = makeBook({ id: 504, series: null, title: "Extra Standalone" });
  books.push(z4, z3, z2, z1);

  const upNext = deriveUpNextBooks(books, recentBooks, progressById, 5);
  assert.deepEqual(
    upNext.map((b) => b.id),
    [
      402, // Expanse 2 (most recently updated series)
      302, // Foundation 2 (older active series)
      501, // Alpha 1 (remaining in series order)
      502, // Beta 1
      403, // Expanse 3
    ]
  );

  // Verify none of the 12 completed books or the completed/in-progress series books appear
  const defaultUpNext = deriveUpNextBooks(books, recentBooks, progressById);
  assert.equal(defaultUpNext.length, 6);
  for (const b of defaultUpNext) {
    assert.ok(b.id < 201 || b.id > 212, `completed book ${b.id} must not be in Up Next`);
    assert.notEqual(b.id, 301, "in-progress book must not be in Up Next");
    assert.notEqual(b.id, 401, "completed series book must not be in Up Next");
  }
});
