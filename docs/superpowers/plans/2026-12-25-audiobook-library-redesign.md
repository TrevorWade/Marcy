# Marcy Audiobook Library & Adaptive Shell Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix audiobook detection, title rescue, and series ordering across Rust/SQLite/Android, and ship an adaptive OLED-crimson Audiobook Library (`All Books | Series | Authors`, Series Detail, and Audiobook-Only auto-adaptation) matching the approved Stitch designs.

**Architecture:** Migrate SQLite from v3 to v4 to store first-class series, subtitle, parent-directory, media-type override, scanned folder-kind, and metadata-version fields indexed in FTS5; upgrade the Android Kotlin plugin and Rust scanner for multi-signal audiobook detection, title rescue, and sibling-reconciled series extraction; then build shared TypeScript audiobook grouping utilities and an adaptive React/Zustand shell that simplifies navigation when `musicCount === 0` while upgrading the Audiobook Library for hybrid users too.

**Tech Stack:** Tauri v2, Rust (`rusqlite`, `lofty`, `mp4ameta`, `serde`), Android Kotlin (`DocumentsContract`, `MediaStore`, `DocumentFile`), React 19, TypeScript 5.8, Tailwind CSS v4, Zustand 5, Node.js 26 built-in test runner (`node --test`).

**Spec:** `docs/superpowers/specs/2026-12-25-audiobook-library-redesign-design.md`  
**Visual Reference:** Stitch Canvas `projects/11512235497483047863` (5 mobile `390×884` screens)

## Global Constraints

- SQLite `Database.conn` is a non-reentrant `Mutex<Connection>`: drop the lock guard before calling nested `Database` helpers (`reclassify_folder_tracks`, `rebuild_search_index`, `get_track`).
- `PRAGMA foreign_keys = ON` and row-ID stability on `tracks.uri`: `ON CONFLICT(uri) DO UPDATE` must preserve `tracks.id` so `audiobook_progress` and `bookmarks` are never orphaned on upgrade or rescan.
- Codec boundary: `.aac` is indexed on both Desktop and Android; `.opus` is indexed on Android only (`MarcyAudioPlugin.kt`) and excluded from Desktop `SUPPORTED_EXTS` (`src-tauri/src/scanner/mod.rs`) because `symphonia` 0.5 has no Opus decoder enabled.
- UI invariants: keep `usePlaybackClockStore` isolated from `useMarcyStore`; preserve `useDialogFocusTrap` LIFO stack, `z-index` layering, Android `handleBack()` dismissal priority, hybrid mobile bottom nav order (`Home | Search | Your Library`), and OLED obsidian/crimson palette (`#000000`, `#110C0D`, `#140E10`, `#161012`, `#221215`, `#2A1619`, `#991B1B`, `#B91C1C`, `#EF4444`, `#F87171`).
- Verification commands (Windows PowerShell 5.1): `npm.cmd run build` (exit 0, max chunk `< 500 kB`), `node --test scripts/tests/audiobooks.test.mjs`, `cargo test --offline --lib --manifest-path src-tauri/Cargo.toml`, `cargo clippy --offline --lib --manifest-path src-tauri/Cargo.toml`, and Android Kotlin release compile (`.\gradlew.bat :tauri-plugin-marcy-audio:compileReleaseKotlin --no-daemon --offline`).

## Review Focus

1. **Infinite re-parse loop on multi-signal audiobooks inside `Music`/MediaStore folders:** A `.m4a` audiobook in a `music` folder must skip cleanly on subsequent rescans when `mtime`, `size_bytes`, `lrc_uri`, `scanned_folder_kind`, and `metadata_version` are unchanged (pinned in Task 3).
2. **4-digit years & genuine colon titles corrupted by regexes:** Filenames/titles like `1984.m4b` or `Star Wars: Heir to the Empire.m4b` must not lose their title or get a bogus series index `1984` (pinned in Task 3).
3. **v3 → v4 migration + stale rescan preserving user progress/bookmarks:** Upgrading an existing v3 DB and upserting unchanged URIs must keep `tracks.id`, `audiobook_progress`, and `bookmarks` intact (pinned in Task 1).
4. **Adaptive mode transitions & zero-book edge cases:** Switching `libraryModePref` (`auto` / `hybrid` / `audiobooks-only`) or moving the last audiobook back to Music must cleanly resolve `effectiveAudiobookOnly` without stranding navigation (pinned in Task 4).
5. **Mixed series numbering, decimal novellas (`2.5`), and completion cutoff (`>= 98%` or last 60 s):** Series sorting must order `1 < 2 < 2.5 < 3 < null`, and `"Up Next"` must skip `"completed"` books even when more than 10 books have saved progress (pinned in Task 4).

---

### Task 1: SQLite Schema v4, DB Models, Fingerprints, FTS5 & Track Reclassification IPC

**Files:**
- Modify: `src-tauri/src/db/schema.rs`
- Modify: `src-tauri/src/db/models.rs`
- Modify: `src-tauri/src/db/mod.rs`
- Modify: `src-tauri/src/lib.rs`
- Modify: `src/api/library.ts`

