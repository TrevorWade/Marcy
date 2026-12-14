<div align="center">
  <img src="docs/assets/hero-banner.png" alt="Marcy — Local-First Music and Audiobook Player" width="100%" />

  <h1>Marcy</h1>
  <p>
    <strong>A local-first music &amp; audiobook player for Android and Windows — pure OLED black &amp; crimson UI, native car controls, 10-band EQ, true Fisher-Yates shuffle, and synced lyrics.</strong>
  </p>

  <p>
    <a href="https://github.com/TrevorWade/Marcy/releases/latest"><img src="https://img.shields.io/github/v/release/TrevorWade/Marcy?style=for-the-badge&color=B91C1C&label=Release" alt="Latest Release" /></a>
    <img src="https://img.shields.io/badge/Tauri-v2-FFC131?style=for-the-badge&logo=tauri&logoColor=black" alt="Tauri v2" />
    <img src="https://img.shields.io/badge/Rust-Audio_%26_DB-000000?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
    <img src="https://img.shields.io/badge/React-19_%2B_TypeScript-3178C6?style=for-the-badge&logo=react&logoColor=white" alt="React 19" />
    <img src="https://img.shields.io/badge/Android-Media3_%2B_ExoPlayer-34A853?style=for-the-badge&logo=android&logoColor=white" alt="Android Media3" />
    <img src="https://img.shields.io/badge/SQLite-FTS5-003B57?style=for-the-badge&logo=sqlite&logoColor=white" alt="SQLite FTS5" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-7F1D1D?style=for-the-badge" alt="MIT License" /></a>
  </p>

  <p>
    <a href="https://github.com/TrevorWade/Marcy/releases/latest">Downloads</a> •
    <a href="#features">Features</a> •
    <a href="#screenshots">Screenshots</a> •
    <a href="#architecture">Architecture</a> •
    <a href="#tech-stack">Tech Stack</a> •
    <a href="#getting-started">Getting Started</a> •
    <a href="#building-releases">Building Releases</a>
  </p>
</div>

---

## Why Marcy?

Streaming apps bury your personal files behind subscriptions, aggressive shuffle weights, and online-only queues. **Marcy** is built for people who own their libraries—FLAC, MP3, OGG, WAV, M4A music folders and chaptered `.m4b` audiobooks—and want a responsive, Spotify-caliber OLED interface that works reliably offline in the car and at a desk.

---

## Features

### Android Car Mode & Background Persistence
- **Media3 Foreground Service & `MediaSession`:** Playback continues seamlessly with the screen off, app swiped away, or switching apps (`MarcyMediaSessionService`).
- **Bluetooth Car Stereo Controls:** `MediaButtonReceiver`, `ACTION_MEDIA_BUTTON`, `WAKE_MODE_LOCAL`, and `onPlaybackResumption` send track title, artist, album, and cover art to car dashboards and accept Play, Pause, Next, Previous, and Seek commands.
- **Battery Optimization Guard:** Built-in Android battery optimization checker and one-tap **Allow Unrestricted Battery** shortcut in **EQ / Settings** and **Library → Folders**.
- **SAF Folder Access + MediaStore Import:** Primary Android Storage Access Framework (`ACTION_OPEN_DOCUMENT_TREE`) with persisted read grants alongside optional MediaStore audio import.

### Music, Automatic Folder Playlists & Queue Engine
- **True Fisher-Yates Shuffle:** Deterministic, zero-repetition shuffles across your entire library or any folder playlist, picking a fresh randomized starting track every time.
- **Gesture-Driven Play Queue:** Swipe right on a queued track to stack it FIFO into **Next in Queue**, swipe left to remove it, or drag via the handle to reorder (with dedicated settings toggles to disable either swipe gesture).
- **Automatic Folder Playlists:** Each imported music folder becomes a dynamic playlist with 2x2 cover mosaics—or upload your own **custom cover art** cropped cleanly to square JPEG.
- **Music vs. Audiobook Isolation:** Playing or resuming an audiobook never pollutes or gets mixed into your music Up Next queue.

### Dedicated Audiobook Engine
- **Chapter Extraction & `00`-Indexed Chapters:** Parses embedded `.m4b`, `.m4a`, and `.m4b.mp4` chapters and builds per-chapter boundaries (`Ch. 00`, `Ch. 01`, ...).
- **Per-Chapter Scrubber:** Scrub precisely within the active chapter rather than sliding across a 15-hour bar.
- **Per-Book State & Bookmarks:** Saves exact playback position, active chapter, per-book playback speed (**0.5x – 3.0x** with pitch preservation), and timestamped notes in SQLite.

