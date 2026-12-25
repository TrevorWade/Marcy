# Marcy Architecture & AI-Editor Orientation Map

Marcy (`com.marcy.player`) is a **Tauri v2** local-first music and audiobook player targeting **Windows Desktop** and **Android** (mobile + OLED night-time Car Mode).

Use this file to locate the exact layer, invariants, and verification commands before making edits.

---

## 1. End-to-End Architecture

```mermaid
flowchart TD
    UI["React 19 + Tailwind v4 UI<br/>(src/pages/*, src/components/*)"]
    Stores["Zustand Stores<br/>useMarcyStore · usePlaybackClockStore · useSleepTimerStore"]
    API["Typed Tauri IPC Wrappers<br/>src/api/{library,audio,queue,lyrics,importer}.ts"]
    ArtProto["marcy-art:// Custom URI Protocol<br/>(32-hex truncated SHA-256 JPEGs)"]

    Core["Rust Core (src-tauri/src/lib.rs)<br/>PlayerController · QueueManager · Database · Scanner · Lyrics · Importer"]
    DB[("SQLite (WAL, schema v3)<br/>marcy.db + FTS5")]
    ArtCache[("app_cache_dir/art/<br/>ArtCache (max 20 MiB / 8192 px)")]

    Desktop["Desktop Audio Backend<br/>src-tauri/src/audio/desktop.rs<br/>Symphonia · Rubato · WSOLA · 10-band EQ · CPAL · SMTC"]
    Importer["Desktop Spotify Importer<br/>src-tauri/src/importer/mod.rs<br/>spotDL (SHA-256 verified)"]

    AndroidRS["Android Bridge (Rust)<br/>src-tauri/src/audio/android.rs<br/>crates/tauri-plugin-marcy-audio/src/mobile.rs"]
    AndroidKT["Android Native (Kotlin / Media3)<br/>MarcyAudioPlugin · MarcyAudioBridge<br/>MarcyMediaSessionService · MarcyEqAudioProcessor"]

    UI --> Stores
    Stores --> API
    UI -.-> ArtProto
    ArtProto --> ArtCache
    API -->|invoke / events| Core
    Core --> DB
    Core --> ArtCache
    Core -->|cfg desktop| Desktop
    Core -->|cfg desktop| Importer
    Core -->|cfg android| AndroidRS
    AndroidRS --> AndroidKT
```

### Cross-Layer Event Channels (`marcy://`)
- `marcy://playback-state` — authoritative `PlaybackSnapshot` updates from `PlayerController`.
- `marcy://audio-event` — high-frequency ticks (`positionTick` ~250 ms desktop / ~380 ms Android), state changes, and transitions (`AudioEvent` enum in `src-tauri/src/audio/types.rs` uses `#[serde(tag = "kind", rename_all = "camelCase")]`, leaving struct-variant fields in `snake_case`, so `src/api/audio.ts` types both cases).
- `marcy://queue-updated` — emitted after `QueueManager` mutations.
- `marcy://scan-progress` / `marcy://library-updated` — emitted during/after desktop or Android library scans and folder mutations.
- `marcy://spotify-setup-progress` / `marcy://spotify-import-progress` — bound inside `useMarcyStore.init()` (not inside `SpotifyImportModal.tsx`) with StrictMode `cancelled` cleanup, 1000-event cap, and 150-log-line cap.

---

## 2. State Management & Race-Guard Invariants

| Store | Responsibility | Critical Invariants |
|---|---|---|
| `src/store/useMarcyStore.ts` | Library, folders, playlists, favorites, playback snapshot, queue, banners/toasts, modal flags, `handleBack()`, `closeAllDrawers()`. | Uses sequence guards (`refreshLibrarySeq`, `seekSeq`, `playlistMutationSeq`, `searchFocusSeq`). `toggleFavorite` awaits backend IPC before mutating `favoriteTrackIds` (non-optimistic). `handleBack()` uses a 14-step dismissal priority wired to `MainActivity.kt` via `window.__marcyHandleBack`. |
| `src/store/usePlaybackClockStore.ts` | Isolated `displayPositionMs` clock. | **Never merge into `useMarcyStore`!** Ticks every `100 ms` using monotonic `performance.now()` interpolation with a `450 ms` optimistic seek guard so lists and shells never re-render at 10 Hz. |
| `src/store/useSleepTimerStore.ts` | Countdown, end-of-chapter, and end-of-track sleep timer. | Driven by a `500 ms` interval inside always-mounted `SleepTimerModal.tsx`. Linear `5000 ms` fade-out, `120 ms` post-pause volume restore delay with `clearPendingRestore(flush)` race guard, manual volume override (`> 0.04` linear delta), Repeat-One wrap heuristic (`> 5 s → < 2 s` with `> 3 s` drop), and forward-only chapter boundary. |

---

## 3. UI Layering (`z-index` Stack) & Focus Traps

