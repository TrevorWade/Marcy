//! Offline-first lyrics resolution and LRCLIB client for Marcy.
//!
//! ## Role in Marcy
//! Called by the Tauri IPC command layer to fetch lyrics for the currently playing
//! track. Results are returned directly to the frontend lyrics panel as
//! [`LyricsResult`] (with camelCase JSON fields) and LRCLIB hits/misses are cached
//! in SQLite via [`crate::db::Database`].
//!
//! ## Resolution precedence
//! 1. Local sidecar `.lrc` file (`LyricsSource::LocalLrc`) — capped at
//!    [`MAX_SIDECAR_LRC_BYTES`] (2 MiB).
//! 2. Embedded audio tag lyrics via `lofty` (`ItemKey::Lyrics`, `LyricsSource::Embedded`).
//! 3. SQLite cache (`LyricsSource::LrclibCached` or fresh negative cache), skipped
//!    when `force_refresh` is `true`.
//! 4. LRCLIB network lookup (`LyricsSource::Lrclib`): `/api/get` exact match when
//!    artist is known, falling back to `/api/search` with candidate scoring.
//!    Skipped for [`MediaType::Audiobook`] and blank titles.
//!
//! ## Caching, rate-limiting & error invariants
//! - **Sidecar `.lrc` cap**: [`MAX_SIDECAR_LRC_BYTES`] (2 MiB) prevents loading
//!   runaway files; reads use `take(MAX + 1)` to detect overflow without reading
//!   the whole file. (Note: LRCLIB JSON responses rely on the 8 s HTTP timeout and
//!   do not currently apply a separate response-body byte cap.)
//! - **7-day negative cache**: only `Ok(None)` from [`fetch_from_lrclib`] (404/410
//!   on `/api/search`, or no usable candidates) writes `source = "none"` with
//!   [`NEGATIVE_CACHE_TTL_SECS`] (7 days). Transient/5xx errors return `Err` and
//!   do **not** poison the cache.
//! - **429 backoff**: HTTP 429 sets the process-wide [`LRCLIB_BACKOFF_UNTIL`]
//!   timestamp from `Retry-After` clamped to `[10, 600]` seconds (default 60 s).
//!   Other HTTP errors (such as 5xx) return `Err` without updating backoff.
//! - On Android, local sidecars and embedded audio tags are opened via
//!   `marcy_audio().open_file_fd()` (SAF `content://` fds).

pub mod lrc;

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lofty::config::ParseOptions;
use lofty::file::{FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};

use crate::audio::MediaType;
use crate::db::{CachedLyricsRecord, Database};
use lrc::{parse_lrc, LyricLine};

/// Origin of a resolved [`LyricsResult`], serialized as camelCase for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LyricsSource {
    /// Sidecar `.lrc` file sitting next to the audio file (highest precedence).
    LocalLrc,
    /// Embedded lyrics tag read from the audio container via `lofty`.
    Embedded,
    /// Freshly fetched from `https://lrclib.net`.
    Lrclib,
    /// Loaded from Marcy's SQLite `lyrics_cache` table.
    LrclibCached,
    /// No lyrics found (or fresh negative cache hit / audiobook / blank title).
    None,
}

/// Lyrics payload returned to the frontend for a single track.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsResult {
    pub track_uri: String,
    pub source: LyricsSource,
    /// `true` when `lines` contains parsed timestamped cues.
    pub synced: bool,
    pub instrumental: bool,
    /// Sorted timestamped cues (empty when unsynced or instrumental).
    pub lines: Vec<LyricLine>,
    /// Unsynced fallback text (may also be populated alongside `lines`).
    pub plain_lyrics: Option<String>,
    /// Raw `[offset:]` in milliseconds reported by the LRC header (already applied to `lines`).
    pub offset_ms: i64,
}

impl LyricsResult {
    /// Constructs an empty [`LyricsSource::None`] result for `track_uri`.
    pub fn empty(track_uri: String) -> Self {
        Self {
            track_uri,
            source: LyricsSource::None,
            synced: false,
            instrumental: false,
            lines: Vec::new(),
            plain_lyrics: None,
            offset_ms: 0,
        }
    }
}