**Interfaces:**
- Produces (Rust `crate::db`):
  - `pub const CURRENT_METADATA_VERSION: i32 = 1;`
  - `TrackRecord` fields added: `series: Option<String>`, `series_index: Option<f64>`, `subtitle: Option<String>`, `parent_dir: Option<String>`, `media_type_override: Option<MediaType>`, `metadata_version: i32`
  - `NewTrackInput` fields added: `series: Option<String>`, `series_index: Option<f64>`, `subtitle: Option<String>`, `parent_dir: Option<String>`, `scanned_folder_kind: FolderKind`, `metadata_version: i32`
  - `FileFingerprint`: `(i64, u64, Option<String>, Option<String>, Option<MediaType>, i32)` = `(mtime, size_bytes, lrc_uri, scanned_folder_kind, media_type_override, metadata_version)`
  - `Database::set_track_media_type(&self, track_id: i64, media_type: MediaType) -> Result<TrackRecord, String>`
  - Tauri command `set_track_media_type(track_id: i64, media_type: MediaType) -> Result<TrackRecord, String>`
- Produces (TypeScript `src/api/library.ts`):
  - `TrackRecord` fields: `series: string | null`, `seriesIndex: number | null`, `subtitle: string | null`, `parentDir: string | null`, `mediaTypeOverride: MediaType | null`, `metadataVersion: number`
  - `setTrackMediaType(trackId: number, mediaType: MediaType): Promise<TrackRecord>`

- [ ] **Step 1: Write failing Rust unit tests in `src-tauri/src/db/mod.rs`**

Add 4 tests inside `mod tests` in `src-tauri/src/db/mod.rs`:
- `schema_v3_migrates_to_v4_preserving_progress_and_bookmarks`: creates an in-memory v3 `tracks` + `audiobook_progress` + `bookmarks` DB (`PRAGMA user_version = 3`), runs `schema::initialize_schema(&conn)`, verifies `PRAGMA user_version == 4`, verifies the 7 new columns (`series`, `series_index`, `subtitle`, `parent_dir`, `media_type_override`, `metadata_version`, `scanned_folder_kind`) exist with `metadata_version == 0`, then upserts the same `uri` via `upsert_track_with_chapters` and asserts `track.id`, `audiobook_progress`, and `bookmarks` are preserved.
- `set_track_media_type_sets_override_surviving_reclassify_and_upsert`: inserts a music track, calls `set_track_media_type(id, MediaType::Audiobook)`, verifies `media_type == Audiobook` and `media_type_override == Some(Audiobook)`, then runs `reclassify_folder_tracks(folder_id, FolderKind::Music)` and `upsert_track_with_chapters` with `media_type: MediaType::Music`, asserting the track stays `Audiobook`.
- `set_folder_kind_reclassifies_unpinned_and_resets_metadata_version`: inserts a track with `metadata_version = CURRENT_METADATA_VERSION`, calls `set_folder_kind`, asserts unpinned tracks have `metadata_version == 0` in `get_folder_file_fingerprints` while pinned (`media_type_override IS NOT NULL`) tracks keep their media type.
- `fts5_search_matches_audiobooks_by_series_and_subtitle`: upserts a book titled `"This Inevitable Ruin"` with `series: Some("Dungeon Crawler Carl")` and `subtitle: Some("Book 7")`, runs `rebuild_search_index()`, and asserts `search_grouped("Dungeon Crawler")` returns that audiobook.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --offline --lib --manifest-path src-tauri/Cargo.toml schema_v3_migrates_to_v4`
Expected: FAIL to compile (missing fields/methods).

- [ ] **Step 3: Implement schema v4 migration, models, DB methods, and IPC**

- `src-tauri/src/db/schema.rs`: add `series TEXT`, `series_index REAL`, `subtitle TEXT`, `parent_dir TEXT`, `media_type_override TEXT CHECK (media_type_override IS NULL OR media_type_override IN ('music', 'audiobook'))`, `metadata_version INTEGER NOT NULL DEFAULT 0`, `scanned_folder_kind TEXT` to initial `tracks` DDL, add `idx_tracks_series`, and add idempotent `if user_version < 4` migration checking `PRAGMA table_info(tracks)` before each `ALTER TABLE` and updating `PRAGMA user_version = 4`.
- `src-tauri/src/db/models.rs`: export `pub const CURRENT_METADATA_VERSION: i32 = 1;` and add the new fields to `TrackRecord` and `NewTrackInput`.
- `src-tauri/src/db/mod.rs`:
  - Update `row_to_track`, `TRACK_SELECT_SQL`, and the two inline `SELECT` queries in `list_recently_played` (line ~894) and `list_recent_audiobooks` (line ~976) to select all new columns.
  - Update `FileFingerprint` and `get_folder_file_fingerprints`.
  - Update `upsert_track_with_chapters` so `ON CONFLICT(uri) DO UPDATE` sets `media_type = COALESCE(tracks.media_type_override, excluded.media_type)` and persists `series`, `series_index`, `subtitle`, `parent_dir`, `scanned_folder_kind`, and `metadata_version`.
  - Update `reclassify_folder_tracks` to filter `WHERE folder_id = ?1 AND media_type_override IS NULL` and reset `metadata_version = 0` on affected unpinned rows (and in `set_folder_kind`, reset `metadata_version = 0` for all unpinned rows in the folder so the next scan re-evaluates multi-signal detection).
  - Add `Database::set_track_media_type(&self, track_id: i64, media_type: MediaType) -> Result<TrackRecord, String>` (drop mutex guard before calling `rebuild_search_index()` and `get_track(track_id)`).
  - Update `rebuild_search_index` so `tracks` inserts `TRIM(COALESCE(series, '') || ' ' || COALESCE(subtitle, '') || ' ' || album)` into the `album` column of `search_fts`.
  - Update existing `NewTrackInput` literals in `db/mod.rs` tests and `scanner/mod.rs` (temporarily passing `None`/`CURRENT_METADATA_VERSION` in `scanner/mod.rs` so the crate compiles cleanly).
- `src-tauri/src/lib.rs`: add `#[tauri::command] async fn set_track_media_type(...)` emitting `marcy://library-updated`, and register it in `tauri::generate_handler!`.
- `src/api/library.ts`: extend `TrackRecord` and export `setTrackMediaType`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --offline --lib --manifest-path src-tauri/Cargo.toml`
Expected: PASS (all existing + 4 new tests green).

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/src/db/schema.rs src-tauri/src/db/models.rs src-tauri/src/db/mod.rs src-tauri/src/lib.rs src-tauri/src/scanner/mod.rs src/api/library.ts
git commit -m "feat(db): migrate schema to v4 with audiobook series metadata and media override"
```