Every overlay/modal calls `useDialogFocusTrap` (`src/hooks/useDialogFocusTrap.ts`), maintaining a LIFO `openDialogStack` so `Escape`/`Tab` only affects the topmost dialog and `hasOpenDialog()` gates global desktop shortcuts (`App.tsx`).

| Layer | Component(s) | Notes |
|---|---|---|
| Base shell | `Sidebar` (`md:w-64`), `DesktopPlayerBar` (`md:grid h-[88px]`), `MiniPlayer` / `BottomNav` (`md:hidden`) | Bottom nav order invariant: `Home \| Search \| Your Library`. |
| `z-50` | `NowPlayingSheet` | Switches controls for audiobooks (`-15s / Prev Ch / Play-Pause / Next Ch / +30s`, speed popover, quick bookmark) vs. music. |
| `z-[60]` | `AudioSettingsModal`, `QueueDrawer`, `ChaptersBookmarksDrawer`, `LyricsDrawer` | Secondary sheets include in-flow `SubSheetMiniTransport`. `QueueDrawer` active drag row uses `z-20`. |
| `z-[70]` | `DiagnosticsModal`, `SpotifyImportModal` | Overlays above secondary sheets. |
| `z-[72]` | `CarModeOverlay` | Pure-black OLED layout with Wake Lock lifecycle (`visibilitychange` + unmount race guard). |
| `z-[75]` | `TrackActionMenu` | Shared `•••` menu keyed by `${track.id}:${userPlaylistId ?? ""}`. |
| `z-[76]` | `SleepTimerModal` | Topmost modal (reachable from `CarModeOverlay` and `NowPlayingSheet`). |
| `z-[80]` | `ToastBanner` | Always above drawers/modals (`pointer-events-none` wrapper). Suppressed for `noticeAction` when `QueueDrawer` is open (which renders its own inline Undo). |

---

## 4. SQLite Schema (`src-tauri/src/db/schema.rs` & `mod.rs`)

- **PRAGMAs:** `journal_mode = WAL`, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout = 5000` ms.
- **Locking invariant:** `Database.conn` is a non-reentrant `Mutex<Connection>`. Always drop the guard before calling nested `Database` helpers (`upsert_folder`, `reclassify_folder_tracks`, `remove_folder`, `save_eq_preset`).
- **Migrations (`PRAGMA user_version` v0 → v3):**
  - `v0 → v1`: adds `folders.custom_art_hash` with backfill (preserves custom covers across rescans).
  - `v1 → v2`: rebuilds `spotify_imports` without legacy `UNIQUE(folder_id)` to allow multiple singles per folder.
  - `v2 → v3`: creates `favorites`, `user_playlists`, and `user_playlist_tracks` (dense 0-based `position`).
- **Search:** FTS5 grouped search uses a two-phase anti-starvation query (1 global BM25 hit + per-group candidate limits capped to 10/6/5/6).
- **Queue persistence:** `save_queue_state` rewrites full queue state; `update_queue_position` updates only `queue_meta` position during playback ticks.
- **Secrets:** On Windows, Spotify credentials are encrypted via DPAPI (`dpapi:` prefix, `CRYPTPROTECT_UI_FORBIDDEN`); non-Windows uses passthrough stubs.

---

## 5. Audio Pipeline & Cross-Platform Divergences

- **Desktop (`src-tauri/src/audio/desktop.rs` & `dsp.rs`):**
  - `PlaybackController` drops its mutex before backend/DB/event I/O.
  - **Buffer units:** `decoded.capacity()` is in **frames**; `SampleBuffer::capacity()` is in **interleaved samples** (`frames * channels`).
  - CPAL callback uses `try_lock()` (silence on contention) and never blocks; worker thread handles `stream_error` hot-plug reconnect (~1 s) and sample-rate rescaling.
  - **DSP:** 10-band RBJ biquad EQ (Transposed Direct Form II, non-finite reset, `1e-18` denormal flush), WSOLA pitch-preserving time-stretch (`0.5×–3.0×`, ~44 ms Hann window, 50% overlap), equal-power `cos`/`sin` crossfade (forced to `0 ms` for audiobooks), and `soft_limit_interleaved` (linear `<= 0.90`, `tanh` ceiling `0.999`).
- **Android (`crates/tauri-plugin-marcy-audio/`):**
  - `mobile.rs` + `models.rs` map Rust calls to Kotlin `@Command` methods in `MarcyAudioPlugin.kt` (note: Kotlin exposes `releaseFolder`, currently unwrapped in `mobile.rs`).
  - `MarcyAudioBridge.kt`: `stageLock` + `stageSeq` prevent stale async artwork loads from resurrecting cleared/superseded staged tracks.
  - `MarcyMediaSessionService.kt`: dual `ExoPlayer` crossfade, audiobook `CONTENT_TYPE_SPEECH` + pause-on-duck vs. music `0.25f` ducking (restoring `duckMultiplier = 1.0f` on gain), `AUDIO_BECOMING_NOISY`, and cold `onPlaybackResumption` via `SharedPreferences("marcy_playback_resume")`.
  - `MarcyEqAudioProcessor.kt`: whole-frame draining (`remaining / bytesPerFrame`), lock-free `@Volatile` snapshot reads, DF2T state reset triggers.
  - `MarcyAudioPlugin.kt`: `content://`-only guard on `openFileFd`, `COALESCE(..., 0) = 0` MediaStore filters, `DATE_MODIFIED * 1000L` ms conversion.