/// JSON shape returned by LRCLIB `/api/get` and `/api/search`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibRecord {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    /// Track length in seconds (LRCLIB wire unit, not milliseconds).
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

/// Shared lazily-initialized HTTP client for LRCLIB requests (8 s timeout, Marcy User-Agent).
fn http_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let ua = format!(
            "Marcy/{} (https://github.com/TrevorWade/Marcy)",
            env!("CARGO_PKG_VERSION")
        );
        Client::builder()
            .user_agent(ua)
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_else(|_| Client::new())
    })
}

/// Maximum sidecar `.lrc` file size read from disk or Android SAF fd (2 MiB).
const MAX_SIDECAR_LRC_BYTES: u64 = 2 * 1024 * 1024;
/// TTL for cached negative (`source == "none"`) LRCLIB lookups (7 days in seconds).
const NEGATIVE_CACHE_TTL_SECS: i64 = 7 * 24 * 60 * 60;
/// Process-wide Unix timestamp (seconds) before which LRCLIB requests are skipped
/// after receiving HTTP 429 (`Retry-After` clamped to `[10, 600]` s).
static LRCLIB_BACKOFF_UNTIL: AtomicI64 = AtomicI64::new(0);

/// Reads numeric `Retry-After` seconds from an HTTP 429 response, clamped to `[10, 600]`.
/// Falls back to 60 s when absent or not an integer (e.g. HTTP-date format).
fn parse_retry_after_secs(resp: &reqwest::Response) -> i64 {
    resp.headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map(|s| s.clamp(10, 600))
        .unwrap_or(60)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Decodes raw lyric bytes as UTF-8, falling back to Latin-1 byte-to-char mapping
/// so legacy Windows-1252/ISO-8859-1 `.lrc` files remain readable without failing.
fn read_text_lossy(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Normalizes raw synced/plain/instrumental lyric payloads into a [`LyricsResult`].
///
/// When `synced_lrc` is present but yields no timestamped cues after parsing (e.g.,
/// plain text stored in a `.lrc` file or tag), falls back to `synced: false` with
/// `plain_lyrics` populated rather than dropping the text.
fn build_result_from_raw(
    track_uri: String,
    source: LyricsSource,
    synced_lrc: Option<&str>,
    plain_lyrics: Option<&str>,
    instrumental: bool,
) -> LyricsResult {
    if instrumental && synced_lrc.is_none_or(|s| s.trim().is_empty()) {
        return LyricsResult {
            track_uri,
            source,
            synced: false,
            instrumental: true,
            lines: Vec::new(),
            plain_lyrics: None,
            offset_ms: 0,
        };
    }

    if let Some(raw_lrc) = synced_lrc.filter(|s| !s.trim().is_empty()) {
        let parsed = parse_lrc(raw_lrc);
        if !parsed.lines.is_empty() {
            let plain = plain_lyrics
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| (!parsed.plain_text.is_empty()).then_some(parsed.plain_text));
            return LyricsResult {
                track_uri,
                source,
                synced: true,
                instrumental,
                lines: parsed.lines,
                plain_lyrics: plain,
                offset_ms: parsed.offset_ms,
            };
        }
        let fallback_plain = plain_lyrics
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| (!parsed.plain_text.is_empty()).then_some(parsed.plain_text))
            .or_else(|| Some(raw_lrc.trim().to_string()));
        return LyricsResult {
            track_uri,
            source,
            synced: false,
            instrumental,
            lines: Vec::new(),
            plain_lyrics: fallback_plain,
            offset_ms: parsed.offset_ms,
        };
    }

    LyricsResult {
        track_uri,
        source,
        synced: false,
        instrumental,
        lines: Vec::new(),
        plain_lyrics: plain_lyrics
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        offset_ms: 0,
    }
}