---

### Task 2: Android Kotlin Plugin — Extensions, SAF `parentDir`, and MediaStore `IS_AUDIOBOOK` / `RELATIVE_PATH`

**Files:**
- Modify: `crates/tauri-plugin-marcy-audio/src/models.rs`
- Modify: `crates/tauri-plugin-marcy-audio/android/src/main/java/com/marcy/audio/MarcyAudioPlugin.kt`

**Interfaces:**
- Produces (Rust `tauri_plugin_marcy_audio::models`):
  - `RawFileEntry`: adds `#[serde(default)] pub parent_dir: Option<String>`
  - `AudioFileEntry`: adds `#[serde(default)] pub is_audiobook: bool` and `#[serde(default)] pub parent_dir: Option<String>`
- Produces (Kotlin `MarcyAudioPlugin`):
  - `audioExtensions` includes `"opus"` and `"aac"`
  - `listFolderEntries` emits `"parentDir"` per entry
  - `scanMediaStoreAudio` queries `IS_AUDIOBOOK` & `RELATIVE_PATH` on API 29+ and emits `"isAudiobook"` and `"parentDir"`

- [ ] **Step 1: Write failing Rust deserialization test in `crates/tauri-plugin-marcy-audio/src/models.rs`**

Add a `#[cfg(test)] mod tests` asserting:
- `RawFileEntry` deserializes both with `"parentDir": "Dungeon Crawler Carl"` and without `"parentDir"` (defaults to `None`).
- `AudioFileEntry` deserializes both with `"isAudiobook": true, "parentDir": "DCC"` and without those keys (defaults to `false`, `None`).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --offline --manifest-path crates/tauri-plugin-marcy-audio/Cargo.toml`
Expected: FAIL to compile (`parent_dir` / `is_audiobook` missing).

- [ ] **Step 3: Update `models.rs` and `MarcyAudioPlugin.kt`**

- `crates/tauri-plugin-marcy-audio/src/models.rs`: add `#[serde(default)] pub parent_dir: Option<String>` to `RawFileEntry` and `#[serde(default)] pub is_audiobook: bool`, `#[serde(default)] pub parent_dir: Option<String>` to `AudioFileEntry`.
- `MarcyAudioPlugin.kt`:
  - Expand `audioExtensions` to `setOf("mp3", "flac", "ogg", "opus", "wav", "m4a", "m4b", "mp4", "aac")`.
  - In `listFolderEntries`, resolve root folder display name via `DocumentFile.fromTreeUri(activity, treeUri)?.name` and pass `parentDirName: String?` recursively through `collectRawEntriesFast` (tracking subdirectory display name alongside `subDirs` docId!) and `collectRawEntries`, emitting `"parentDir"` when non-blank.
  - In `scanMediaStoreAudio`, on `Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q`, include `MediaStore.Audio.Media.IS_AUDIOBOOK` and `MediaStore.Audio.Media.RELATIVE_PATH` in `projection`; extract `isAudiobook` (`!= 0`) and last non-empty path segment of `RELATIVE_PATH` as `parentDir`; emit `"isAudiobook"`, `"parentDir"`, and set `"mediaType"` to `"audiobook"` when `isAudiobook || isAudiobookFile(fileName, ext)`.

- [ ] **Step 4: Run Rust tests and Android Kotlin release compile**

Run:
```powershell
cargo test --offline --manifest-path crates/tauri-plugin-marcy-audio/Cargo.toml
$env:JAVA_HOME = "C:\Program Files\Android\Android Studio\jbr"
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
$env:NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\27.3.13750724"
Push-Location src-tauri\gen\android
.\gradlew.bat :tauri-plugin-marcy-audio:compileReleaseKotlin --no-daemon --offline
Pop-Location
```
Expected: Both exit 0 with tests passing.

- [ ] **Step 5: Commit**