### 10-Band DSP, Crossfade & Synced Lyrics
- **10-Band Interactive Graphic EQ:** Real-time frequency curve preview (`31 Hz` – `16 kHz`), preamp control, built-in presets (*Flat*, *Bass Boost*, *Vocal*, *Rock*, *Podcast*), and saveable custom presets powered natively by Kotlin `MarcyEqAudioProcessor` on Android and Rust biquad/WSOLA DSP on desktop.
- **Equal-Power Crossfade (0–12s):** Smooth overlaps between consecutive music tracks using dual ExoPlayer instances on Android / dual decoders on Windows, automatically bypassed for audiobooks.
- **Time-Synced Lyrics:** Resolves local `.lrc` sidecar files first, falls back cleanly to **LRCLIB**, caches lyrics offline in SQLite, highlights the live line in real time, and lets you tap any line to seek.
- **Instant Local Search:** Sub-15ms SQLite **FTS5** full-text search grouped into *Top Result*, *Playlists*, *Artists*, *Albums*, *Songs*, and *Audiobooks*.

---

## Screenshots

### Mobile (Android)

<div align="center">
<table>
  <tr>
    <td align="center">
      <img src="docs/assets/mobile-home.png" alt="Marcy Mobile Home" width="250" /><br/>
      <strong>Home, Folder Playlists &amp; Continue Listening</strong>
    </td>
    <td align="center">
      <img src="docs/assets/mobile-now-playing.png" alt="Marcy Now Playing" width="250" /><br/>
      <strong>Full-Screen Now Playing</strong>
    </td>
    <td align="center">
      <img src="docs/assets/mobile-eq.png" alt="Marcy 10-Band EQ" width="250" /><br/>
      <strong>10-Band Graphic EQ &amp; Crossfade</strong>
    </td>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/assets/mobile-lyrics.png" alt="Marcy Synced Lyrics" width="250" /><br/>
      <strong>Time-Synced Lyrics</strong>
    </td>
    <td align="center">
      <img src="docs/assets/mobile-queue.png" alt="Marcy Play Queue" width="250" /><br/>
      <strong>Fisher-Yates Queue &amp; Gestures</strong>
    </td>
    <td align="center">
      <img src="docs/assets/mobile-audiobooks.png" alt="Marcy Audiobook Chapters" width="250" /><br/>
      <strong>Audiobook Chapters &amp; Bookmarks</strong>
    </td>
  </tr>
</table>
</div>

### Desktop (Windows)

<div align="center">
  <img src="docs/assets/desktop-app.png" alt="Marcy Desktop Interface" width="100%" />
  <p><em>Responsive desktop layout with collapsible sidebar library views, quick-shuffle controls, and persistent player bar.</em></p>
</div>

---

## Architecture

Marcy routes both **Android Media3** and **Desktop Symphonia/CPAL** engines behind a unified Rust `AudioBackend` trait and `PlayerController`, keeping queue logic, metadata scanning, SQLite FTS5 indexing, bookmarking, and lyrics resolution 100% shared across platforms.

```mermaid
flowchart TD
    UI["React 19 + TypeScript + Tailwind UI"] -->|"Tauri v2 IPC Commands & Events"| Core["Rust Backend Core (src-tauri)"]
    Core --> DB["SQLite + FTS5 Search + Art Cache"]
    Core --> Scanner["Lofty & MP4 Chapter Scanner"]
    Core --> Queue["Fisher-Yates Queue & Replay Manager"]
    Core --> Lyrics["Local .lrc + LRCLIB Cache Engine"]
    Core --> Trait["AudioBackend Trait"]
    Trait -->|"Android target"| Android["tauri-plugin-marcy-audio (Kotlin Media3 ExoPlayer + MediaSession + 10-Band EQ)"]
    Trait -->|"Windows target"| Desktop["Symphonia + CPAL + Biquad EQ + WSOLA Pitch/Speed + Souvlaki OS Media Keys"]
```

---

## Tech Stack