/// Extracts embedded lyrics (`ItemKey::Lyrics`) from an audio stream via `lofty`.
///
/// Skips stream property parsing (`read_properties(false)`) for speed, checks the
/// primary tag first, and falls back to scanning secondary tags if absent.
fn extract_embedded_lyrics_from_reader<R: Read + Seek>(
    mut reader: R,
    file_name: &str,
) -> Option<String> {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let probed = match Probe::new(&mut reader).guess_file_type() {
        Ok(p) if p.file_type().is_some() => Some(p),
        _ => FileType::from_ext(&ext).map(|ft| {
            let _ = reader.seek(std::io::SeekFrom::Start(0));
            Probe::with_file_type(reader.by_ref(), ft)
        }),
    }?;

    let tagged = probed
        .options(ParseOptions::new().read_properties(false))
        .read()
        .ok()?;

    if let Some(primary) = tagged.primary_tag() {
        if let Some(raw) = primary
            .get_string(&ItemKey::Lyrics)
            .filter(|s| !s.trim().is_empty())
        {
            return Some(raw.to_string());
        }
    }

    for tag in tagged.tags() {
        if let Some(raw) = tag
            .get_string(&ItemKey::Lyrics)
            .filter(|s| !s.trim().is_empty())
        {
            return Some(raw.to_string());
        }
    }

    None
}

/// Loads a sibling `.lrc` sidecar file up to [`MAX_SIDECAR_LRC_BYTES`] (2 MiB).
///
/// Checks the DB-indexed `lrc_uri` first; on desktop, also probes `<track>.lrc` on
/// disk if the DB pointer is missing or stale. On Android, only the DB-indexed SAF
/// `lrc_uri` is opened via `marcy_audio().open_file_fd()`.
async fn load_local_sidecar_text<R: Runtime>(
    app: &AppHandle<R>,
    db: &Arc<Database>,
    track_uri: &str,
) -> Option<String> {
    let known_lrc_uri = db
        .get_track_by_uri(track_uri)
        .ok()
        .flatten()
        .and_then(|rec| rec.lrc_uri);

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        let candidate_path = known_lrc_uri
            .filter(|p| Path::new(p).exists())
            .or_else(|| {
                let sidecar = Path::new(track_uri).with_extension("lrc");
                sidecar
                    .exists()
                    .then(|| sidecar.to_string_lossy().to_string())
            })?;
        return tauri::async_runtime::spawn_blocking(move || {
            let file = File::open(candidate_path).ok()?;
            let mut bytes = Vec::new();
            // Read MAX + 1 bytes so oversized sidecars are rejected without allocating unbounded memory.
            file.take(MAX_SIDECAR_LRC_BYTES + 1).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > MAX_SIDECAR_LRC_BYTES {
                return None;
            }
            let text = read_text_lossy(&bytes);
            (!text.trim().is_empty()).then_some(text)
        })
        .await
        .ok()
        .flatten();
    }

    #[cfg(target_os = "android")]
    {
        use std::os::unix::io::FromRawFd;
        use tauri_plugin_marcy_audio::MarcyAudioExt;

        let lrc_uri = known_lrc_uri?;
        let app_clone = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let fd = app_clone.marcy_audio().open_file_fd(lrc_uri).ok()?;
            if fd < 0 {
                return None;
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let mut bytes = Vec::new();
            // Read MAX + 1 bytes so oversized sidecars are rejected without allocating unbounded memory.
            file.take(MAX_SIDECAR_LRC_BYTES + 1).read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 > MAX_SIDECAR_LRC_BYTES {
                return None;
            }
            let text = read_text_lossy(&bytes);
            (!text.trim().is_empty()).then_some(text)
        })
        .await
        .ok()
        .flatten()
    }
}

/// Reads embedded lyrics from the track's audio container on a blocking thread.
async fn load_embedded_lyrics_text<R: Runtime>(
    app: &AppHandle<R>,
    track_uri: &str,
) -> Option<String> {
    let uri = track_uri.to_string();
    let file_name = Path::new(track_uri)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(track_uri)
        .to_string();

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(move || {
            let file = File::open(&uri).ok()?;
            extract_embedded_lyrics_from_reader(BufReader::new(file), &file_name)
        })
        .await
        .ok()
        .flatten()
    }

    #[cfg(target_os = "android")]
    {
        use std::os::unix::io::FromRawFd;
        use tauri_plugin_marcy_audio::MarcyAudioExt;

        let app_clone = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let fd = app_clone.marcy_audio().open_file_fd(uri).ok()?;
            if fd < 0 {
                return None;
            }
            let file = unsafe { File::from_raw_fd(fd) };
            extract_embedded_lyrics_from_reader(BufReader::new(file), &file_name)
        })
        .await
        .ok()
        .flatten()
    }
}