```powershell
git add crates/tauri-plugin-marcy-audio/src/models.rs crates/tauri-plugin-marcy-audio/android/src/main/java/com/marcy/audio/MarcyAudioPlugin.kt
git commit -m "feat(android): report parentDir, IS_AUDIOBOOK, and opus/aac from Kotlin scanner"
```

---

### Task 3: Smart Scanner — Multi-Signal Detection, Title Rescue, Series Extraction & Sibling Reconciliation

**Files:**
- Create: `src-tauri/src/scanner/metadata.rs`
- Modify: `src-tauri/src/scanner/mod.rs`

**Interfaces:**
- Consumes: Task 1 `NewTrackInput`, `FileFingerprint`, `CURRENT_METADATA_VERSION`; Task 2 `RawFileEntry.parent_dir`, `AudioFileEntry.{is_audiobook, parent_dir}`.
- Produces (`src-tauri/src/scanner/metadata.rs`):
  - `pub struct AudioSignals { pub folder_kind: FolderKind, pub file_name: String, pub parent_dir: Option<String>, pub sibling_has_audiobook: bool, pub is_mediastore_audiobook: bool, pub mp4_media_type_is_audiobook: bool, pub genre: Option<String>, pub chapter_count: usize, pub duration_ms: u64 }`
  - `pub fn resolve_audiobook_media_type(signals: &AudioSignals) -> MediaType`
  - `pub struct CleanedBookMeta { pub title: String, pub subtitle: Option<String>, pub series: Option<String>, pub series_index: Option<f64> }`
  - `pub fn clean_audiobook_metadata(raw_title: &str, album: &str, artist: &str, file_name: &str, parent_dir: Option<&str>, chapters: &[NewChapterInput], tag_series: Option<&str>, tag_series_index: Option<f64>, track_no: Option<u32>, sibling_audiobook_count: usize) -> CleanedBookMeta`
  - `pub fn reconcile_folder_series(tracks: &mut [NewTrackInput])`

- [ ] **Step 1: Write failing unit tests in `src-tauri/src/scanner/metadata.rs` and `src-tauri/src/scanner/mod.rs`**

Add unit tests pinning all spec rules and Review Focus items 1 & 2:
- `multi_signal_detects_m4a_audiobook_with_sibling_m4b_or_chapters`: asserts `.m4a` inside `FolderKind::Music` classifies as `Audiobook` when `chapter_count >= 2`, OR `mp4_media_type_is_audiobook`, OR `is_mediastore_audiobook`, OR `genre` contains `"audiobook"`, OR (`duration_ms >= 2_700_000` and `sibling_has_audiobook == true`), while a 3-minute `.m4a` song stays `Music`.
- `title_rescue_ignores_opening_credits_and_series_named_album`: asserts when `raw_title == "Opening Credits"` (matching `chapters[0].title`), `album == "Dungeon Crawler Carl"` (same as extracted series), and `file_name == "This Inevitable Ruin: Dungeon Crawler Carl, Book 7 [Unabridged].m4b"`, result is `title == "This Inevitable Ruin"`, `series == Some("Dungeon Crawler Carl")`, `series_index == Some(7.0)`.
- `series_extraction_handles_dcc_folder_numbers_and_book_7_reconciliation`: runs all 7 real DCC filenames (`1 Dungeon Crawler Carl.m4b` .. `5 The Butcher's Masquerade.m4a`, `6 The Eye of the Bedlam Bride.m4b`, `This Inevitable Ruin: Dungeon Crawler Carl, Book 7.m4b`) under `parent_dir = Some("Dungeon Crawler Carl A LitRPGG...")` through `clean_audiobook_metadata` + `reconcile_folder_series`, asserting every book gets `series == Some("Dungeon Crawler Carl")` and exact `series_index` `1.0..=7.0` with clean titles.
- `parent_dir_guards_prevent_standalone_and_author_folders_becoming_series`: asserts `Audiobooks/Project Hail Mary/Project Hail Mary.m4b` (1 file, `parent_dir == title`) and `Audiobooks/Andy Weir/The Martian.m4b` + `Project Hail Mary.m4b` (`parent_dir == artist`) both keep `series == None`.
- `leading_number_ignores_four_digit_years_like_1984`: asserts `"1984.m4b"` keeps `title == "1984"`, `series_index == None`, and `"Star Wars: Heir to the Empire.m4b"` preserves its colon title.
- `incremental_scan_skips_multi_signal_audiobook_in_music_folder_without_reparse_loop` (in `scanner/mod.rs`): scans a `FolderKind::Music` temp directory containing an `.m4b` + a long `.wav` (or `.m4a` stub), rescans immediately, and asserts `skipped_unchanged == total` and `scanned_files == 0`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --offline --lib --manifest-path src-tauri/Cargo.toml scanner::`
Expected: FAIL to compile (`metadata` module missing).

- [ ] **Step 3: Implement `src-tauri/src/scanner/metadata.rs` and wire into `src-tauri/src/scanner/mod.rs`**

- Create `src-tauri/src/scanner/metadata.rs` implementing:
  - `resolve_audiobook_media_type` per Spec §5.3.2.
  - `clean_audiobook_metadata` executing series/index extraction cascade (Priority 1 embedded tags → Priority 2 inline patterns `Book N` / `#N` / `Part N` / `Vol. N` including decimals `2.5` → Priority 3 leading filename index `< 500` + guarded `parent_dir` inference) **before** chapter-0 title rescue (`"opening credits"`, `"intro"`, `"introduction"`, `"prologue"`, `"title"`, `"cover"`, `"chapter 1"`, `"chapter 01"`, `"track 1"`, `"track 01"`, or matching `chapters[0].title`), skipping `album` fallback when `album` matches extracted `series` or `parent_dir`, stripping leading book numbers, and splitting series/tagline subtitles while preserving genuine colon titles.
  - `reconcile_folder_series` normalizing sibling tracks in the same `parent_dir` to the shortest canonical extracted series name when it is a case-insensitive prefix of sibling folder-derived series names.
