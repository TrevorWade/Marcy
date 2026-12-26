# Marcy Audiobook Library & Adaptive Shell — Design Specification

**Date:** 2026-12-25
**Status:** Draft (Pending User Approval)
**Visual Reference:** [Stitch Canvas — Marcy Audiobook Library & Adaptive Shell](https://stitch.google.com/projects/11512235497483047863) (`projects/11512235497483047863`, 5 mobile `390×884` screens)

---

## 1. Intent & Why

Installing Marcy on an audiobook-only Android phone (the author's mom's device) surfaced four usability and indexing bugs that make the audiobook experience feel broken compared to dedicated audiobook players:

1. **Missing books (`.m4a` misclassification & narrow format support):** `5 The Butcher's Masquerade.m4a` disappeared from Audiobooks while books 1–4, 6, and 7 (`.m4b`) appeared. Today `classify_media_type` only auto-classifies `.m4b` / `.m4b.mp4` as audiobooks unless the parent folder is explicitly typed as `audiobook`, and `MarcyAudioPlugin.kt` ignores Android's `MediaStore.Audio.Media.IS_AUDIOBOOK` flag as well as `.opus`/`.aac`.
2. **Mangled and truncated titles:** Book 7 (`This Inevitable Ruin: Dungeon Crawler Carl, Book 7 [...].m4b`) displayed as **"Opening Credits"** because `parse_audio_stream` blindly takes the file's track-title tag even when it equals Chapter 0's name. Meanwhile, library cards clamp titles with `line-clamp-2`, cutting off book titles and subtitles mid-word.
3. **No series grouping or reading order:** Marcy neither extracts nor stores series metadata (`series`, `series_index`). Sorting by Author ties on identical authors (e.g., *Matt Dinniman*) and falls back to alphabetical title order, scrambling series reading order.
4. **High-friction navigation for audiobook listeners:** On Home, once one audiobook has progress, *Continue Listening* hides all unstarted books. In *Your Library*, the `Audiobooks` chip sits scrolled off the right edge behind four music chips (`Playlists`, `Songs`, `Albums`, `Artists`), and audiobook-only users still have to wade through empty music tabs and music CTAs.

**Who this serves:**
- **Audiobook-only listeners** (zero music indexed): should get a calm, zero-clutter, 1-tap audiobook experience automatically with no setup.
- **Hybrid music + audiobook listeners**: keep all existing music functionality untouched while gaining immediate access to the same upgraded audiobook library (`All Books | Series | Authors`, clean titles, series order, and Series Detail).

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- Reliably detect and index audiobooks across `.m4b`, `.m4a`, `.mp3`, `.ogg`, `.wav`, `.flac`, `.mp4`, `.aac` (and `.opus` on Android), including `.m4a` audiobooks inside Music/MediaStore folders.
- Produce clean, readable, unwrapped book titles and never allow a chapter-1 tag like `"Opening Credits"` to overwrite the real book title.
- Automatically extract series names and reading order (`series`, `series_index`) from embedded tags, inline title/filename patterns (`Book 7`, `#7`), leading filename numbers (`1 `–`6 `), and parent directory names, reconciled across sibling files in the same folder.
- Auto-adapt Marcy's navigation shell into an Audiobook-Only layout when `audiobookCount > 0 && musicCount === 0`, with an optional manual override (`Auto | Music & Books | Books Only`) in Folders & Storage.
- Upgrade the Audiobook Library for both Audiobook-Only and Hybrid users with `All Books | Series | Authors` sub-tabs, Series-order default sorting, compact scannable book rows (expanding in-progress books), and a Series Detail drill-down.
- Upgrade existing installs seamlessly via SQLite schema v3 → v4 migration and automatic one-time metadata refresh without losing `audiobook_progress` or `bookmarks`.

### Non-Goals
- Manual per-book / per-series metadata editor modal (deferred to a potential Phase 2).
- Online metadata scraping (Audible, Goodreads, OpenLibrary) or DRM removal—Marcy remains 100% local-first.
- Merging multi-file MP3-per-chapter folders into a single synthetic track (each audio file remains one indexed track with embedded chapters).

### Anti-Goals
- Regressing or hiding music features for music-only or hybrid users.
- Breaking existing listening positions (`audiobook_progress`), bookmarks (`bookmarks`), favorites, or playlists on upgrade or rescan.
- Requiring non-technical users to remove/re-add folders or manually tag files to get proper series order.

---

## 3. Constraints & Invariants

- **Cross-platform Tauri v2:** Must work cleanly on both Windows Desktop and Android (Kotlin Media3/SAF/MediaStore).
- **SQLite invariants (`ARCHITECTURE.md`):** `Database.conn` is a non-reentrant `Mutex<Connection>` (drop guard before nested `Database` helpers); `PRAGMA foreign_keys = ON`; ordered idempotent `PRAGMA user_version` migrations (`v3 → v4`).
- **Row-ID stability:** `tracks.uri` remains `UNIQUE` and `upsert_track_with_chapters` updates in place (`ON CONFLICT(uri) DO UPDATE`) so `audiobook_progress` and `bookmarks` foreign keys are never orphaned on rescan.
- **Store & UI invariants:** Keep `usePlaybackClockStore` isolated from `useMarcyStore`; maintain LIFO `useDialogFocusTrap` stack, `z-index` layering, and Android hardware back-button traversal (`handleBack()`).
- **Desktop vs. Android codec boundary:** `symphonia` 0.5 on Desktop already enables `aac`, `isomp4`, `mp3`, `flac`, `ogg`, `vorbis`, `wav`, `alac`, but does not include an Opus decoder. Therefore `.aac` is indexed on both platforms, while `.opus` is indexed on Android (where ExoPlayer/Media3 decodes Opus natively) and excluded from Desktop `SUPPORTED_EXTS` so Desktop never indexes an unplayable file. *(Planner call.)*
- **Design System:** Strictly match Marcy's OLED obsidian (`#000000`) and crimson (`#B91C1C` / `#EF4444` / `#F87171`) design system and the 5 approved Stitch mobile screens (`390×884`).

---

## 4. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **1. Schema v4 Series Metadata + Smart Scanner + Adaptive Shell** | Add `series`, `series_index`, `subtitle`, `parent_dir`, `media_type_override`, and `metadata_version` to SQLite v4; upgrade Rust scanner + Android Kotlin plugin for detection, title rescue, and series extraction; build adaptive shell + `All Books \| Series \| Authors` UI. | Touches Rust, SQLite, Kotlin, and React (moderate scope), but yields accurate tag + folder parsing, FTS5 series search, and clean Android SAF support without frontend guesswork. | **Chosen** |
| **2. Frontend-Only Series Parsing + Minimal Scanner Fixes** | Keep SQLite at v3 and Kotlin unchanged; only fix `"Opening Credits"` and `.m4a` classification in Rust; parse series purely via TypeScript regexes. | Smaller backend diff, but misses embedded MP4/ID3 series tags, cannot read subfolder names behind opaque Android `content://` URIs, and cannot index series in FTS5 search. | Rejected |
| **3. Approach 1 + Built-in Metadata & Series Editor** | Everything in Approach 1 plus edit modals and persistent user-override columns for title, series, and book index. | Bulletproof for completely untagged rips, but adds substantial UI/conflict surface area not needed when automatic extraction handles real-world libraries cleanly. | Deferred (Phase 2) |

---

## 5. Detailed Design

### 5.1 SQLite Schema v3 → v4 & Database Layer (`src-tauri/src/db/`)

1. **New columns on `tracks`** (added in both initial `CREATE TABLE IF NOT EXISTS tracks` DDL and an idempotent `if user_version < 4` migration checking `PRAGMA table_info(tracks)`):
   - `series TEXT` — nullable canonical series name (e.g., `"Dungeon Crawler Carl"`).
   - `series_index REAL` — nullable reading-order number supporting integers and novellas (e.g., `1.0`, `2.5`, `7.0`).
   - `subtitle TEXT` — nullable cleaned subtitle (e.g., `"A LitRPG/Gamelit Adventure"`).
   - `parent_dir TEXT` — nullable immediate parent directory display name (e.g., `"Dungeon Crawler Carl A LitRPGG..."`).
   - `media_type_override TEXT CHECK (media_type_override IS NULL OR media_type_override IN ('music', 'audiobook'))` — nullable user-pinned override from `TrackActionMenu` that survives rescans and folder-kind toggles.
   - `metadata_version INTEGER NOT NULL DEFAULT 0` — stamped with `CURRENT_METADATA_VERSION = 1` on upsert; migrated v3 rows remain `0` until re-scanned.
   - `scanned_folder_kind TEXT` — nullable record of the `folders.kind` (`'music'` or `'audiobook'`) active when the row was last parsed, so incremental scans distinguish a real folder-kind toggle from a multi-signal audiobook inside a `music` folder without re-parsing on every scan. *(Builder-check call.)*
2. **New index:**
   - `CREATE INDEX IF NOT EXISTS idx_tracks_series ON tracks(media_type, series COLLATE NOCASE, series_index);`
3. **Model & IPC contract (`db/models.rs`, `src/api/library.ts`):**
   - Extend `TrackRecord` and `NewTrackInput` with `series`, `series_index` (`seriesIndex`), `subtitle`, `parent_dir` (`parentDir`), `media_type_override` (`mediaTypeOverride`), and `metadata_version` (`metadataVersion`).
4. **Fingerprints & incremental rescan (`db/mod.rs`):**
   - Extend `FileFingerprint` to `(i64, u64, Option<String>, Option<String>, Option<MediaType>, i32)` = `(mtime, size_bytes, lrc_uri, scanned_folder_kind, media_type_override, metadata_version)`.
   - Scanner skips a file only if `mtime`, `size_bytes`, `lrc_uri` match, `scanned_folder_kind == Some(folder_kind.as_str())`, **and** `metadata_version == CURRENT_METADATA_VERSION`. *(Builder-check call: prevents multi-signal audiobooks inside `music` / MediaStore folders from failing the pre-open fingerprint check and re-parsing on every scan.)*
   - `upsert_track_with_chapters` preserves existing `media_type_override` (if set, keeps `media_type = media_type_override` rather than overwriting with auto-detected `media_type`) and records `scanned_folder_kind = folder_kind`.
   - `set_folder_kind` updates `folders.kind`, runs `reclassify_folder_tracks` for immediate UI feedback on tracks where `media_type_override IS NULL` (keeping `.m4b` / `.m4b.mp4` as `audiobook`), resets `metadata_version = 0` on those tracks so the next scan re-evaluates multi-signal detection (and invokes a folder rescan in `set_folder_kind` command or frontend action). *(Builder-check call: ensures multi-signal detection wins over `FolderKind::Music` for `.m4a` audiobooks while letting wrongly-tagged music folders revert cleanly when switched back to `Music`.)*
5. **Track media-type toggle command (`db/mod.rs`, `src-tauri/src/lib.rs`, `src/api/library.ts`):**
   - New Tauri IPC command `set_track_media_type(track_id: i64, media_type: MediaType) -> TrackRecord`: updates both `media_type` and `media_type_override`, then calls `rebuild_search_index()` (dropping `self.conn` mutex first!).
6. **FTS5 search index (`rebuild_search_index` in `db/mod.rs`):**
   - For `tracks` rows inserted into `search_fts`, store `TRIM(COALESCE(series, '') || ' ' || COALESCE(subtitle, '') || ' ' || album)` in the `album` FTS column so searching a series name matches every book in that series even when the series name does not appear in the book's title.
7. **Audiobook progress coverage (`list_recent_audiobooks`):**
   - Increase the frontend call limit in `useMarcyStore.refreshLibrary()` / `refreshHomeRecents()` (e.g., `listRecentAudiobooks(200)`) so `progressByBookId` covers all started audiobooks across the library and Series Detail, while Home continues slicing to the top recent items for *Continue Listening*.
   - **Completion state derivation *(Builder-check call)*:** Compute `status` purely on the frontend in `src/utils/audiobooks.ts` without adding a schema column or manual toggle in Phase 1:
     - `"not-started"`: no `AudiobookProgress` row (or `positionMs === 0`).
     - `"completed"`: `durationMs > 0` and either `positionMs / durationMs >= 0.98` or (for books longer than 5 minutes) `durationMs - positionMs <= 60_000` (handles skipped end credits).
     - `"in-progress"`: otherwise.
     - Manual `"Mark Finished / Unstarted"` persistence is deferred to Phase 2 alongside the metadata editor.

### 5.2 Android Kotlin Plugin (`crates/tauri-plugin-marcy-audio/`)

1. **Supported extensions (`MarcyAudioPlugin.kt`):**
   - Expand `audioExtensions` to `setOf("mp3", "flac", "ogg", "opus", "wav", "m4a", "m4b", "mp4", "aac")`.
2. **SAF parent directory capture (`collectRawEntriesFast` & `collectRawEntries`):**
   - Track the immediate directory display name during recursion, initialized at `depth == 0` to the SAF tree root document's display name (`DocumentFile.fromTreeUri(activity, treeUri)?.name`).
   - Emit `"parentDir"` on each JSON entry in `listFolderEntries`, deserialized as `#[serde(default)] pub parent_dir: Option<String>` on `RawFileEntry` (`models.rs`).
3. **MediaStore audiobook flag & folder name (`scanMediaStoreAudio`):**
   - On API 29+, add `MediaStore.Audio.Media.IS_AUDIOBOOK` and `MediaStore.Audio.Media.RELATIVE_PATH` to the query projection.
   - Populate `"isAudiobook"` (`Boolean`) and `"parentDir"` (last non-empty path segment of `RELATIVE_PATH`) on `AudioFileEntry` (`#[serde(default)]` in `models.rs`), and emit `mediaType = "audiobook"` when either `isAudiobook` or `isAudiobookFile(fileName, ext)` is true.

### 5.3 Scanner: Detection, Title Rescue, and Series Extraction (`src-tauri/src/scanner/mod.rs`)

1. **Desktop extensions:** Expand `SUPPORTED_EXTS` to `&["mp3", "flac", "ogg", "wav", "m4a", "m4b", "mp4", "aac"]`. Capture immediate parent directory name (`path.parent()?.file_name()`) as `parent_dir`.
2. **Multi-signal audiobook classification:**
   - A track is classified as `MediaType::Audiobook` when `media_type_override` is not `"music"` AND any of the following hold:
     1. `folder_kind == FolderKind::Audiobook`
     2. Filename ends with `.m4b` or `.m4b.mp4`
     3. Android MediaStore `is_audiobook == true`
     4. MP4 `stik` (Media Type) atom equals `2` (Audiobook)
     5. Genre tag contains `"audiobook"` or `"spoken word"` (case-insensitive)
     6. Track has `>= 2` embedded chapters
     7. Track duration `>= 45 minutes` (`2_700_000 ms`) AND its `parent_dir` (within the same folder scan) contains at least one `.m4b` or already-confirmed audiobook file (ensuring unchaptered `.m4a`/`.mp3` books like `5 The Butcher's Masquerade.m4a` sitting alongside `.m4b` siblings are automatically detected).
   - *Folder pre-pass:* Because rule (7) checks sibling files in the same `(folder_id, parent_dir)`, the scanner collects each folder's file list first (already done on both desktop and Android SAF!), marks any `parent_dir` containing an `.m4b`/`.m4b.mp4` or confirmed audiobook as an audiobook directory, and passes `sibling_has_audiobook: bool` into `parse_audio_stream`.
3. **Audiobook title rescue & subtitle separation:**
   - Runs when `media_type == MediaType::Audiobook`, **after** candidate `series` / `series_index` extraction so the series name is known during fallback selection: *(Builder-check call.)*
     - **Chapter-name trap guard:** If `raw_title` is empty, matches `chapters[0].title` (case-insensitive trimmed), or matches generic chapter-0 labels (`"opening credits"`, `"intro"`, `"introduction"`, `"prologue"`, `"title"`, `"cover"`, `"chapter 1"`, `"chapter 01"`, `"track 1"`, `"track 01"`), discard `raw_title` and fall back to: (a) `album` — **only** when non-empty, not `"Unknown Album"`, not a chapter-0 trap, and **not** equal (case-insensitive) to the extracted `series` name or `parent_dir` — else (b) cleaned filename stem (`clean_fallback_title`). *(Builder-check call: prevents Audible/`.m4b` files that put the series name in `album` from overwriting a rescued book title like `This Inevitable Ruin`.)*
     - **Leading index cleanup:** Strip leading book-number prefixes from display titles derived from filenames (e.g., `"1 Dungeon Crawler Carl"` → `"Dungeon Crawler Carl"`, `"05 - The Butcher's Masquerade"` → `"The Butcher's Masquerade"`).
     - **Subtitle & inline series cleanup:** When the title contains `: ` or ` - ` followed by either an inline series indicator (`Dungeon Crawler Carl, Book 7`, `Book 7`, `#7`) or a clear tagline (`A LitRPG...`, `Unabridged`, `A Novel`), extract the series/index and store non-redundant descriptive tail text in `subtitle` so the primary `title` stays crisp (e.g., `title = "This Inevitable Ruin"`, `series = Some("Dungeon Crawler Carl")`, `series_index = Some(7.0)`). Preserve genuine colon titles that do not match series/tagline patterns.
4. **Series & book-number extraction cascade:**
   - **Priority 1 — Embedded tags:**
     - MP4 (`mp4ameta` / `lofty`): freeform iTunes atoms `SERIES` / `SERIES-PART`, Apple `mvnm` (Movement Name) / `mvin` (Movement Index), `©grp` (Grouping) when paired with index, `trkn` (`track_no`) as index fallback when series name is present.
     - ID3 / Vorbis (`lofty`): `ItemKey::Movement`, `ItemKey::MovementNumber`, `TXXX:SERIES` / `TXXX:SERIES-PART`, `ItemKey::ContentGroup`.
   - **Priority 2 — Inline patterns** (checked on raw title, filename stem, and album tag):
     - Patterns: `(<Series>, Book <N>)`, `(<Series> #<N>)`, `: <Series>, Book <N>`, `<Series>, Book <N>`, `<Series> Book <N>`, `<Series> #<N>`, supporting decimals (`2.5`) and `Part <N>` / `Vol. <N>`.
   - **Priority 3 — Leading filename number + parent directory:**
     - Leading number regex: `^(\d{1,3}(?:\.\d+)?)\s*[-–._ )]+\s*(.+)` (guards against 4-digit years like `1984` / `2024` by requiring parsed index `< 500`).
     - If `series` is still `None` and `parent_dir` is non-generic (excluding `"audiobooks"`, `"books"`, `"downloads"`, `"music"`, `"media"`, `"android mediastore"`, `"podcasts"`), clean `parent_dir` (stripping trailing genre/format tags like `"A LitRPG..."`, `"[Unabridged]"`) to derive a candidate `series` **only when** all of the following guards pass: *(Builder-check call: prevents standalone books and author folders from becoming fake series.)*
       - The audiobook either has `>= 2` audiobook siblings in that `parent_dir` **or** has an extracted `series_index` (from filename/tag).
       - The cleaned `parent_dir` does **not** match `artist` (case-insensitive) and does **not** match the book's own cleaned `title` (case-insensitive).
   - **Priority 4 — Sibling folder reconciliation pass (per scan, grouped by `parent_dir`):**
     - After parsing files in a folder, for each non-empty `parent_dir` containing `>= 2` audiobooks: if any sibling extracted a clean canonical series name (e.g., `"Dungeon Crawler Carl"` from Book 7's inline tag) that is a case-insensitive prefix of other siblings' `parent_dir`-derived series names (e.g., `"Dungeon Crawler Carl A LitRPGG..."`), normalize all siblings in that `parent_dir` to the shortest canonical series name!
     - Result on the real-world *Dungeon Crawler Carl* folder: all 7 files (`.m4b` books 1–4, 6–7 + `.m4a` book 5) land in **one** series `"Dungeon Crawler Carl"` with `series_index = 1..7` and clean full titles.

### 5.4 Adaptive Shell & UX Architecture (`src/`)

All 5 screens follow the Stitch Canvas reference (`projects/11512235497483047863`).

1. **Adaptive Library Mode (`src/store/useMarcyStore.ts`, `src/utils/audiobooks.ts`):**
   - Persist `libraryModePref: "auto" | "hybrid" | "audiobooks-only"` in `localStorage` (`marcy:pref:libraryMode`, default `"auto"`).
   - Compute `effectiveAudiobookOnly`:
     - `"audiobooks-only"` → `true`
     - `"hybrid"` → `false`
     - `"auto"` → `audiobookCount > 0 && musicCount === 0`
   - Expose a 3-way segmented control (`Auto | Music & Books | Books Only`) inside **Folders & Storage**.
   - **Automatic one-time stale-metadata upgrade:** After `refreshLibrary()` finishes on startup, if any track has `metadataVersion < 1` and a scan is not already running, trigger `rescanAll()` once per session (guarded by a module/store ref) with a subtle status toast `"Updating audiobook library metadata…"`.
2. **Navigation (`BottomNav.tsx`, `Sidebar.tsx`, `useMarcyStore.ts`):**
   - **Mobile `BottomNav.tsx`:**
     - Hybrid mode: `Home | Search | Your Library` (unchanged).
     - Audiobook-Only mode: `Home | Books | Search`. Tapping `Books` opens `route = "library"`, `libraryTab = "audiobooks"` (and clears active series/author drilldowns if already on Books).
   - **Desktop `Sidebar.tsx`:**
     - Audiobook-Only mode: hides empty music actions (`True Shuffle All`, `Import from Spotify`, `Liked Songs`, `Playlists`, `Songs`, `Albums`, `Artists`) and shows `Home`, `Books`, `Search`, `All Books`, `Series`, `Authors`, `Folders & Storage`, `10-Band EQ & Speed`, and `Rescan Folders`.
     - Hybrid mode: keeps all music features and promotes `Audiobooks` directly below `Playlists` in `Browse Library`.
   - **Navigation state & Android back stack (`useMarcyStore.ts`):**
     - Add `audiobookSubTab: "all" | "series" | "authors"` (default `"all"`), `selectedSeries: string | null`, and `selectedAudiobookAuthor: string | null` to store state and `NavSnapshot`.
     - Wire `selectedSeries` and `selectedAudiobookAuthor` into `clearDrilldown()` and `handleBack()` so Android hardware back cleanly pops from Series Detail / Author Detail back to the previous tab.
3. **Home Screen (`HomePage.tsx`):**
   - **Audiobook-Only mode (Stitch Screen 1):**
     - Hides redundant `All | Music | Audiobooks` filter pills.
     - Header right actions: Car Mode, EQ/Speed, and a direct `Folders` icon button (plus Rescan).
     - **Continue Listening:** Expanded hero card for active audiobook(s) showing `Book N` pill (when in a series), full wrapping title, author, crimson progress bar, `Ch. XX · speed · remaining left · %`, prominent crimson `Resume` button, and `Chapters` button.
     - **Your Series:** Cards for detected series (`Dungeon Crawler Carl · Matt Dinniman · 7 books · Book 1 in progress`) tapping directly into Series Detail.
     - **Up Next in Your Library:** 2-column (mobile) / multi-column (desktop) shelf of upcoming books (next unread books in active series first, then remaining unstarted books in series order) with an `All N` button jumping straight to `Books`. Unread books are never hidden once a book is started.
   - **Hybrid mode:**
     - Preserves existing music quick tiles, folder playlists, and recently played.
     - Enhances audiobook sections when `filter === "audiobooks"` (and ensures *Continue Listening* doesn't hide unread books when switching to the `Audiobooks` filter pill).
4. **Upgraded Audiobook Library (`LibraryPage.tsx` + `src/components/library/AudiobookLibraryView.tsx`):**
   - **Hybrid chip bar:** Reorder chips to `Playlists | Audiobooks | Songs | Albums | Artists | Folders` so `Audiobooks` is immediately visible without horizontal scrolling. Fix the pre-existing `Songs` tab `<select>` binding (`value={audiobookSort}` → `value={songSort}`).
   - **Audiobook-Only header (Stitch Screens 2–3):** Title `"Your Books"`, top-right `Folders` and `Rescan` pill buttons (tapping `Folders` opens the Folders & Storage view with a `< Back to Books` header), hiding the music chip row.
   - **Sub-tabs (`All Books` | `Series` | `Authors`):** Underlined tab bar with `#EF4444` active indicator, shared across both Audiobook-Only and Hybrid modes.
   - **`All Books` sub-tab (Stitch Screens 2 & 5):**
     - Search filter (`"Filter audiobooks..."`, matching title, subtitle, series, author) + Sort select: `Series Order` *(default)*, `Author`, `Title A–Z`, `Recently Added`, `Duration`.
     - Under `Series Order` (and `Author`), group books cleanly under clickable series headers (`Dungeon Crawler Carl · Matt Dinniman · 7 books`) followed by `Standalone Books`, ordered by `seriesIndex ASC NULLS LAST, trackNo ASC NULLS LAST, title COLLATE NOCASE ASC`.
     - **Card hierarchy:** Remove `line-clamp-2` truncation so full titles wrap cleanly. Every book displays its real cover art (`TrackArtwork`), `#N` badge when part of a series, and optional subtitle. **In-progress books** render as expanded cards (progress bar, `Ch. XX · % · duration · speed`, `Resume` + `Chapters` + `•••`); **unstarted books** render as compact scannable rows (artwork, `#N` badge, full wrapping title, chapters · duration, Chapters icon, `•••` icon, Play circle) so 4–5 books fit comfortably on screen.
   - **`Series` sub-tab (Stitch Screen 3):**
     - Stacked/mosaic cover cards for each series showing series title, author, book count, total duration, and progress summary (`On Book 1 (2%)`, `Not started`, or `Completed`), followed by a `Standalone Books` section.
   - **Series Detail drill-down (Stitch Screen 4):**
     - Sticky `< Series` top bar, crimson-to-black gradient hero with cover artwork, full series title, author, `N books · Xh total`, full-width crimson primary CTA (`Continue Book N` or `Start Book 1`), and ordered `Book 1`–`Book N` list with status pills (`In Progress · 2%`, `Up Next`, `Completed`) and Play / Chapters / `•••` actions.
   - **`Authors` sub-tab & Author Detail:**
     - Aggregated exclusively from `mediaType === "audiobook"` tracks (isolated from music `artists`), showing author name, series count + book count + total hours; tapping opens Author Detail listing their series cards and books in reading order.
5. **Context Menu & Search (`TrackActionMenu.tsx`, `SearchPage.tsx`):**
   - **`TrackActionMenu.tsx`:** Add a `"Move to Audiobooks"` / `"Move to Music"` action (calling `setTrackMediaType`) plus show `Series` and `Book #` inside `Track Details` when present.
   - **`SearchPage.tsx`:** In Audiobook-Only mode, update placeholder to `"Search audiobooks, series, or authors..."` and replace music `Browse All` tiles with `All Books | Series | Authors | Folders`. In both modes, surface client-side matching **Series** cards (tapping opens Series Detail) alongside FTS5 audiobook hits with series/book badges and unwrapped titles.

---

## 6. Left to the Builder

- Exact Tailwind utility classes, responsive desktop grid column counts (`md:` / `lg:`), and animation polish (matching the Stitch mobile screens closely on `< 768px`).
- Extracting shared audiobook grouping/sorting logic into `src/utils/audiobooks.ts` and decomposing the new Audiobook Library views into clean component files (`src/components/library/AudiobookLibraryView.tsx`, `SeriesDetailView.tsx`, `AudiobookAuthorView.tsx`) to keep `LibraryPage.tsx` maintainable.
- Exact Rust unit test fixtures and frontend test coverage for title rescue, series extraction, sibling normalization, `.m4a` classification, and v3 → v4 migration.