/// Picks the highest-scoring non-empty LRCLIB search candidate.
///
/// Scoring weights:
/// - Synced lyrics: `+1000` | Plain only: `+200` | Instrumental only: `+100`
/// - Duration match (when `duration_ms > 0`): `<= 3 s` `+500`, `<= 8 s` `+200`, `> 25 s` `-300`
/// - Exact case-insensitive title match: `+150`
/// - Exact case-insensitive artist match: `+100`
fn select_best_candidate<'a>(
    candidates: &'a [LrclibRecord],
    title: &str,
    artist: &str,
    duration_ms: u64,
) -> Option<&'a LrclibRecord> {
    let target_title = title.trim().to_ascii_lowercase();
    let target_artist = artist.trim().to_ascii_lowercase();
    let target_dur_s = duration_ms as f64 / 1000.0;

    candidates
        .iter()
        .filter(|c| {
            c.synced_lyrics
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || c.plain_lyrics
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                || c.instrumental
        })
        .max_by_key(|c| {
            let mut score: i64 = 0;
            if c.synced_lyrics
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            {
                score += 1_000;
            } else if c
                .plain_lyrics
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            {
                score += 200;
            } else if c.instrumental {
                score += 100;
            }

            if duration_ms > 0 {
                if let Some(d) = c.duration {
                    let diff = (d - target_dur_s).abs();
                    if diff <= 3.0 {
                        score += 500;
                    } else if diff <= 8.0 {
                        score += 200;
                    } else if diff > 25.0 {
                        score -= 300;
                    }
                }
            }

            if !target_title.is_empty() && c.track_name.trim().to_ascii_lowercase() == target_title
            {
                score += 150;
            }
            if !target_artist.is_empty()
                && c.artist_name.trim().to_ascii_lowercase() == target_artist
            {
                score += 100;
            }
            score
        })
}

/// Queries LRCLIB for lyrics (`duration_ms` in milliseconds).
///
/// Strategy:
/// 1. Short-circuits with `Err` while [`LRCLIB_BACKOFF_UNTIL`] is in the future.
/// 2. When `artist` is known (not empty and not `"Unknown Artist"`), tries exact
///    `/api/get` first (rounding `duration_ms` to nearest second). Non-429 errors
///    on `/api/get` fall through silently to `/api/search`.
/// 3. Falls back to `/api/search` (using `track_name` + `artist_name`, or `q` if
///    artist is unknown) and picks the best candidate with [`select_best_candidate`].
///
/// Return semantics:
/// - `Ok(Some(rec))`: usable synced, plain, or instrumental match found.
/// - `Ok(None)`: no match (empty title, empty search results, or HTTP 404/410 on
///   `/api/search`) — caller may persist a negative cache entry.
/// - `Err(msg)`: backoff active, HTTP 429 (also updates [`LRCLIB_BACKOFF_UNTIL`]),
///   network/decode error, or non-404/410 error status (e.g. 5xx) — caller must
///   **not** write a negative cache entry.
pub async fn fetch_from_lrclib(
    title: &str,
    artist: &str,
    album: &str,
    duration_ms: u64,
) -> Result<Option<CachedLyricsRecord>, String> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return Ok(None);
    }
    let clean_artist = (!artist.trim().is_empty()
        && !artist.trim().eq_ignore_ascii_case("Unknown Artist"))
    .then(|| artist.trim());
    let clean_album = (!album.trim().is_empty()
        && !album.trim().eq_ignore_ascii_case("Unknown Album"))
    .then(|| album.trim());

    let now = unix_now_secs();
    if now < LRCLIB_BACKOFF_UNTIL.load(Ordering::Relaxed) {
        return Err("LRCLIB rate-limited; backing off".to_string());
    }

    let client = http_client();

    // 1. Exact lookup when artist is known
    if let Some(artist_name) = clean_artist {
        let mut params: Vec<(&str, String)> = vec![
            ("track_name", clean_title.to_string()),
            ("artist_name", artist_name.to_string()),
        ];
        if let Some(al) = clean_album {
            params.push(("album_name", al.to_string()));
        }
        if duration_ms > 0 {
            params.push(("duration", ((duration_ms + 500) / 1000).to_string()));
        }

        if let Ok(resp) = client
            .get("https://lrclib.net/api/get")
            .query(&params)
            .send()
            .await
        {
            if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let wait = parse_retry_after_secs(&resp);
                LRCLIB_BACKOFF_UNTIL.store(unix_now_secs().saturating_add(wait), Ordering::Relaxed);
                return Err(format!("LRCLIB rate-limited (retry after {wait}s)"));
            }
            if resp.status().is_success() {
                if let Ok(rec) = resp.json::<LrclibRecord>().await {
                    let has_any = rec
                        .synced_lyrics
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                        || rec
                            .plain_lyrics
                            .as_deref()
                            .is_some_and(|s| !s.trim().is_empty())
                        || rec.instrumental;
                    if has_any {
                        return Ok(Some(lrclib_to_cached(String::new(), &rec)));
                    }
                }
            }
        }
    }

    // 2. Search fallback
    let mut search_params: Vec<(&str, String)> = Vec::new();
    if let Some(artist_name) = clean_artist {
        search_params.push(("track_name", clean_title.to_string()));
        search_params.push(("artist_name", artist_name.to_string()));
    } else {
        search_params.push(("q", clean_title.to_string()));
    }

    let resp = client
        .get("https://lrclib.net/api/search")
        .query(&search_params)
        .send()
        .await
        .map_err(|e| format!("LRCLIB request failed: {e}"))?;

    if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let wait = parse_retry_after_secs(&resp);
        LRCLIB_BACKOFF_UNTIL.store(unix_now_secs().saturating_add(wait), Ordering::Relaxed);
        return Err(format!("LRCLIB rate-limited (retry after {wait}s)"));
    }

    // Only explicit 404/410 responses are treated as confirmed misses eligible for negative caching;
    // 5xx and other HTTP errors return Err so the caller does not poison the 7-day cache.
    if !resp.status().is_success() {
        return match resp.status() {
            reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE => Ok(None),
            status => Err(format!("LRCLIB returned HTTP {status}")),
        };
    }

    let candidates = resp
        .json::<Vec<LrclibRecord>>()
        .await
        .map_err(|e| format!("LRCLIB decode failed: {e}"))?;

    let chosen = select_best_candidate(
        &candidates,
        clean_title,
        clean_artist.unwrap_or(""),
        duration_ms,
    );
    Ok(chosen.map(|rec| lrclib_to_cached(String::new(), rec)))
}