- Update `src-tauri/src/scanner/mod.rs`:
  - Expand desktop `SUPPORTED_EXTS` to `&["mp3", "flac", "ogg", "wav", "m4a", "m4b", "mp4", "aac"]`.
  - Extract embedded MP4 `stik == 2` (`mp4ameta::MediaType::Audiobook`), MP4 freeform `SERIES` / `SERIES-PART`, `mvnm`/`mvin`, `©grp`, genre (`lofty` / `mp4ameta`), and ID3/Vorbis `Movement`/`MovementNumber`/`ContentGroup`/`TXXX:SERIES`/`SERIES-PART` in `parse_audio_stream`.
  - Pre-pass `audio_entries` per scan (`scan_desktop_directory_inner`, `scan_android_saf_folder`, `import_mediastore_music`) to compute per-`parent_dir` counts (`sibling_has_audiobook`, `sibling_audiobook_count`), update fingerprint skip check to `(mtime, size_bytes, lrc_uri, scanned_folder_kind == Some(folder_kind.as_str()), metadata_version == CURRENT_METADATA_VERSION)`, collect parsed/existing folder tracks for `reconcile_folder_series`, and stamp `metadata_version: CURRENT_METADATA_VERSION` + `scanned_folder_kind: folder_kind`.

- [ ] **Step 4: Run Rust tests and clippy**