---

## 6. Security & Release Invariants

- **CSP (`src-tauri/tauri.conf.json`):** Restricts scripts/connections to `'self'` and `ipc:` while allowing `marcy-art:` cover images.
- **Cover art (`src-tauri/src/scanner/art.rs`):** `ArtCache::resolve_path` enforces ASCII hex keys (max 64 chars, optional `.jpg`) to block path traversal; enforces `20 MiB` raw input, `8192 px` max dimension, and `128 MiB` decode allocation caps.
- **Spotify importer (`src-tauri/src/importer/mod.rs`):** Allowlists GitHub/CDN download & redirect hosts, caps download sizes (`150 MiB` binary, `64 KiB` checksum, `10 MiB` thumbnail), verifies SHA-256 before finalizing `spotdl.exe.part`, and coordinates `uninstall_tools` / `start_import` exclusion via `SeqCst` / `active_job`.
- **Lyrics (`src-tauri/src/lyrics/`):** Local sidecar `.lrc` reads are capped at `2 MiB` (`take(MAX + 1)`). Only `Ok(None)` (404/410/no match) populates the 7-day negative cache; HTTP 429 triggers global `LRCLIB_BACKOFF_UNTIL` (`[10, 600] s`), and 5xx errors never poison the cache.
- **Android release hardening (`src-tauri/gen/android/`):** `allowBackup="false"`, `usesCleartextTraffic="false"` in release, scoped `FileProvider` (`cache/shared/` only), R8 keep rules (`proguard-rules.pro`), and `gradle.taskGraph.whenReady` release signing guard requiring valid `keystore.properties` (override with `-PallowUnsigned=true`).

---

## 7. Quick Directory Map ("Where to Edit")

| Task | Primary Files |
|---|---|
| Add a Tauri IPC command | `src-tauri/src/lib.rs` (handler + `generate_handler!`), `src/api/*.ts`, `src/store/useMarcyStore.ts` |
| Change SQLite schema or queries | `src-tauri/src/db/schema.rs`, `src-tauri/src/db/models.rs`, `src-tauri/src/db/mod.rs` |
| Modify desktop audio / EQ / WSOLA | `src-tauri/src/audio/mod.rs`, `desktop.rs`, `dsp.rs`, `types.rs` |
| Modify Android playback / Media3 / SAF | `crates/tauri-plugin-marcy-audio/android/src/main/java/com/marcy/audio/*.kt`, `src/mobile.rs`, `src-tauri/src/audio/android.rs` |
| Modify queue / shuffle / repeat | `src-tauri/src/queue/mod.rs`, `src/components/player/QueueDrawer.tsx` |
| Modify scanning or cover art | `src-tauri/src/scanner/mod.rs`, `src-tauri/src/scanner/art.rs` |
| Modify lyrics fetching / LRC parsing | `src-tauri/src/lyrics/mod.rs`, `src-tauri/src/lyrics/lrc.rs`, `src/components/player/LyricsDrawer.tsx` |
| Modify Spotify importer | `src-tauri/src/importer/mod.rs`, `src/components/importer/SpotifyImportModal.tsx` |
| Modify UI pages / virtualized lists | `src/pages/{HomePage,SearchPage,LibraryPage}.tsx`, `src/components/library/UserPlaylistView.tsx` |
| Modify player overlays / Car Mode / Sleep Timer | `src/components/player/*.tsx`, `src/store/useSleepTimerStore.ts` |
| Modify theme tokens / bundle chunks | `src/index.css`, `vite.config.ts` |

*(Known minor quirk: in `src/pages/LibraryPage.tsx`, the Songs tab `<select>` binds `value={audiobookSort}`, so selecting `"album"` sorts by album while displaying `"Title A–Z"`.)*

---

## 8. Verification Commands (Windows PowerShell 5.1)

```powershell
# Frontend type-check + production bundle (expect exit 0, max chunk < 500 kB)
npm.cmd run build

# Rust unit tests (expect: 48 passed; 0 failed; 1 ignored)
cargo test --offline --lib --manifest-path src-tauri/Cargo.toml

# Rust lints (baseline: 16 pre-existing warnings)
cargo clippy --offline --lib --manifest-path src-tauri/Cargo.toml

# Android Kotlin plugin release compile
$env:JAVA_HOME = "C:\Program Files\Android\Android Studio\jbr"
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
$env:NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\27.3.13750724"
Push-Location src-tauri\gen\android
.\gradlew.bat :tauri-plugin-marcy-audio:compileReleaseKotlin --no-daemon --offline
Pop-Location
```