/// Converts a wire [`LrclibRecord`] into a [`CachedLyricsRecord`] stamped with
/// the current Unix time and parsed `[offset:]`.
fn lrclib_to_cached(track_uri: String, rec: &LrclibRecord) -> CachedLyricsRecord {
    let parsed_offset = rec
        .synced_lyrics
        .as_deref()
        .map(|raw| parse_lrc(raw).offset_ms)
        .unwrap_or(0);
    CachedLyricsRecord {
        track_uri,
        source: "lrclib".to_string(),
        synced_lrc: rec
            .synced_lyrics
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string),
        plain_lyrics: rec
            .plain_lyrics
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string),
        instrumental: rec.instrumental,
        offset_ms: parsed_offset,
        fetched_at: unix_now_secs(),
    }
}

/// Evaluates offline lyrics sources in strict precedence order:
/// 1. `local_sidecar_text` (`LyricsSource::LocalLrc`)
/// 2. `embedded_text` (`LyricsSource::Embedded`)
/// 3. SQLite cache (`LyricsSource::LrclibCached`, or `LyricsSource::None` when a
///    negative cache row is younger than [`NEGATIVE_CACHE_TTL_SECS`]), skipped if
///    `force_refresh` is `true`.
///
/// Returns `None` when the caller should proceed to LRCLIB network resolution.
pub async fn resolve_lyrics_offline_first(
    db: &Arc<Database>,
    local_sidecar_text: Option<&str>,
    embedded_text: Option<&str>,
    track_uri: &str,
    force_refresh: bool,
) -> Option<LyricsResult> {
    if let Some(raw) = local_sidecar_text.filter(|s| !s.trim().is_empty()) {
        return Some(build_result_from_raw(
            track_uri.to_string(),
            LyricsSource::LocalLrc,
            Some(raw),
            None,
            false,
        ));
    }

    if let Some(raw) = embedded_text.filter(|s| !s.trim().is_empty()) {
        return Some(build_result_from_raw(
            track_uri.to_string(),
            LyricsSource::Embedded,
            Some(raw),
            None,
            false,
        ));
    }

    if !force_refresh {
        if let Ok(Some(cached)) = db.get_cached_lyrics(track_uri) {
            if cached.source == "none" {
                let age = unix_now_secs().saturating_sub(cached.fetched_at);
                if age < NEGATIVE_CACHE_TTL_SECS {
                    return Some(LyricsResult::empty(track_uri.to_string()));
                }
                return None;
            }
            return Some(build_result_from_raw(
                track_uri.to_string(),
                LyricsSource::LrclibCached,
                cached.synced_lrc.as_deref(),
                cached.plain_lyrics.as_deref(),
                cached.instrumental,
            ));
        }
    }

    None
}