Run:
```powershell
cargo test --offline --lib --manifest-path src-tauri/Cargo.toml
cargo clippy --offline --lib --manifest-path src-tauri/Cargo.toml
```
Expected: All Rust tests pass (including all 6 new scanner tests) with no new clippy warnings.

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/src/scanner/metadata.rs src-tauri/src/scanner/mod.rs
git commit -m "feat(scanner): add multi-signal audiobook detection, title rescue, and series extraction"
```

---

### Task 4: Audiobook Utilities & Adaptive Store State (`src/utils/audiobooks.ts` & `src/store/useMarcyStore.ts`)

**Files:**
- Create: `src/utils/audiobooks.ts`
- Create: `scripts/tests/audiobooks.test.mjs`
- Modify: `src/store/useMarcyStore.ts`

**Interfaces:**
- Consumes: Task 1 `TrackRecord` fields (`series`, `seriesIndex`, `subtitle`, `parentDir`, `mediaTypeOverride`, `metadataVersion`) and `setTrackMediaType`.
- Produces (`src/utils/audiobooks.ts`):
  - `export type LibraryModePref = "auto" | "hybrid" | "audiobooks-only";`
  - `export type AudiobookSubTab = "all" | "series" | "authors";`
  - `export type AudiobookSortMode = "series" | "artist" | "title" | "recent" | "duration";`
  - `export type AudiobookStatus = "not-started" | "in-progress" | "completed";`
  - `export interface AudiobookSeriesGroup { name: string; author: string; books: TrackRecord[]; totalDurationMs: number; artHashes: string[]; activeBook: TrackRecord | null; completedCount: number; progressPct: number; }`
  - `export interface AudiobookAuthorGroup { name: string; books: TrackRecord[]; seriesNames: string[]; totalDurationMs: number; artHash: string | null; }`
  - `export function getEffectiveAudiobookOnly(pref: LibraryModePref, musicCount: number, audiobookCount: number): boolean`
  - `export function getAudiobookStatus(book: TrackRecord, progress: AudiobookProgress | undefined): AudiobookStatus`
  - `export function compareAudiobooksSeriesOrder(a: TrackRecord, b: TrackRecord): number`
  - `export function groupAudiobooksBySeries(books: TrackRecord[], progressById: Map<number, AudiobookProgress>): { series: AudiobookSeriesGroup[]; standalone: TrackRecord[] }`
  - `export function groupAudiobooksByAuthor(books: TrackRecord[]): AudiobookAuthorGroup[]`
  - `export function deriveUpNextBooks(books: TrackRecord[], recentBooks: RecentAudiobook[], progressById: Map<number, AudiobookProgress>, limit?: number): TrackRecord[]`
- Produces (`src/store/useMarcyStore.ts`):
  - State: `audiobookCount: number`, `libraryModePref: LibraryModePref`, `audiobookSubTab: AudiobookSubTab`, `selectedSeries: string | null`, `selectedAudiobookAuthor: string | null`
  - Actions: `setLibraryModePref`, `setAudiobookSubTab`, `openSeries`, `openAudiobookAuthor`, `openBooksHome` (navigates to `library` + `audiobooks` clearing drilldowns), `setTrackMediaType`

- [ ] **Step 1: Write failing Node unit tests in `scripts/tests/audiobooks.test.mjs`**

Test all Review Focus items 4 & 5 plus core helpers using `node:test` and `node:assert/strict` importing `../../src/utils/audiobooks.ts`:
- `getEffectiveAudiobookOnly`: tests `"auto"` with `(0, 7) -> true`, `(5, 7) -> false`, `(0, 0) -> false`, `"audiobooks-only"` with `(5, 0) -> true`, `"hybrid"` with `(0, 7) -> false`.
- `getAudiobookStatus`: tests unstarted (`undefined` / `positionMs === 0`), in-progress (`50%`), completed at `>= 98%`, completed within last 60 s on a >5 min book, and NOT completed at `duration - 30s` on a 2 min book (`< 98%`).
- `compareAudiobooksSeriesOrder` & `groupAudiobooksBySeries`: verifies `1`, `2`, `2.5`, `3`, `null` ordering inside a series, case-insensitive series grouping, `activeBook` selection (in-progress preferred, else first non-completed), and standalone separation.
- `deriveUpNextBooks`: verifies next unread book in an active series appears first, completed books are excluded, and remaining unstarted books follow in series order.

- [ ] **Step 2: Run test to verify it fails**

Run: `node --test scripts/tests/audiobooks.test.mjs`
Expected: FAIL (`Cannot find module '.../src/utils/audiobooks.ts'`).

- [ ] **Step 3: Implement `src/utils/audiobooks.ts` and update `src/store/useMarcyStore.ts`**

- Implement all exported types and pure functions in `src/utils/audiobooks.ts` (avoiding browser-only APIs so Node 26 runs it cleanly).
- Update `src/store/useMarcyStore.ts`:
  - Persist `libraryModePref` in `localStorage` under `"marcy:pref:libraryMode"` (default `"auto"`).
  - Track `audiobookCount` alongside `musicCount` in `refreshLibrary()`, bump `listRecentAudiobooks(200)` in `refreshLibrary()` and `refreshHomeRecents()`.
  - Add one-time session-guarded stale-metadata auto-rescan after initial `refreshLibrary()` completes: if `tracks.some(t => t.metadataVersion < 1)` and `!get().scanning`, trigger `rescanAll()` once with notice `"Updating audiobook library metadata…"`.
  - Add `audiobookSubTab`, `selectedSeries`, `selectedAudiobookAuthor` to state, `NavSnapshot`, `clearDrilldown()`, `setRoute()`, `setLibraryTab()`, and `handleBack()` (dismissing `selectedSeries` / `selectedAudiobookAuthor` cleanly on Android back).
  - Add `setTrackMediaType(trackId, mediaType)` calling API `setTrackMediaType` + `refreshLibrary()` + notice toast.
  - When `toggleFolderKind` completes, call `scanFolderById(folder.id)` after `setFolderKind` so multi-signal detection re-evaluates immediately (per Builder-check call #1).

- [ ] **Step 4: Run unit tests and TypeScript/Vite build**

Run:
```powershell
node --test scripts/tests/audiobooks.test.mjs
npm.cmd run build
```
Expected: All Node tests PASS and `npm.cmd run build` exits 0.

- [ ] **Step 5: Commit**

```powershell
git add src/utils/audiobooks.ts scripts/tests/audiobooks.test.mjs src/store/useMarcyStore.ts
git commit -m "feat(store): add audiobook series utilities, adaptive mode pref, and back-stack state"
```

---

### Task 5: Adaptive Navigation Shell (`BottomNav.tsx`, `Sidebar.tsx`, `TrackActionMenu.tsx`) & Folders Mode Override

**Files:**
- Modify: `src/components/layout/BottomNav.tsx`
- Modify: `src/components/layout/Sidebar.tsx`
- Modify: `src/components/common/TrackActionMenu.tsx`
- Modify: `src/pages/LibraryPage.tsx` (chip order, Songs `<select>` fix, Folders tab mode selector)

**Interfaces:**
- Consumes: Task 4 `getEffectiveAudiobookOnly`, `libraryModePref`, `setLibraryModePref`, `audiobookSubTab`, `setAudiobookSubTab`, `openBooksHome`, `setTrackMediaType`.

- [ ] **Step 1: Update `BottomNav.tsx` and `Sidebar.tsx` for adaptive navigation**

- `src/components/layout/BottomNav.tsx`:
  - Read `libraryModePref`, `musicCount`, `audiobookCount` and compute `audiobookOnly = getEffectiveAudiobookOnly(...)`.
  - When `!audiobookOnly`: keep exact hybrid tabs `Home | Search | Your Library`.
  - When `audiobookOnly`: render `Home | Books | Search` (using `BookOpen` icon for `Books`, active when `activeRoute === "library"`, tapping calls `openBooksHome()`).
- `src/components/layout/Sidebar.tsx`:
  - In `audiobookOnly` mode: hide `True Shuffle All`, `Import from Spotify`, `Liked Songs`, `Playlists`, `Songs`, `Albums`, `Artists`; render `Home | Books | Search` primary nav, `Your Books` shortcuts (`All Books`, `Series`, `Authors`, `Folders & Storage`), `10-Band EQ & Speed`, `Rescan Folders`, and `Audio & Car Events`.
  - In hybrid mode: keep all existing music items and move `Audiobooks` directly below `Playlists` in `Browse Library`.

- [ ] **Step 2: Update `TrackActionMenu.tsx` with reclassification & series details**

- Add a `"Move to Audiobooks"` / `"Move to Music"` button calling `setTrackMediaType(track.id, isBook ? "music" : "audiobook")` and closing the menu.
- Inside `Track Details`, display `Series` (`track.series`) and `Book` (`#${track.seriesIndex}`) when present.