| Layer | Technologies |
| --- | --- |
| **App Shell** | Tauri v2 (Desktop & Mobile Android) |
| **Frontend** | React 19, TypeScript, Tailwind CSS v4, Zustand, `@tanstack/react-virtual`, `@dnd-kit`, Lucide Icons |
| **Rust Core** | `rusqlite` (bundled SQLite + FTS5), `lofty`, `mp4ameta`, `reqwest`, `sha2`, `image`, `rand`, `bincode` |
| **Desktop Audio** | `symphonia`, `cpal`, `souvlaki` (Windows SMTC), custom Biquad 10-band EQ & WSOLA time-stretching |
| **Android Audio** | Custom Kotlin Tauri plugin (`crates/tauri-plugin-marcy-audio`), Jetpack Media3 ExoPlayer `1.5.1`, `MediaSessionService`, `MediaButtonReceiver`, custom `AudioProcessor` 10-band EQ |

---

## Project Structure

```text
Marcy/
├── crates/
│   └── tauri-plugin-marcy-audio/   # Custom Android Kotlin Media3 + SAF + Battery plugin
├── docs/
│   └── assets/                     # README screenshots and hero banner
├── src/
│   ├── api/                        # Typed Tauri command & event bindings
│   ├── components/                 # Spotify-style layout, NowPlaying, EQ, Queue, Lyrics, Chapters
│   ├── pages/                      # Home, Search, and Library (Playlists/Songs/Albums/Artists/Books/Folders)
│   └── store/                      # Zustand store + optimistic scrub smoothing + history back stack
└── src-tauri/
    ├── src/audio/                  # AudioBackend trait, Android bridge, Windows DSP/CPAL engine
    ├── src/db/                     # SQLite schema, FTS5 search, progress, bookmarks, presets
    ├── src/lyrics/                 # LRC parser + LRCLIB client + offline cache
    ├── src/queue/                  # Dual-layer Up Next queue & Fisher-Yates shuffler
    └── src/scanner/                # Parallel incremental indexer, chapter extractor, art resizer
```

---

## Getting Started

> **Prebuilt Downloads:** Grab the signed Android `.apk` and Windows `.exe` / `.msi` installers directly from the [GitHub Releases](https://github.com/TrevorWade/Marcy/releases/latest) page.

### Prerequisites
- **Node.js 20+** and **Rust** (`rustup`)
- **Windows:** WebView2 Runtime (built-in on Windows 10/11)
- **Android Builds (optional):** Android Studio / Android SDK (`platform-tools`, NDK `27+`), JDK 17+ (`jbr`), and Rust targets (`rustup target add aarch64-linux-android armv7-linux-androideabi`)

### Development

```powershell
# Install JavaScript dependencies
npm.cmd install

# Verify TypeScript & Vite production bundle
npm.cmd run build

# Run offline Rust unit tests (DSP, Queue, FTS5, Scanner, Lyrics)
Set-Location c:\apps\Marcy\src-tauri
cargo test --offline --lib

# Launch Windows Desktop app in dev mode
Set-Location c:\apps\Marcy
npx.cmd tauri dev
```

---

## Building Releases

### Windows Desktop Release (`.exe`, `.msi`, `.exe` NSIS Installer)

```powershell
npx.cmd tauri build
```

Artifacts are written to:
- `src-tauri/target/release/marcy.exe`
- `src-tauri/target/release/bundle/msi/`
- `src-tauri/target/release/bundle/nsis/`

### Signed Android Release (`.apk` & `.aab`)

1. Generate a local release keystore and create `src-tauri/gen/android/keystore.properties` (both are gitignored and stay strictly on your machine):

```ini
storeFile=marcy-release.keystore
storePassword=YOUR_STORE_PASSWORD
keyAlias=marcy
keyPassword=YOUR_KEY_PASSWORD
```

2. Build the signed release APK and App Bundle for ARM64 phones:

```powershell
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
$env:JAVA_HOME = "C:\Program Files\Android\Android Studio\jbr"
$env:NDK_HOME = "$env:ANDROID_HOME\ndk\27.3.13750724"
$env:PATH = "$env:JAVA_HOME\bin;$env:ANDROID_HOME\platform-tools;$env:PATH"

npx.cmd tauri android build --apk --aab --target aarch64
```

3. Install onto your phone over USB / ADB:

```powershell
adb install -r "src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk"
```

---

## License

Released under the [MIT License](LICENSE).