/// Full lyrics resolution entry point invoked by Tauri IPC.
///
/// Runs offline sources first (avoiding embedded-tag reads when a sidecar `.lrc`
/// already exists), skips network lookups for [`MediaType::Audiobook`] or empty
/// titles, caches successful hits and confirmed `Ok(None)` misses (7-day TTL),
/// and falls back to any prior cached row when `force_refresh` fails offline.
pub async fn resolve_lyrics<R: Runtime>(
    app: &AppHandle<R>,
    db: &Arc<Database>,
    track_uri: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    media_type: MediaType,
    force_refresh: bool,
) -> Result<LyricsResult, String> {
    let sidecar = load_local_sidecar_text(app, db, &track_uri).await;
    let embedded = if sidecar.is_none() {
        load_embedded_lyrics_text(app, &track_uri).await
    } else {
        None
    };

    if let Some(hit) = resolve_lyrics_offline_first(
        db,
        sidecar.as_deref(),
        embedded.as_deref(),
        &track_uri,
        force_refresh,
    )
    .await
    {
        return Ok(hit);
    }

    if media_type == MediaType::Audiobook || title.trim().is_empty() {
        return Ok(LyricsResult::empty(track_uri));
    }

    match fetch_from_lrclib(&title, &artist, &album, duration_ms).await {
        Ok(Some(mut record)) => {
            record.track_uri = track_uri.clone();
            let _ = db.save_cached_lyrics(&record);
            Ok(build_result_from_raw(
                track_uri,
                LyricsSource::Lrclib,
                record.synced_lrc.as_deref(),
                record.plain_lyrics.as_deref(),
                record.instrumental,
            ))
        }
        Ok(None) => {
            let _ = db.save_cached_lyrics(&CachedLyricsRecord {
                track_uri: track_uri.clone(),
                source: "none".to_string(),
                synced_lrc: None,
                plain_lyrics: None,
                instrumental: false,
                offset_ms: 0,
                fetched_at: unix_now_secs(),
            });
            Ok(LyricsResult::empty(track_uri))
        }
        Err(_) => {
            // If offline during force_refresh, still return previously cached lyrics if available
            if force_refresh {
                if let Ok(Some(cached)) = db.get_cached_lyrics(&track_uri) {
                    if cached.source == "none" {
                        return Ok(LyricsResult::empty(track_uri));
                    }
                    return Ok(build_result_from_raw(
                        track_uri,
                        LyricsSource::LrclibCached,
                        cached.synced_lrc.as_deref(),
                        cached.plain_lyrics.as_deref(),
                        cached.instrumental,
                    ));
                }
            }
            Ok(LyricsResult::empty(track_uri))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_local_sidecar_lrc_before_cache_and_network() {
        tauri::async_runtime::block_on(async {
            let db = Arc::new(Database::open_in_memory().unwrap());
            let uri = "file:///music/everything_stays.mp3";
            db.save_cached_lyrics(&CachedLyricsRecord {
                track_uri: uri.to_string(),
                source: "lrclib".to_string(),
                synced_lrc: Some("[00:05.00]Cached line".to_string()),
                plain_lyrics: None,
                instrumental: false,
                offset_ms: 0,
                fetched_at: 100,
            })
            .unwrap();

            let res = resolve_lyrics_offline_first(
                &db,
                Some("[00:01.00]Local sidecar line"),
                Some("[00:02.00]Embedded line"),
                uri,
                false,
            )
            .await
            .unwrap();

            assert_eq!(res.source, LyricsSource::LocalLrc);
            assert!(res.synced);
            assert_eq!(res.lines[0].text, "Local sidecar line");
        });
    }

    #[test]
    fn returns_cached_lyrics_offline_without_network() {
        tauri::async_runtime::block_on(async {
            let db = Arc::new(Database::open_in_memory().unwrap());
            let uri = "file:///music/cached_song.flac";
            db.save_cached_lyrics(&CachedLyricsRecord {
                track_uri: uri.to_string(),
                source: "lrclib".to_string(),
                synced_lrc: Some(
                    "[00:03.50]Offline car lyrics\n[00:08.00]Second line".to_string(),
                ),
                plain_lyrics: Some("Offline car lyrics\nSecond line".to_string()),
                instrumental: false,
                offset_ms: 0,
                fetched_at: 123,
            })
            .unwrap();

            let res = resolve_lyrics_offline_first(&db, None, None, uri, false)
                .await
                .unwrap();
            assert_eq!(res.source, LyricsSource::LrclibCached);
            assert!(res.synced);
            assert_eq!(res.lines.len(), 2);
            assert_eq!(res.lines[0].time_ms, 3_500);
            assert_eq!(res.lines[1].text, "Second line");
        });
    }

    #[test]
    fn selects_best_lrclib_candidate_preferring_synced_and_duration() {
        let candidates = vec![
            LrclibRecord {
                track_name: "Get Lucky".into(),
                artist_name: "Daft Punk".into(),
                duration: Some(369.0),
                instrumental: false,
                plain_lyrics: Some("Plain only".into()),
                synced_lyrics: None,
            },
            LrclibRecord {
                track_name: "Get Lucky".into(),
                artist_name: "Daft Punk".into(),
                duration: Some(248.0),
                instrumental: false,
                plain_lyrics: Some("Synced text".into()),
                synced_lyrics: Some("[00:10.00]Like the legend of the phoenix".into()),
            },
        ];

        let picked = select_best_candidate(&candidates, "Get Lucky", "Daft Punk", 248_000).unwrap();
        assert_eq!(picked.duration, Some(248.0));
        assert!(picked.synced_lyrics.is_some());
    }

    #[test]
    #[ignore]
    fn live_lrclib_fetch_known_song() {
        tauri::async_runtime::block_on(async {
            let res = fetch_from_lrclib("Everything Stays", "Olivia Olson", "", 0)
                .await
                .expect("LRCLIB HTTP request should succeed")
                .expect("Expected lyrics match on LRCLIB");
            assert!(
                res.synced_lrc.is_some() || res.plain_lyrics.is_some(),
                "Expected synced or plain lyrics from LRCLIB"
            );
        });
    }

    #[test]
    fn negative_lyrics_cache_honors_ttl() {
        tauri::async_runtime::block_on(async {
            let db = Arc::new(Database::open_in_memory().unwrap());
            let uri = "file:///music/obscure.mp3";
            let now = unix_now_secs();

            // Fresh negative cache suppresses network lookup by returning empty result
            db.save_cached_lyrics(&CachedLyricsRecord {
                track_uri: uri.to_string(),
                source: "none".to_string(),
                synced_lrc: None,
                plain_lyrics: None,
                instrumental: false,
                offset_ms: 0,
                fetched_at: now,
            })
            .unwrap();
            let hit = resolve_lyrics_offline_first(&db, None, None, uri, false)
                .await
                .expect("Fresh negative cache should return empty result");
            assert_eq!(hit.source, LyricsSource::None);
            assert!(hit.lines.is_empty());

            // Expired negative cache returns None so caller retries network
            db.save_cached_lyrics(&CachedLyricsRecord {
                track_uri: uri.to_string(),
                source: "none".to_string(),
                synced_lrc: None,
                plain_lyrics: None,
                instrumental: false,
                offset_ms: 0,
                fetched_at: now - NEGATIVE_CACHE_TTL_SECS - 10,
            })
            .unwrap();
            let expired = resolve_lyrics_offline_first(&db, None, None, uri, false).await;
            assert!(expired.is_none(), "Expired negative cache should trigger retry");
        });
    }
}