- [ ] **Step 3: Update `LibraryPage.tsx` hybrid chips, Songs sort bug, and Folders mode selector**

- Reorder `CHIPS` to `Playlists | Audiobooks | Songs | Albums | Artists | Folders`.
- Fix the Songs tab `<select>` to bind `value={sortBy}` (not `value={audiobookSort}`).
- In the Folders & Storage view, add a `Library Layout` card with a 3-way segmented control (`Auto | Music & Books | Books Only`) wired to `libraryModePref` / `setLibraryModePref` (and when in `audiobookOnly` mode, render a `< Back to Books` top bar above Folders & Storage, hiding the `Import from Spotify` button).

- [ ] **Step 4: Run build and tests**

Run:
```powershell
npm.cmd run build
node --test scripts/tests/audiobooks.test.mjs
```
Expected: Exit 0, zero TypeScript errors.

- [ ] **Step 5: Commit**

```powershell
git add src/components/layout/BottomNav.tsx src/components/layout/Sidebar.tsx src/components/common/TrackActionMenu.tsx src/pages/LibraryPage.tsx
git commit -m "feat(nav): adapt bottom nav, sidebar, action menu, and folders for audiobook mode"
```

---

### Task 6: Upgraded Audiobook Library UI (`AudiobookLibraryView`, `SeriesDetailView`, `AudiobookAuthorView`)

**Files:**
- Create: `src/components/library/AudiobookLibraryView.tsx`
- Create: `src/components/library/SeriesDetailView.tsx`
- Create: `src/components/library/AudiobookAuthorView.tsx`
- Modify: `src/pages/LibraryPage.tsx`

**Interfaces:**
- Consumes: Task 4 `src/utils/audiobooks.ts` helpers & `useMarcyStore` (`audiobookSubTab`, `setAudiobookSubTab`, `selectedSeries`, `openSeries`, `selectedAudiobookAuthor`, `openAudiobookAuthor`, `clearDrilldown`, `recentBooks`, `playAudiobook`, `openChaptersForTrack`, `openTrackActionMenu`).
- Produces: Reusable audiobook browsing and drill-down views mounted by `LibraryPage.tsx` for both Audiobook-Only (`Your Books`) and Hybrid (`Your Library -> Audiobooks`) modes.

- [ ] **Step 1: Build `src/components/library/SeriesDetailView.tsx` (Stitch Screen 4)**

- Sticky top bar (`< Series` back button calling `clearDrilldown()`).
- Crimson-to-black gradient hero (`from-[#2E0B11] via-[#120608] to-black`) with cover artwork, full wrapping series title, author, `N books · Xh Ym total`, and full-width crimson primary CTA (`Continue Book N` or `Start Book 1`).
- Ordered `Book 1`–`Book N` list using `compareAudiobooksSeriesOrder`: full wrapping titles (no `line-clamp-2`), chapter count, duration, status pills (`In Progress · X%`, `Up Next`, `Completed` in emerald `#22C55E`), expanded progress bar on in-progress books, and thumb-friendly (`min-h-[44px]`) Play / Chapters / `•••` controls.

- [ ] **Step 2: Build `src/components/library/AudiobookAuthorView.tsx`**

- Sticky `< Authors` top bar, author header (`N series · M books · Xh total`), their series cards (tapping opens `openSeries`), and their standalone books in reading order.

- [ ] **Step 3: Build `src/components/library/AudiobookLibraryView.tsx` (Stitch Screens 2, 3, 5) and wire into `LibraryPage.tsx`**

- Underlined sub-tab bar: `All Books | Series | Authors` with `#EF4444` active underline (`min-h-[44px]`).
- **`All Books`:** Search filter (`"Filter audiobooks..."`, matching title, subtitle, series, author) + Sort select (`Series Order` default, `Author`, `Title A–Z`, `Recently Added`, `Duration`). Under `Series Order` / `Author`, group under clickable series headers (`Series Name · Author · N books`) + `Standalone Books`. Render in-progress books as expanded cards (progress bar, `Ch. XX · % · duration · speed`, `Resume` + `Chapters` + `•••`) and unstarted books as compact scannable rows (real `TrackArtwork`, `#N` badge, full wrapping title, optional subtitle, chapters · duration, Chapters icon, `•••` icon, Play circle).
- **`Series`:** Stacked/mosaic cover cards (`PlaylistCoverGrid` or layered cover stack) with series title, author, book count, total hours, progress bar + status (`On Book N (X%)` / `Not started` / `Completed`), followed by a `Standalone Books` section.
- **`Authors`:** Author cards aggregated via `groupAudiobooksByAuthor(audiobooks)` with series/book counts and total hours, tapping opens `openAudiobookAuthor`.
- In `LibraryPage.tsx`:
  - When `selectedSeries` is set → render `<SeriesDetailView seriesName={selectedSeries} />` (included in `isDrilldown`).
  - When `selectedAudiobookAuthor` is set → render `<AudiobookAuthorView authorName={selectedAudiobookAuthor} />` (included in `isDrilldown`).
  - When `effectiveAudiobookOnly` is true and `!isDrilldown` and `libraryTab !== "folders"`: render the `"Your Books"` header with `Folders` and `Rescan` pill buttons (hiding the music chips) and `<AudiobookLibraryView />`.
  - When `!effectiveAudiobookOnly` and `libraryTab === "audiobooks"`: render `<AudiobookLibraryView />` directly beneath the hybrid chips.

- [ ] **Step 4: Run build and verify bundle size**

Run: `npm.cmd run build`
Expected: Exit 0, zero TypeScript warnings/errors, max JS chunk `< 500 kB`.

- [ ] **Step 5: Commit**

```powershell
git add src/components/library/AudiobookLibraryView.tsx src/components/library/SeriesDetailView.tsx src/components/library/AudiobookAuthorView.tsx src/pages/LibraryPage.tsx
git commit -m "feat(library): add All Books, Series, Authors sub-tabs and Series Detail view"
```

---

### Task 7: Adaptive Home Screen, Series-Aware Search & Full Cross-Layer Verification

**Files:**
- Modify: `src/pages/HomePage.tsx`
- Modify: `src/pages/SearchPage.tsx`

**Interfaces:**
- Consumes: Task 4 `getEffectiveAudiobookOnly`, `groupAudiobooksBySeries`, `deriveUpNextBooks`, `getAudiobookStatus`, `openSeries`, `openBooksHome`, `setAudiobookSubTab`.

- [ ] **Step 1: Upgrade `HomePage.tsx` (Stitch Screen 1 + Hybrid Audiobook polish)**

- Compute `audiobookOnly = getEffectiveAudiobookOnly(libraryModePref, musicTracks.length, allAudiobooks.length)`.
- **Audiobook-Only mode:**
  - Hide the `All | Music | Audiobooks` filter pill bar and music quick-tiles/carousels.
  - Header right actions: Car Mode, EQ/Speed, `Folders` shortcut (`setLibraryTab("folders"); setRoute("library")`), and Rescan.
  - **Continue Listening:** Hero card for most recent active audiobook(s) showing `Book N` pill (when `seriesIndex !== null`), full wrapping title, author, crimson progress bar, `Ch. XX · speed · remaining left · %`, crimson `Resume` button, and `Chapters` button.
  - **Your Series:** Series cards (`Dungeon Crawler Carl · Matt Dinniman · 7 books · Book 1 in progress`) with `Show all` (`setAudiobookSubTab("series"); setLibraryTab("audiobooks"); setRoute("library")`), tapping opens `openSeries`.
  - **Up Next in Your Library:** Grid of upcoming books from `deriveUpNextBooks` with `All N` link (`openBooksHome()`), full wrapping titles, `Book N` badge, tapping plays the book.
- **Hybrid mode:**
  - Keep existing music quick tiles, playlists, and recently played untouched.
  - When `filter === "audiobooks"` (or when `allAudiobooks.length > 0` in `"all"`), ensure unread books stay discoverable via *Your Series* / *Up Next* alongside *Continue Listening* rather than vanishing once 1 book has progress.

- [ ] **Step 2: Upgrade `SearchPage.tsx` for Audiobook-Only mode & Series search**

- When `audiobookOnly`: set placeholder to `"Search audiobooks, series, or authors..."` and replace `Browse All` tiles with `All Books`, `Series`, `Authors`, and `Folders` (hiding 0-count music tiles).
- In both modes: compute client-side `matchingSeries` from `groupAudiobooksBySeries` (matching `series.name` or `series.author` case-insensitively), render a `Series` result section tapping straight into `openSeries(s.name)`, and update audiobook search rows to show unwrapped titles plus `Series · #N` metadata when present.

- [ ] **Step 3: Run full cross-layer verification suite**

Run all 5 verification checks from Global Constraints:
```powershell
npm.cmd run build
node --test scripts/tests/audiobooks.test.mjs
cargo test --offline --lib --manifest-path src-tauri/Cargo.toml
cargo test --offline --manifest-path crates/tauri-plugin-marcy-audio/Cargo.toml
cargo clippy --offline --lib --manifest-path src-tauri/Cargo.toml
$env:JAVA_HOME = "C:\Program Files\Android\Android Studio\jbr"
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
$env:NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\27.3.13750724"
Push-Location src-tauri\gen\android
.\gradlew.bat :tauri-plugin-marcy-audio:compileReleaseKotlin --no-daemon --offline
Pop-Location
```
Expected: All builds, unit tests, clippy (no new warnings above baseline), and Android Kotlin release compile succeed with exit 0.

- [ ] **Step 4: Commit**

```powershell
git add src/pages/HomePage.tsx src/pages/SearchPage.tsx
git commit -m "feat(home,search): add adaptive audiobook home and series-aware search"
```
