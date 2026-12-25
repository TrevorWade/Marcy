//! Spotify playlist, album, and track importer powered by `spotDL` + `FFmpeg`.
//!
//! ## Role in Marcy
//! - Called by Tauri IPC commands (`check_importer_status`, `install_importer_tools`,
//!   `uninstall_importer_tools`, `preview_spotify_url`, `start_spotify_import`,
//!   `cancel_spotify_import`, `read_clipboard_text`, `list_imports`).
//! - Emits `marcy://spotify-setup-progress`, `marcy://spotify-import-progress`, and
//!   `marcy://library-updated` events to the webview.
//! - After each import (even if cancelled), invokes [`crate::scanner::scan_folder`]
//!   so any tracks already written to disk appear in Marcy immediately.
//!
//! ## Platform split
//! - Desktop (`#[cfg(not(target_os = "android"))]`): manages optional downloaded
//!   `spotdl.exe` (Windows) and FFmpeg discovery, runs `spotdl download --simple-tui`
//!   in a hidden console window, tracks child PIDs for tree termination, and handles
//!   per-job credential temp dirs.
//! - Android (`#[cfg(target_os = "android")]`): stub module returning
//!   `supported: false` / explanatory errors (URL preview still works via HTTPS).
//!
//! ## Security & supply-chain invariants
//! - **spotDL binary allowlist & integrity**: [`validate_spotdl_download_url`] restricts
//!   initial asset and checksum URLs to
//!   `https://github.com/spotDL/spotify-downloader/releases/download/...` (no port, no
//!   userinfo). [`build_spotdl_download_client`] restricts redirects (max 5) to GitHub
//!   release hosts. Downloads are capped at [`MAX_SPOTDL_DOWNLOAD_BYTES`] (150 MiB),
//!   checksum files at [`MAX_SPOTDL_CHECKSUM_BYTES`] (64 KiB), and SHA-256 verification
//!   is mandatory before moving `spotdl.exe.part` to `spotdl.exe`.
//! - **SSRF redirect allowlists**: short Spotify links follow redirects (max 5) only
//!   within [`is_allowed_spotify_redirect_host`]; thumbnails follow redirects (max 3)
//!   only within [`is_allowed_spotify_cdn_host`] (raw IPs blocked) and are capped at
//!   [`MAX_THUMBNAIL_DOWNLOAD_BYTES`] (10 MiB); [`http_client`] disables redirects.
//!
//! ## Concurrency invariant (`uninstall_tools` vs `start_import`)
//! - `uninstall_tools` sets `installing = true` (`SeqCst`) **before** locking
//!   `active_job` and checking `.is_some()`.
//! - `start_import` locks `active_job` **before** checking `installing.load(SeqCst)`
//!   and writing `Some(job)`.
//! - Because both synchronize on `active_job` with `SeqCst` flag accesses, uninstall
//!   and import cannot overlap.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};

use crate::db::{Database, SpotifyImportRecord};
use crate::scanner::ArtCache;

/// Availability and source report for `spotDL` and `FFmpeg`, plus default download root.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImporterStatus {
    pub supported: bool,
    pub ready: bool,
    pub spotdl_found: bool,
    pub spotdl_source: Option<String>,
    pub spotdl_version: Option<String>,
    pub ffmpeg_found: bool,
    pub ffmpeg_source: Option<String>,
    pub default_download_root: String,
}

/// Summary returned after removing Marcy-managed `spotDL` tools and archive markers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallImporterResult {
    pub removed_tools_dir: bool,
    /// Currently always `false`; Marcy does not delete the user's shared `~/.spotdl` directory.
    pub removed_spotdl_home: bool,
    pub removed_archives: usize,
    pub bytes_freed: u64,
    pub status: ImporterStatus,
}

/// Resolved metadata and existing-library match for a pasted Spotify link.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyUrlPreview {
    /// Stable deduplication key formatted as `"{kind}:{spotify_id}"`.
    pub canonical_key: String,
    pub canonical_url: String,
    pub kind: String,
    pub spotify_id: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub existing_folder_id: Option<i64>,
    pub existing_folder_name: Option<String>,
    /// Unix timestamp of the last sync when `existing_folder_id` is present.
    pub last_synced_at: Option<i64>,
}

/// Event payload emitted on `marcy://spotify-setup-progress`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifySetupProgressEvent {
    pub phase: String,
    pub message: String,
    pub progress_pct: Option<u8>,
}

/// Compact per-track outcome attached to [`SpotifyImportProgressEvent::recent_event`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyTrackEvent {
    pub status: String,
    pub label: String,
}

/// Event payload emitted on `marcy://spotify-import-progress`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyImportProgressEvent {
    pub job_id: u64,
    pub phase: String,
    pub message: String,
    pub playlist_title: String,
    pub spotify_url: String,
    pub folder_id: Option<i64>,
    pub folder_path: Option<String>,
    pub total_tracks: Option<u32>,
    pub downloaded_count: u32,
    pub skipped_count: u32,
    pub failed_count: u32,
    pub current_track: Option<String>,
    pub recent_event: Option<SpotifyTrackEvent>,
    pub log_line: Option<String>,
    pub is_resync: bool,
    pub error: Option<String>,
}

/// Normalized Spotify playlist, album, or track target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSpotifyUrl {
    pub kind: String,
    pub spotify_id: String,
    /// Stable key formatted as `"{kind}:{spotify_id}"`.
    pub canonical_key: String,
    pub canonical_url: String,
}

/// Result of parsing a user-supplied Spotify URL, URI, or short link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSpotifyTarget {
    Direct(ParsedSpotifyUrl),
    /// Short redirector URL (`spotify.link` / `spoti.fi`) that must be resolved via HTTPS.
    ShortLink(String),
}

/// Classified output line emitted by `spotdl --simple-tui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotdlLineAction {
    TotalTracks(u32),
    Downloaded(String),
    Skipped(String),
    Failed(String),
    Log(String),
}

/// Handle to the currently executing desktop import job, shared between the
/// background worker thread and [`platform::cancel_import`].
#[cfg(not(target_os = "android"))]
struct ActiveJob {
    job_id: u64,
    cancel_flag: Arc<std::sync::atomic::AtomicBool>,
    child_pid: std::sync::Mutex<Option<u32>>,
}

/// Tauri-managed state coordinating desktop `spotDL` installs, uninstalls, and imports.
///
/// On drop (desktop), cancels any active import job and terminates its process tree.
pub struct SpotifyImporter {
    #[cfg(not(target_os = "android"))]
    active_job: std::sync::Mutex<Option<Arc<ActiveJob>>>,
    #[cfg(not(target_os = "android"))]
    next_job_id: std::sync::atomic::AtomicU64,
    #[cfg(not(target_os = "android"))]
    installing: std::sync::atomic::AtomicBool,
}

impl Default for SpotifyImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl SpotifyImporter {
    pub fn new() -> Self {
        Self {
            #[cfg(not(target_os = "android"))]
            active_job: std::sync::Mutex::new(None),
            #[cfg(not(target_os = "android"))]
            next_job_id: std::sync::atomic::AtomicU64::new(1),
            #[cfg(not(target_os = "android"))]
            installing: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

/// Maximum allowed size for the downloaded `spotdl.exe` binary (150 MiB).
const MAX_SPOTDL_DOWNLOAD_BYTES: u64 = 150 * 1024 * 1024;
/// Maximum allowed size for a GitHub release checksum file (64 KiB).
const MAX_SPOTDL_CHECKSUM_BYTES: usize = 64 * 1024;
/// Maximum allowed size for a downloaded Spotify playlist thumbnail (10 MiB).
const MAX_THUMBNAIL_DOWNLOAD_BYTES: usize = 10 * 1024 * 1024;
/// Required path prefix on `github.com` for both `spotdl.exe` binaries and checksum assets.
const SPOTDL_RELEASE_DOWNLOAD_PATH_PREFIX: &str =
    "/spotDL/spotify-downloader/releases/download/";

/// Host allowlist for resolving shortened Spotify links (`Policy::custom` SSRF guard).
fn is_allowed_spotify_redirect_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    matches!(
        h.as_str(),
        "open.spotify.com" | "play.spotify.com" | "spotify.link" | "spoti.fi" | "spotify.app.link"
    )
}

/// Host allowlist for Spotify cover-art CDNs; explicitly rejects raw IP literals.
fn is_allowed_spotify_cdn_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    if h.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    h == "scdn.co"
        || h.ends_with(".scdn.co")
        || h == "spotifycdn.com"
        || h.ends_with(".spotifycdn.com")
}

/// Host allowlist for GitHub release binary redirects.
fn is_allowed_github_download_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    matches!(
        h.as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

/// Ensures an initial `spotDL` asset or checksum URL uses HTTPS on `github.com`
/// with no custom port, no embedded credentials, and the exact upstream releases prefix.
fn validate_spotdl_download_url(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| "Invalid spotDL download URL.".to_string())?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("github.com"))
        || !parsed.path().starts_with(SPOTDL_RELEASE_DOWNLOAD_PATH_PREFIX)
    {
        return Err("Refusing to download spotDL from an untrusted URL.".to_string());
    }
    Ok(())
}

/// Validates and normalizes an oEmbed thumbnail URL against [`is_allowed_spotify_cdn_host`],
/// rejecting non-HTTPS schemes, custom ports, userinfo, and raw IP hosts.
fn validate_spotify_thumbnail_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?;
    if !is_allowed_spotify_cdn_host(host) {
        return None;
    }
    Some(parsed.to_string())
}

/// Shared HTTP client with redirects disabled (15 s timeout), used for Spotify oEmbed
/// and GitHub Releases API metadata requests.
fn http_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let ua = format!(
            "Marcy/{} (https://github.com/TrevorWade/Marcy)",
            env!("CARGO_PKG_VERSION")
        );
        Client::builder()
            .user_agent(ua)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .expect("failed to build HTTP client")
    })
}

/// Shared HTTP client for expanding short Spotify links (`spotify.link`, `spoti.fi`).
/// Enforces max 5 HTTPS redirects restricted to [`is_allowed_spotify_redirect_host`].
fn spotify_redirect_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let ua = format!(
            "Marcy/{} (https://github.com/TrevorWade/Marcy)",
            env!("CARGO_PKG_VERSION")
        );
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("Too many redirects while resolving Spotify link.");
            }
            let url = attempt.url();
            if url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.host_str().is_some_and(is_allowed_spotify_redirect_host)
            {
                attempt.follow()
            } else {
                attempt.error("Blocked redirect outside allowed Spotify domains.")
            }
        });
        Client::builder()
            .user_agent(ua)
            .redirect(policy)
            .timeout(Duration::from_secs(15))
            .build()
            .expect("failed to build Spotify redirect HTTP client")
    })
}

/// Builds an HTTP client for downloading `spotDL` binaries and checksum assets.
/// Enforces max 5 HTTPS redirects restricted to [`is_allowed_github_download_host`].
fn build_spotdl_download_client(timeout_secs: u64) -> Result<Client, String> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many redirects while downloading spotDL.");
        }
        let url = attempt.url();
        if url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(is_allowed_github_download_host)
        {
            attempt.follow()
        } else {
            attempt.error("Blocked redirect outside allowed GitHub release hosts.")
        }
    });
    Client::builder()
        .user_agent(format!(
            "Marcy/{} (https://github.com/TrevorWade/Marcy)",
            env!("CARGO_PKG_VERSION")
        ))
        .redirect(policy)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| e.to_string())
}

/// Builds an HTTP client for fetching Spotify playlist thumbnails.
/// Enforces max 3 HTTPS redirects restricted to [`is_allowed_spotify_cdn_host`].
fn build_thumbnail_client() -> Result<Client, String> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 3 {
            return attempt.error("Too many redirects while fetching thumbnail.");
        }
        let url = attempt.url();
        if url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(is_allowed_spotify_cdn_host)
        {
            attempt.follow()
        } else {
            attempt.error("Blocked thumbnail redirect outside Spotify CDN.")
        }
    });
    Client::builder()
        .user_agent(format!(
            "Marcy/{} (https://github.com/TrevorWade/Marcy)",
            env!("CARGO_PKG_VERSION")
        ))
        .redirect(policy)
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "android"))]
impl Drop for SpotifyImporter {
    fn drop(&mut self) {
        let _ = platform::cancel_import(self);
    }
}

/// Parses a Spotify URL (`open.spotify.com`, `play.spotify.com`), `spotify:` URI,
/// or short link (`spotify.link`, `spoti.fi`) into a canonical target.
///
/// Strips optional `/intl-<locale>` and `/embed` path prefixes and only accepts
/// `playlist`, `album`, or `track` IDs matching 10..=40 ASCII alphanumeric chars.
pub fn parse_spotify_url(raw: &str) -> Result<ParsedSpotifyTarget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Paste a Spotify playlist, album, or track link first.".to_string());
    }

    // Handle spotify:playlist:<id> URI syntax
    if let Some(rest) = trimmed.strip_prefix("spotify:") {
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() >= 2 {
            let kind = parts[0].to_ascii_lowercase();
            let id = parts[1].split('?').next().unwrap_or("").trim();
            if is_supported_kind(&kind) && is_valid_spotify_id(id) {
                return Ok(ParsedSpotifyTarget::Direct(ParsedSpotifyUrl {
                    canonical_key: format!("{kind}:{id}"),
                    canonical_url: format!("https://open.spotify.com/{kind}/{id}"),
                    kind,
                    spotify_id: id.to_string(),
                }));
            }
        }
        return Err("Unrecognized Spotify URI. Expected spotify:playlist:<id>.".to_string());
    }

    // Strip any scheme prefix to inspect host & path cleanly without extra URL crate deps
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| {
            "Invalid link. Copy a link starting with https://open.spotify.com/...".to_string()
        })?;

    let host_and_path = without_scheme.split('#').next().unwrap_or(without_scheme);
    let (host_raw, path_and_query) = match host_and_path.split_once('/') {
        Some((h, p)) => (h, p),
        None => {
            return Err("Link is missing a Spotify playlist, album, or track path.".to_string());
        }
    };
    let host = host_raw.to_ascii_lowercase();

    if host == "spotify.link" || host == "spoti.fi" {
        let clean_url = format!("https://{host}/{path_and_query}");
        return Ok(ParsedSpotifyTarget::ShortLink(clean_url));
    }

    if host != "open.spotify.com" && host != "play.spotify.com" {
        return Err("Please paste an open.spotify.com playlist, album, or track link.".to_string());
    }

    let path_only = path_and_query.split('?').next().unwrap_or(path_and_query);
    let mut segments: Vec<&str> = path_only.split('/').filter(|s| !s.is_empty()).collect();

    // Strip optional locale segment like intl-en or intl-es
    if let Some(first) = segments.first() {
        if first.starts_with("intl-") {
            segments.remove(0);
        }
    }

    // Strip optional /embed prefix if user copied an embed URL
    if segments.first().copied() == Some("embed") {
        segments.remove(0);
    }

    if segments.len() >= 2 {
        let kind = segments[0].to_ascii_lowercase();
        let id = segments[1].trim();
        if is_supported_kind(&kind) && is_valid_spotify_id(id) {
            return Ok(ParsedSpotifyTarget::Direct(ParsedSpotifyUrl {
                canonical_key: format!("{kind}:{id}"),
                canonical_url: format!("https://open.spotify.com/{kind}/{id}"),
                kind,
                spotify_id: id.to_string(),
            }));
        }
    }

    Err("Supported Spotify links are playlists, albums, or tracks (open.spotify.com/playlist/...).".to_string())
}

fn is_supported_kind(kind: &str) -> bool {
    matches!(kind, "playlist" | "album" | "track")
}

fn is_valid_spotify_id(id: &str) -> bool {
    let len = id.len();
    (10..=40).contains(&len) && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Sanitizes a Spotify playlist/album title into a filesystem-safe folder name
/// compatible with both Windows and Android storage.
///
/// Replaces Windows-illegal characters (`< > : " / \ | ? *`) and control chars with
/// spaces, collapses whitespace, trims leading/trailing dots and spaces, truncates to
/// 80 chars, and substitutes `"Spotify <id prefix>"` when empty or matching a Windows
/// reserved device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`9`, `LPT1`–`9`).
pub fn sanitize_folder_name(title: &str, fallback_id: &str) -> String {
    let cleaned_chars: String = title
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            _ => c,
        })
        .collect();

    let collapsed = cleaned_chars
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c.is_whitespace());

    let mut out: String = trimmed.chars().take(80).collect();
    out = out
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();

    if out.is_empty() || is_windows_reserved_name(&out) {
        let short_id: String = fallback_id.chars().take(8).collect();
        if short_id.is_empty() {
            "Spotify Import".to_string()
        } else {
            format!("Spotify {short_id}")
        }
    } else {
        out
    }
}

/// Returns `true` if `name`'s stem (before the first `.`) matches a Windows reserved device name.
fn is_windows_reserved_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or(&upper);
    matches!(
        stem,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Strips ANSI CSI escape sequences (`\x1b[...@-~`) and control characters
/// (preserving `\t`) from `spotDL` console output.
pub fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
        }
    }
    out
}

/// Parses a single stripped output line from `spotdl --simple-tui` into progress
/// actions while routing Python/`rich` logging noise safely to [`SpotdlLineAction::Log`].
pub fn parse_spotdl_line(raw_line: &str) -> SpotdlLineAction {
    let line = strip_ansi_codes(raw_line).trim().to_string();
    if line.is_empty() {
        return SpotdlLineAction::Log(String::new());
    }

    // Python / rich logging traceback noise should only appear in raw logs, never parsed as tracks/errors
    if is_python_logging_noise(&line) {
        return SpotdlLineAction::Log(line);
    }

    // "Found 24 songs in Road Trip (Playlist)" or "Found 1 song in ..."
    if let Some(rest) = line.strip_prefix("Found ") {
        if let Some(num_str) = rest.split_whitespace().next() {
            if rest.contains(" song") {
                if let Ok(count) = num_str.parse::<u32>() {
                    return SpotdlLineAction::TotalTracks(count);
                }
            }
        }
    }

    // "Downloaded \"Artist - Title\": https://..." or "Downloaded Artist - Title"
    if let Some(rest) = line.strip_prefix("Downloaded ") {
        let label = extract_track_label(rest);
        if !label.is_empty() {
            return SpotdlLineAction::Downloaded(label);
        }
    }

    // "Skipping Artist - Title (file already exists)" or "Skipping \"Artist - Title\"..."
    if let Some(rest) = line.strip_prefix("Skipping ") {
        let label = extract_track_label(rest);
        return SpotdlLineAction::Skipped(if label.is_empty() { line } else { label });
    }
    if line.to_ascii_lowercase().contains("already exists") && !line.contains("Error") {
        let label = extract_track_label(&line);
        return SpotdlLineAction::Skipped(if label.is_empty() { line } else { label });
    }

    // Errors / rate limits
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("audioprovidererror")
        || lower.starts_with("lookuperror")
        || lower.starts_with("ffmpegerror")
        || lower.starts_with("error:")
        || lower.contains("429")
        || lower.contains("rate/request limit")
        || lower.contains("rate limit")
    {
        return SpotdlLineAction::Failed(line);
    }

    SpotdlLineAction::Log(line)
}

/// Identifies Python traceback and `rich` logging lines that contain template text
/// like `'Skipping %s (file already exists)'` so they never skew track counters.
fn is_python_logging_noise(line: &str) -> bool {
    line.starts_with("--- Logging error ---")
        || line.starts_with("Traceback (most recent call last):")
        || line.starts_with("File \"")
        || line.starts_with("Message:")
        || line.starts_with("Arguments:")
        || line.starts_with("Call stack:")
        || line.contains("rich\\logging.py")
        || line.contains("rich/logging.py")
        || line.contains("logging\\__init__.py")
        || line.contains("logging/__init__.py")
}

fn extract_track_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(after_open) = trimmed.strip_prefix('"') {
        if let Some(end_quote) = after_open.find('"') {
            return after_open[..end_quote].trim().to_string();
        }
    }
    // Strip trailing ": https://..." and repeated status parentheticals like "(file already exists) (duplicate)"
    let mut current = trimmed.split(": http").next().unwrap_or(trimmed).trim();
    loop {
        let Some(idx) = current.rfind(" (") else {
            break;
        };
        if !current.ends_with(')') {
            break;
        }
        let tail = current[idx..].to_ascii_lowercase();
        if tail.contains("exist")
            || tail.contains("duplicate")
            || tail.contains("skip")
            || tail.contains("archive")
        {
            current = current[..idx].trim();
        } else {
            break;
        }
    }
    current.trim().trim_matches('"').to_string()
}

#[derive(Debug, Deserialize)]
struct SpotifyOEmbedResponse {
    #[serde(default)]
    title: String,
    #[serde(default)]
    thumbnail_url: Option<String>,
}

async fn resolve_spotify_target(raw_url: &str) -> Result<ParsedSpotifyUrl, String> {
    match parse_spotify_url(raw_url)? {
        ParsedSpotifyTarget::Direct(parsed) => Ok(parsed),
        ParsedSpotifyTarget::ShortLink(short_url) => {
            let resp = spotify_redirect_client()
                .get(&short_url)
                .send()
                .await
                .map_err(|e| format!("Failed to resolve short Spotify link: {e}"))?;
            let final_url = resp.url().as_str().to_string();
            match parse_spotify_url(&final_url)? {
                ParsedSpotifyTarget::Direct(parsed) => Ok(parsed),
                ParsedSpotifyTarget::ShortLink(_) => Err(
                    "Short Spotify link did not redirect to a playlist, album, or track."
                        .to_string(),
                ),
            }
        }
    }
}

async fn fetch_spotify_oembed(canonical_url: &str) -> Option<SpotifyOEmbedResponse> {
    let resp = http_client()
        .get("https://open.spotify.com/oembed")
        .query(&[("url", canonical_url)])
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<SpotifyOEmbedResponse>().await.ok()
}

/// Resolves a raw Spotify link (following allowlisted redirects for short links)
/// and fetches optional title/thumbnail metadata via Spotify oEmbed plus any
/// matching existing Marcy library folder.
pub async fn preview_spotify_url(
    db: &Arc<Database>,
    raw_url: &str,
) -> Result<SpotifyUrlPreview, String> {
    let parsed = resolve_spotify_target(raw_url).await?;
    let oembed = fetch_spotify_oembed(&parsed.canonical_url).await;

    let default_title = match parsed.kind.as_str() {
        "album" => format!(
            "Spotify Album {}",
            parsed.spotify_id.chars().take(6).collect::<String>()
        ),
        "track" => "Spotify Singles".to_string(),
        _ => format!(
            "Spotify Playlist {}",
            parsed.spotify_id.chars().take(6).collect::<String>()
        ),
    };

    let title = oembed
        .as_ref()
        .map(|o| o.title.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or(default_title);
    let thumbnail_url = oembed
        .and_then(|o| o.thumbnail_url)
        .and_then(|s| validate_spotify_thumbnail_url(&s));

    let existing = db.find_spotify_import_by_key(&parsed.canonical_key)?;
    let (existing_folder_id, existing_folder_name, last_synced_at) = match existing {
        Some(rec) => match db.get_folder(rec.folder_id)? {
            Some(folder) => (Some(folder.id), Some(folder.name), rec.last_synced_at),
            None => (None, None, None),
        },
        None => (None, None, None),
    };

    Ok(SpotifyUrlPreview {
        canonical_key: parsed.canonical_key,
        canonical_url: parsed.canonical_url,
        kind: parsed.kind,
        spotify_id: parsed.spotify_id,
        title,
        thumbnail_url,
        existing_folder_id,
        existing_folder_name,
        last_synced_at,
    })
}

#[cfg(target_os = "android")]
mod platform {
    use super::*;

    pub fn check_status<R: Runtime>(app: &AppHandle<R>) -> ImporterStatus {
        let _ = app;
        ImporterStatus {
            supported: false,
            ready: false,
            spotdl_found: false,
            spotdl_source: None,
            spotdl_version: None,
            ffmpeg_found: false,
            ffmpeg_source: None,
            default_download_root: String::new(),
        }
    }

    /// Android stub: returns an unsupported error (direct `spotDL` downloads are desktop-only).
    pub async fn install_tools<R: Runtime>(
        app: AppHandle<R>,
        importer: Arc<SpotifyImporter>,
    ) -> Result<ImporterStatus, String> {
        let _ = (app, importer);
        Err("Spotify direct download runs on Marcy Desktop (Windows/PC). Copy downloaded playlist folders to your phone and pick them with Add Music Folder.".to_string())
    }

    /// Android stub: returns an error because `spotDL` is never installed on Android.
    pub async fn uninstall_tools<R: Runtime>(
        app: AppHandle<R>,
        db: Arc<Database>,
        importer: Arc<SpotifyImporter>,
    ) -> Result<UninstallImporterResult, String> {
        let _ = (app, db, importer);
        Err("spotDL is not installed on Android.".to_string())
    }

    /// Android stub: returns an unsupported error (direct `spotDL` downloads are desktop-only).
    pub async fn start_import<R: Runtime>(
        app: AppHandle<R>,
        db: Arc<Database>,
        art_cache: Arc<ArtCache>,
        importer: Arc<SpotifyImporter>,
        raw_url: String,
        force_folder_id: Option<i64>,
    ) -> Result<u64, String> {
        let _ = (app, db, art_cache, importer, raw_url, force_folder_id);
        Err("Spotify direct download runs on Marcy Desktop (Windows/PC). Copy downloaded playlist folders to your phone and pick them with Add Music Folder.".to_string())
    }

    /// Android stub: no-op returning `Ok(false)`.
    pub fn cancel_import(importer: &SpotifyImporter) -> Result<bool, String> {
        let _ = importer;
        Ok(false)
    }

    pub fn read_clipboard_text() -> Result<String, String> {
        Err("Clipboard paste helper is only available on desktop.".to_string())
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::io::{BufReader, Read};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::time::Instant;
    use tauri::{Emitter, Manager};

    use crate::db::{FolderKind, ImporterSettings};
    use crate::scanner;

    #[cfg(target_os = "windows")]
    use std::os::windows::process::CommandExt;

    #[cfg(target_os = "windows")]
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn apply_hidden_window(cmd: &mut Command) {
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = cmd;
        }
    }

    #[derive(Debug, Clone)]
    enum SpotdlRunner {
        Binary { path: PathBuf, source: String },
        PythonModule { python: String, source: String },
    }

    impl SpotdlRunner {
        fn build_command(&self) -> Command {
            let mut cmd = match self {
                Self::Binary { path, .. } => Command::new(path),
                Self::PythonModule { python, .. } => {
                    let mut c = Command::new(python);
                    c.args(["-m", "spotdl"]);
                    c
                }
            };
            cmd.stdin(Stdio::null());
            cmd.env("PYTHONUTF8", "1");
            cmd.env("PYTHONIOENCODING", "utf-8");
            cmd.env("PYTHONUNBUFFERED", "1");
            cmd.env("TERM", "dumb");
            cmd.env("NO_COLOR", "1");
            cmd.env("CLICOLOR", "0");
            cmd.env("FORCE_COLOR", "0");
            cmd.env("COLUMNS", "200");
            cmd.env("LINES", "50");
            apply_hidden_window(&mut cmd);
            cmd
        }

        fn source_label(&self) -> &str {
            match self {
                Self::Binary { source, .. } => source,
                Self::PythonModule { source, .. } => source,
            }
        }
    }

    fn tools_dir<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
        app.path().app_data_dir().ok().map(|d| d.join("tools"))
    }

    fn managed_spotdl_path<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
        let exe = if cfg!(target_os = "windows") {
            "spotdl.exe"
        } else {
            "spotdl"
        };
        tools_dir(app).map(|d| d.join(exe))
    }

    fn spotdl_home_ffmpeg_path() -> Option<PathBuf> {
        let home = if cfg!(target_os = "windows") {
            std::env::var_os("USERPROFILE")
        } else {
            std::env::var_os("HOME")
        }?;
        let exe = if cfg!(target_os = "windows") {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        Some(PathBuf::from(home).join(".spotdl").join(exe))
    }

    fn run_version_probe(mut cmd: Command) -> Option<String> {
        let out = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let combined = if stdout.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        combined
            .lines()
            .next()
            .map(|l| l.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn detect_spotdl<R: Runtime>(app: &AppHandle<R>) -> Option<(SpotdlRunner, Option<String>)> {
        if let Some(managed) = managed_spotdl_path(app) {
            if managed.is_file() {
                let runner = SpotdlRunner::Binary {
                    path: managed,
                    source: "Marcy Managed".to_string(),
                };
                let mut cmd = runner.build_command();
                cmd.arg("--version");
                let ver = run_version_probe(cmd);
                return Some((runner, ver));
            }
        }

        // Check spotdl on PATH
        {
            let runner = SpotdlRunner::Binary {
                path: PathBuf::from("spotdl"),
                source: "System PATH".to_string(),
            };
            let mut cmd = runner.build_command();
            cmd.arg("--version");
            if let Some(ver) = run_version_probe(cmd) {
                return Some((runner, Some(ver)));
            }
        }

        // Check python -m spotdl
        let py_candidates = if cfg!(target_os = "windows") {
            &["python", "py"][..]
        } else {
            &["python3", "python"][..]
        };
        for py in py_candidates {
            let runner = SpotdlRunner::PythonModule {
                python: (*py).to_string(),
                source: format!("{py} -m spotdl"),
            };
            let mut cmd = runner.build_command();
            cmd.arg("--version");
            if let Some(ver) = run_version_probe(cmd) {
                return Some((runner, Some(ver)));
            }
        }

        None
    }

    fn detect_ffmpeg<R: Runtime>(app: &AppHandle<R>) -> Option<(Option<PathBuf>, String)> {
        let exe = if cfg!(target_os = "windows") {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };

        if let Some(dir) = tools_dir(app) {
            let local = dir.join(exe);
            if local.is_file() {
                return Some((Some(local), "Marcy Managed".to_string()));
            }
        }

        if let Some(dot_spotdl) = spotdl_home_ffmpeg_path() {
            if dot_spotdl.is_file() {
                return Some((Some(dot_spotdl), "spotDL Cache".to_string()));
            }
        }

        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-version").stdin(Stdio::null());
        apply_hidden_window(&mut cmd);
        if run_version_probe(cmd).is_some() {
            return Some((None, "System PATH".to_string()));
        }

        None
    }

    pub fn resolve_default_download_root<R: Runtime>(app: &AppHandle<R>) -> String {
        if let Ok(audio) = app.path().audio_dir() {
            return audio.join("Marcy Imports").to_string_lossy().to_string();
        }
        if let Ok(data) = app.path().app_data_dir() {
            return data.join("imports").to_string_lossy().to_string();
        }
        "Marcy Imports".to_string()
    }

    pub fn check_status<R: Runtime>(app: &AppHandle<R>) -> ImporterStatus {
        let default_download_root = resolve_default_download_root(app);
        let spotdl = detect_spotdl(app);
        let ffmpeg = detect_ffmpeg(app);

        let spotdl_found = spotdl.is_some();
        let ffmpeg_found = ffmpeg.is_some();

        ImporterStatus {
            supported: true,
            ready: spotdl_found && ffmpeg_found,
            spotdl_found,
            spotdl_source: spotdl.as_ref().map(|(r, _)| r.source_label().to_string()),
            spotdl_version: spotdl.and_then(|(_, v)| v),
            ffmpeg_found,
            ffmpeg_source: ffmpeg.map(|(_, s)| s),
            default_download_root,
        }
    }

    fn emit_setup<R: Runtime>(
        app: &AppHandle<R>,
        phase: &str,
        message: impl Into<String>,
        progress_pct: Option<u8>,
    ) {
        let _ = app.emit(
            "marcy://spotify-setup-progress",
            SpotifySetupProgressEvent {
                phase: phase.to_string(),
                message: message.into(),
                progress_pct,
            },
        );
    }

    #[derive(Deserialize)]
    struct GitHubRelease {
        tag_name: String,
        #[serde(default)]
        assets: Vec<GitHubAsset>,
    }

    #[derive(Deserialize)]
    pub(super) struct GitHubAsset {
        pub(super) name: String,
        pub(super) browser_download_url: String,
        #[serde(default)]
        pub(super) digest: Option<String>,
    }

    fn is_valid_sha256_hex(s: &str) -> bool {
        s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
    }

    /// Returns the SHA-256 hex digest from GitHub's asset `digest` field
    /// (`"sha256:<64 hex>"` or `"SHA256:<64 hex>"`), if present and valid.
    pub(super) fn parse_asset_sha256_digest(asset: &GitHubAsset) -> Option<String> {
        let raw = asset.digest.as_deref()?.trim();
        let hex = raw
            .strip_prefix("sha256:")
            .or_else(|| raw.strip_prefix("SHA256:"))?;
        is_valid_sha256_hex(hex).then(|| hex.to_ascii_lowercase())
    }

    /// Extracts a 64-char SHA-256 hex digest for `asset_name` from a checksum file.
    ///
    /// Supports standard `<hex>  [*|./]<filename>` lines; `allow_bare_hash` is only
    /// enabled for dedicated per-asset `<asset>.sha256[sum]` files.
    pub(super) fn find_checksum_in_text(
        text: &str,
        asset_name: &str,
        allow_bare_hash: bool,
    ) -> Option<String> {
        let target_lower = asset_name.trim().to_ascii_lowercase();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let first = parts.next()?;
            let second = parts.next();
            if let Some(name) = second {
                let normalized_name = name
                    .trim_start_matches('*')
                    .trim_start_matches("./")
                    .to_ascii_lowercase();
                if normalized_name == target_lower && is_valid_sha256_hex(first) {
                    return Some(first.to_ascii_lowercase());
                }
            } else if allow_bare_hash && is_valid_sha256_hex(first) {
                return Some(first.to_ascii_lowercase());
            }
        }
        None
    }

    /// Reads a response body up to `max_bytes`, returning `None` if `Content-Length`
    /// or accumulated chunk bytes exceed the cap.
    async fn read_body_capped(mut resp: reqwest::Response, max_bytes: usize) -> Option<Vec<u8>> {
        if resp.content_length().unwrap_or(0) > max_bytes as u64 {
            return None;
        }
        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.ok()? {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return None;
            }
            buf.extend_from_slice(&chunk);
        }
        Some(buf)
    }

    fn hex_lower(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    /// Resolves the expected SHA-256 digest for a `spotDL` release binary.
    ///
    /// Lookup order:
    /// 1. GitHub API asset `digest` field.
    /// 2. Dedicated `<asset>.sha256` / `<asset>.sha256sum` assets (bare hash allowed).
    /// 3. Aggregate `sha256sums[.txt]` / `checksums.txt` / `sha256sum.txt` assets
    ///    (filename match required).
    ///
    /// Every checksum asset URL is validated with [`validate_spotdl_download_url`]
    /// and capped at [`MAX_SPOTDL_CHECKSUM_BYTES`]. Returns `Err` if no digest is found.
    async fn resolve_expected_sha256(
        asset: &GitHubAsset,
        all_assets: &[GitHubAsset],
    ) -> Result<String, String> {
        if let Some(d) = parse_asset_sha256_digest(asset) {
            return Ok(d);
        }

        let cs_client = build_spotdl_download_client(30)?;
        let asset_lower = asset.name.to_ascii_lowercase();
        let exact_names = [
            format!("{asset_lower}.sha256"),
            format!("{asset_lower}.sha256sum"),
        ];
        let mut candidates: Vec<(&GitHubAsset, bool)> = Vec::new();
        for a in all_assets {
            let n = a.name.to_ascii_lowercase();
            if exact_names.iter().any(|e| e == &n) {
                candidates.push((a, true));
            }
        }
        for a in all_assets {
            let n = a.name.to_ascii_lowercase();
            if matches!(
                n.as_str(),
                "sha256sums" | "sha256sums.txt" | "checksums.txt" | "sha256sum.txt"
            ) {
                candidates.push((a, false));
            }
        }

        for (cs, allow_bare) in candidates {
            if validate_spotdl_download_url(&cs.browser_download_url).is_ok() {
                if let Ok(resp) = cs_client.get(&cs.browser_download_url).send().await {
                    if resp.status().is_success() {
                        if let Some(bytes) = read_body_capped(resp, MAX_SPOTDL_CHECKSUM_BYTES).await
                        {
                            let text = String::from_utf8_lossy(&bytes);
                            if let Some(d) =
                                find_checksum_in_text(&text, &asset.name, allow_bare)
                            {
                                return Ok(d);
                            }
                        }
                    }
                }
            }
        }

        Err(
            "GitHub release did not publish a SHA-256 digest for spotDL; refusing to run an unverified binary. Install spotDL manually with `pip install spotdl` or `uv tool install spotdl`."
                .to_string(),
        )
    }

    /// Removes leftover `job-cred-*` temporary config directories from prior crashes.
    fn cleanup_stale_cred_dirs(tools_root: &Path) {
        if let Ok(entries) = std::fs::read_dir(tools_root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().starts_with("job-cred-") {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
    }

    /// RAII guard that removes a `.part` download file unless disarmed after rename.
    struct PartFileGuard {
        path: PathBuf,
        armed: bool,
    }

    impl Drop for PartFileGuard {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    /// RAII guard that deletes a temporary directory on scope exit (used for per-job
    /// Spotify credential config files).
    struct TempDirCleanup(PathBuf);

    impl Drop for TempDirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Picks the Windows `spotdl*.exe` asset from a GitHub release, preferring `win32`,
    /// then `win64`, then any asset containing `win`.
    pub(super) fn select_windows_asset(assets: &[GitHubAsset]) -> Option<&GitHubAsset> {
        assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.starts_with("spotdl") && n.ends_with(".exe") && n.contains("win32")
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let n = a.name.to_ascii_lowercase();
                    n.starts_with("spotdl") && n.ends_with(".exe") && n.contains("win64")
                })
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let n = a.name.to_ascii_lowercase();
                    n.starts_with("spotdl") && n.ends_with(".exe") && n.contains("win")
                })
            })
    }

    /// Downloads and verifies `spotDL` (Windows) and runs `spotdl --download-ffmpeg`
    /// if FFmpeg is not already available.
    ///
    /// Serialized against both concurrent installs and [`uninstall_tools`] via
    /// `importer.installing` (`compare_exchange(false, true, SeqCst, SeqCst)`).
    /// Verifies SHA-256 while streaming to `spotdl.exe.part` under the 150 MiB cap
    /// and refuses to finalize on missing or mismatched digests.
    pub async fn install_tools<R: Runtime>(
        app: AppHandle<R>,
        importer: Arc<SpotifyImporter>,
    ) -> Result<ImporterStatus, String> {
        if importer
            .installing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("Importer setup is already running.".to_string());
        }

        struct ResetFlag<'a>(&'a AtomicBool);
        impl Drop for ResetFlag<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ResetFlag(&importer.installing);

        emit_setup(&app, "checking", "Checking existing tools...", Some(5));

        let app_clone = app.clone();
        let initial = tauri::async_runtime::spawn_blocking(move || check_status(&app_clone))
            .await
            .map_err(|e| e.to_string())?;

        if initial.ready {
            emit_setup(&app, "done", "spotDL and FFmpeg are ready.", Some(100));
            return Ok(initial);
        }

        let tools_root = tools_dir(&app)
            .ok_or_else(|| "Failed to resolve Marcy app_data_dir".to_string())?;
        std::fs::create_dir_all(&tools_root)
            .map_err(|e| format!("Failed to create tools directory: {e}"))?;

        if !initial.spotdl_found {
            if !cfg!(target_os = "windows") {
                let msg = "spotDL binary auto-install is available on Windows; install spotdl with `pip install spotdl` or `uv tool install spotdl` on this OS.";
                emit_setup(&app, "error", msg, None);
                return Err(msg.to_string());
            }

            emit_setup(
                &app,
                "downloading-spotdl",
                "Fetching latest spotDL release from GitHub...",
                Some(10),
            );

            let release_resp = http_client()
                .get("https://api.github.com/repos/spotDL/spotify-downloader/releases/latest")
                .send()
                .await
                .map_err(|e| format!("Failed to reach GitHub Releases: {e}"))?;

            if !release_resp.status().is_success() {
                let msg = format!(
                    "GitHub Releases API returned HTTP {}",
                    release_resp.status()
                );
                emit_setup(&app, "error", &msg, None);
                return Err(msg);
            }

            let release: GitHubRelease = release_resp
                .json()
                .await
                .map_err(|e| format!("Failed to parse GitHub release metadata: {e}"))?;

            let asset = select_windows_asset(&release.assets).ok_or_else(|| {
                "No Windows spotDL .exe asset found in the latest release.".to_string()
            })?;

            validate_spotdl_download_url(&asset.browser_download_url).inspect_err(|msg| {
                emit_setup(&app, "error", msg, None);
            })?;

            let dl_client = build_spotdl_download_client(300)?;
            let expected_sha256 = resolve_expected_sha256(asset, &release.assets)
                .await
                .inspect_err(|msg| {
                    emit_setup(&app, "error", msg, None);
                })?;

            emit_setup(
                &app,
                "downloading-spotdl",
                format!("Downloading {} ({})...", asset.name, release.tag_name),
                Some(15),
            );

            let mut resp = dl_client
                .get(&asset.browser_download_url)
                .send()
                .await
                .map_err(|e| format!("Failed to download spotDL binary: {e}"))?;

            if !resp.status().is_success() {
                let msg = format!("spotDL download failed with HTTP {}", resp.status());
                emit_setup(&app, "error", &msg, None);
                return Err(msg);
            }

            let total_bytes = resp.content_length().unwrap_or(0);
            if total_bytes > MAX_SPOTDL_DOWNLOAD_BYTES {
                let msg = "spotDL download exceeds the 150 MB safety limit.".to_string();
                emit_setup(&app, "error", &msg, None);
                return Err(msg);
            }

            let final_path = tools_root.join("spotdl.exe");
            let part_path = tools_root.join("spotdl.exe.part");
            let mut part_guard = PartFileGuard {
                path: part_path.clone(),
                armed: true,
            };
            let mut file = tokio_or_std_write_file(&part_path)?;
            let mut downloaded: u64 = 0;
            let mut last_pct: u8 = 15;
            let mut hasher = sha2::Sha256::new();

            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| format!("Download interrupted: {e}"))?
            {
                use sha2::Digest;
                use std::io::Write;
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if downloaded > MAX_SPOTDL_DOWNLOAD_BYTES {
                    let msg = "spotDL download exceeded the 150 MB safety limit.".to_string();
                    emit_setup(&app, "error", &msg, None);
                    return Err(msg);
                }
                hasher.update(&chunk);
                file.write_all(&chunk)
                    .map_err(|e| format!("Failed writing spotdl.exe: {e}"))?;
                if total_bytes > 0 {
                    let pct = (15 + ((downloaded * 55) / total_bytes)).min(70) as u8;
                    if pct >= last_pct + 4 || pct == 70 {
                        last_pct = pct;
                        emit_setup(
                            &app,
                            "downloading-spotdl",
                            format!(
                                "Downloading spotDL ({:.1} / {:.1} MB)...",
                                downloaded as f64 / 1_048_576.0,
                                total_bytes as f64 / 1_048_576.0
                            ),
                            Some(pct),
                        );
                    }
                }
            }
            drop(file);

            use sha2::Digest;
            let actual_sha256 = hex_lower(&hasher.finalize());
            if actual_sha256 != expected_sha256 {
                let msg = format!(
                    "spotDL SHA-256 integrity check failed (expected {expected_sha256}, got {actual_sha256})."
                );
                emit_setup(&app, "error", &msg, None);
                return Err(msg);
            }

            if final_path.exists() {
                let _ = std::fs::remove_file(&final_path);
            }
            std::fs::rename(&part_path, &final_path)
                .map_err(|e| format!("Failed to finalize spotdl.exe: {e}"))?;
            part_guard.armed = false;
        }

        // Check FFmpeg next
        let app_clone = app.clone();
        let after_spotdl = tauri::async_runtime::spawn_blocking(move || check_status(&app_clone))
            .await
            .map_err(|e| e.to_string())?;

        if !after_spotdl.ffmpeg_found {
            emit_setup(
                &app,
                "installing-ffmpeg",
                "Downloading FFmpeg audio converter via spotDL...",
                Some(78),
            );
            let app_clone = app.clone();
            tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
                let (runner, _) = detect_spotdl(&app_clone)
                    .ok_or_else(|| "spotDL executable not found after download.".to_string())?;
                let mut cmd = runner.build_command();
                cmd.arg("--download-ffmpeg")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                let out = cmd
                    .output()
                    .map_err(|e| format!("Failed running spotdl --download-ffmpeg: {e}"))?;
                if !out.status.success() {
                    let err = String::from_utf8_lossy(&out.stderr);
                    return Err(format!("FFmpeg setup failed: {}", err.trim()));
                }
                Ok(())
            })
            .await
            .map_err(|e| e.to_string())??;
        }

        let app_clone = app.clone();
        let final_status = tauri::async_runtime::spawn_blocking(move || check_status(&app_clone))
            .await
            .map_err(|e| e.to_string())?;

        if final_status.ready {
            emit_setup(&app, "done", "spotDL and FFmpeg are ready.", Some(100));
            Ok(final_status)
        } else {
            let msg = "Setup finished, but spotDL or FFmpeg could not be verified.".to_string();
            emit_setup(&app, "error", &msg, None);
            Err(msg)
        }
    }

    fn dir_bytes(root: &Path) -> u64 {
        walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum()
    }

    /// Removes Marcy's managed `tools/` directory, `.marcy-spotdl-archive.txt` markers,
    /// and importer DB metadata (leaves the user's `~/.spotdl` cache untouched).
    ///
    /// Race-free exclusion with [`start_import`]: sets `installing = true` (`SeqCst`)
    /// **before** locking `active_job` and checking `.is_some()`. `start_import` acquires
    /// `active_job` **before** checking `installing`. Thus the two operations can never
    /// overlap.
    pub async fn uninstall_tools<R: Runtime>(
        app: AppHandle<R>,
        db: Arc<Database>,
        importer: Arc<SpotifyImporter>,
    ) -> Result<UninstallImporterResult, String> {
        if importer
            .installing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("Wait for spotDL setup to finish before uninstalling.".to_string());
        }
        struct OwnedResetFlag(Arc<SpotifyImporter>);
        impl Drop for OwnedResetFlag {
            fn drop(&mut self) {
                self.0.installing.store(false, Ordering::SeqCst);
            }
        }
        let install_guard = OwnedResetFlag(importer.clone());

        if importer
            .active_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return Err("Cancel or finish the active import before uninstalling spotDL.".to_string());
        }

        let app_clone = app.clone();
        let db_clone = db.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<UninstallImporterResult, String> {
            let _install_guard = install_guard;
            let mut bytes_freed: u64 = 0;
            let mut removed_tools_dir = false;
            let removed_spotdl_home = false;
            let mut removed_archives: usize = 0;

            if let Some(tools) = tools_dir(&app_clone) {
                if tools.exists() {
                    bytes_freed = bytes_freed.saturating_add(dir_bytes(&tools));
                    std::fs::remove_dir_all(&tools).map_err(|e| {
                        format!("Failed removing Marcy tools folder ({}): {e}", tools.display())
                    })?;
                    removed_tools_dir = true;
                }
            }

            if let Ok(imports) = db_clone.list_spotify_imports() {
                for imp in imports {
                    if let Ok(Some(folder)) = db_clone.get_folder(imp.folder_id) {
                        let archive_file = Path::new(&folder.uri_or_path).join(".marcy-spotdl-archive.txt");
                        if archive_file.is_file() {
                            if let Ok(meta) = std::fs::metadata(&archive_file) {
                                bytes_freed = bytes_freed.saturating_add(meta.len());
                            }
                            if std::fs::remove_file(&archive_file).is_ok() {
                                removed_archives += 1;
                            }
                        }
                    }
                }
            }

            db_clone.clear_importer_data()?;
            let _ = app_clone.emit("marcy://library-updated", ());
            let status = check_status(&app_clone);

            Ok(UninstallImporterResult {
                removed_tools_dir,
                removed_spotdl_home,
                removed_archives,
                bytes_freed,
                status,
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    fn tokio_or_std_write_file(path: &Path) -> Result<std::fs::File, String> {
        std::fs::File::create(path)
            .map_err(|e| format!("Failed creating {}: {e}", path.display()))
    }

    fn list_audio_files_map(dir: &Path) -> HashMap<String, String> {
        const EXTS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "m4b", "mp4"];
        let mut map = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let non_empty = entry.metadata().map(|m| m.len() > 0).unwrap_or(false);
                    if !non_empty {
                        continue;
                    }
                    let ext = p
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default();
                    if EXTS.contains(&ext.as_str()) {
                        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                            let stem = p
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or(name)
                                .to_string();
                            map.insert(name.to_ascii_lowercase(), stem);
                        }
                    }
                }
            }
        }
        map
    }

    fn list_audio_filenames(dir: &Path) -> HashSet<String> {
        list_audio_files_map(dir).into_keys().collect()
    }

    fn emit_import<R: Runtime>(app: &AppHandle<R>, evt: SpotifyImportProgressEvent) {
        let _ = app.emit("marcy://spotify-import-progress", evt);
    }

    /// Reads a child stdout/stderr stream and sends lines to `tx`, splitting on both
    /// `\n` and `\r` so carriage-return progress updates from `spotDL`'s TUI are
    /// parsed immediately rather than buffered until exit.
    fn pump_stream_lines<R: Read>(
        reader: R,
        tx: mpsc::Sender<String>,
    ) {
        let mut buf_reader = BufReader::new(reader);
        let mut byte_buf = Vec::with_capacity(512);
        let mut raw = [0u8; 1024];
        loop {
            match buf_reader.read(&mut raw) {
                Ok(0) => {
                    if !byte_buf.is_empty() {
                        let line = String::from_utf8_lossy(&byte_buf).to_string();
                        let _ = tx.send(line);
                    }
                    break;
                }
                Ok(n) => {
                    for &b in &raw[..n] {
                        if b == b'\n' || b == b'\r' {
                            if !byte_buf.is_empty() {
                                let line = String::from_utf8_lossy(&byte_buf).to_string();
                                byte_buf.clear();
                                if tx.send(line).is_err() {
                                    return;
                                }
                            }
                        } else {
                            byte_buf.push(b);
                        }
                    }
                }
                Err(_) => break,
            }
        }
    }

    /// Kills a `spotDL` process and its spawned children (e.g. `ffmpeg`/`yt-dlp`).
    /// Uses `taskkill /F /T /PID` on Windows and process-group `kill -TERM -- -<pid>`
    /// (with single-PID fallback) on Unix.
    fn terminate_process_tree(pid: u32) {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = Command::new("taskkill");
            cmd.args(["/F", "/T", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            apply_hidden_window(&mut cmd);
            let _ = cmd.status();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let pgid = format!("-{pid}");
            let mut cmd = Command::new("kill");
            cmd.args(["-TERM", "--", &pgid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let ok = cmd.status().is_ok_and(|s| s.success());
            if !ok {
                let mut fallback = Command::new("kill");
                fallback
                    .args(["-TERM", "--", &pid.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = fallback.status();
            }
        }
    }

    /// Signals cancellation for the active import job and terminates its process tree
    /// if a child PID has already been registered.
    pub fn cancel_import(importer: &SpotifyImporter) -> Result<bool, String> {
        let job_opt = importer
            .active_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(job) = job_opt {
            let pid_opt = {
                job.cancel_flag.store(true, Ordering::SeqCst);
                *job.child_pid.lock().unwrap_or_else(|e| e.into_inner())
            };
            if let Some(pid) = pid_opt {
                terminate_process_tree(pid);
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub fn read_clipboard_text() -> Result<String, String> {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-Sta", "-Command", "Get-Clipboard -Raw"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            apply_hidden_window(&mut cmd);
            let out = cmd
                .output()
                .map_err(|e| format!("Failed reading clipboard: {e}"))?;
            if !out.status.success() {
                return Err("Clipboard does not contain text.".to_string());
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err("Use paste inside the link box on this platform.".to_string())
        }
    }

    /// Reserves the single active import slot, resolves the Spotify link & destination
    /// folder, pre-fetches any allowlisted cover thumbnail, and spawns the blocking
    /// `spotDL` worker thread.
    ///
    /// Duplicate-safe sync behavior:
    /// - Reuses an existing folder when `force_folder_id` or `canonical_key` matches.
    /// - Otherwise sanitizes the title via [`sanitize_folder_name`] and appends
    ///   ` (<first 6 chars of id>)` if an unrelated folder already owns that exact path
    ///   (except single tracks, which always group into `"Spotify Singles"`).
    ///
    /// Race-free exclusion with [`uninstall_tools`]: locks `active_job` **before**
    /// checking `installing.load(SeqCst)` and assigning `Some(job)`.
    pub async fn start_import<R: Runtime>(
        app: AppHandle<R>,
        db: Arc<Database>,
        art_cache: Arc<ArtCache>,
        importer: Arc<SpotifyImporter>,
        raw_url: String,
        force_folder_id: Option<i64>,
    ) -> Result<u64, String> {
        // Reserve job slot atomically before doing async work
        let job_id = importer.next_job_id.fetch_add(1, Ordering::SeqCst);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let job = Arc::new(ActiveJob {
            job_id,
            cancel_flag: cancel_flag.clone(),
            child_pid: Mutex::new(None),
        });
        {
            let mut guard = importer
                .active_job
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if importer.installing.load(Ordering::SeqCst) {
                return Err(
                    "Wait for spotDL setup or uninstall to finish before starting an import."
                        .to_string(),
                );
            }
            if guard.is_some() {
                return Err(
                    "Another Spotify import is already running. Cancel it first or wait for it to finish."
                        .to_string(),
                );
            }
            *guard = Some(job.clone());
        }

        struct JobGuard {
            importer: Arc<SpotifyImporter>,
            job_id: u64,
            armed: bool,
        }
        impl Drop for JobGuard {
            fn drop(&mut self) {
                if self.armed {
                    let mut guard = self
                        .importer
                        .active_job
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if guard.as_ref().is_some_and(|j| j.job_id == self.job_id) {
                        *guard = None;
                    }
                }
            }
        }
        let mut pre_guard = JobGuard {
            importer: importer.clone(),
            job_id,
            armed: true,
        };

        // Ensure tooling is present
        let app_check = app.clone();
        let (runner, ffmpeg_opt) = tauri::async_runtime::spawn_blocking(move || {
            let spotdl = detect_spotdl(&app_check).map(|(r, _)| r);
            let ffmpeg = detect_ffmpeg(&app_check);
            (spotdl, ffmpeg)
        })
        .await
        .map_err(|e| e.to_string())?;

        let runner = runner.ok_or_else(|| {
            "spotDL is not installed yet. Click 'Install Importer Engine' first.".to_string()
        })?;
        let ffmpeg_pair = ffmpeg_opt.ok_or_else(|| {
            "FFmpeg is not installed yet. Click 'Install Importer Engine' first.".to_string()
        })?;

        emit_import(
            &app,
            SpotifyImportProgressEvent {
                job_id,
                phase: "resolving".to_string(),
                message: "Resolving Spotify playlist details...".to_string(),
                playlist_title: "Spotify Import".to_string(),
                spotify_url: raw_url.clone(),
                folder_id: force_folder_id,
                folder_path: None,
                total_tracks: None,
                downloaded_count: 0,
                skipped_count: 0,
                failed_count: 0,
                current_track: None,
                recent_event: None,
                log_line: None,
                is_resync: force_folder_id.is_some(),
                error: None,
            },
        );

        let preview = preview_spotify_url(&db, &raw_url).await?;
        let settings = db.get_importer_settings()?;

        // Determine destination folder (reusing existing folder when re-importing / re-syncing)
        let existing_record = if let Some(fid) = force_folder_id {
            db.find_spotify_import_by_folder(fid)?
        } else {
            db.find_spotify_import_by_key(&preview.canonical_key)?
        };

        let existing_folder = if let Some(fid) = force_folder_id.or(preview.existing_folder_id) {
            db.get_folder(fid)?
        } else {
            None
        };

        let is_resync = existing_folder.is_some();

        let (target_dir, folder_name) = if let Some(folder) = existing_folder {
            (PathBuf::from(&folder.uri_or_path), folder.name)
        } else {
            let root = if settings.download_root.trim().is_empty() {
                resolve_default_download_root(&app)
            } else {
                settings.download_root.clone()
            };
            let base_name = if preview.kind == "track" {
                "Spotify Singles".to_string()
            } else {
                sanitize_folder_name(&preview.title, &preview.spotify_id)
            };
            let mut candidate = PathBuf::from(&root).join(&base_name);
            let mut chosen_name = base_name.clone();

            // Disambiguate if another unrelated folder already owns this exact path
            let candidate_str = candidate.to_string_lossy().to_string();
            let all_folders = db.list_folders()?;
            let all_imports = db.list_spotify_imports()?;
            if let Some(conflict_folder) = all_folders
                .iter()
                .find(|f| f.uri_or_path.eq_ignore_ascii_case(&candidate_str))
            {
                let belongs_to_same = all_imports.iter().any(|imp| {
                    imp.folder_id == conflict_folder.id
                        && imp.canonical_key == preview.canonical_key
                });
                if !belongs_to_same && preview.kind != "track" {
                    let short_id: String = preview.spotify_id.chars().take(6).collect();
                    chosen_name = format!("{base_name} ({short_id})");
                    candidate = PathBuf::from(&root).join(&chosen_name);
                }
            }
            (candidate, chosen_name)
        };

        let playlist_title = if preview.title.is_empty() {
            folder_name.clone()
        } else {
            preview.title.clone()
        };

        // Pre-fetch thumbnail bytes asynchronously using a CDN-allowlisted client and size cap
        let thumbnail_bytes = if let Some(valid_thumb_url) = preview
            .thumbnail_url
            .as_deref()
            .and_then(validate_spotify_thumbnail_url)
        {
            if let Ok(client) = build_thumbnail_client() {
                match client.get(&valid_thumb_url).send().await {
                    Ok(resp) if resp.status().is_success() => {
                        read_body_capped(resp, MAX_THUMBNAIL_DOWNLOAD_BYTES).await
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };

        let existing_thumb = existing_record
            .as_ref()
            .and_then(|r| r.thumbnail_url.clone())
            .or_else(|| preview.thumbnail_url.clone());

        // Hand off the job guard to the background worker task
        pre_guard.armed = false;
        let importer_bg = importer.clone();
        let app_bg = app.clone();
        let db_bg = db.clone();
        let art_bg = art_cache.clone();

        tauri::async_runtime::spawn_blocking(move || {
            let _cleanup = JobGuard {
                importer: importer_bg,
                job_id,
                armed: true,
            };

            run_import_blocking(
                app_bg,
                db_bg,
                art_bg,
                job,
                runner,
                ffmpeg_pair.0,
                settings,
                preview,
                target_dir,
                folder_name,
                playlist_title,
                existing_thumb,
                thumbnail_bytes,
                is_resync,
            );
        });

        Ok(job_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_import_blocking<R: Runtime>(
        app: AppHandle<R>,
        db: Arc<Database>,
        art_cache: Arc<ArtCache>,
        job: Arc<ActiveJob>,
        runner: SpotdlRunner,
        ffmpeg_path: Option<PathBuf>,
        settings: ImporterSettings,
        preview: SpotifyUrlPreview,
        target_dir: PathBuf,
        folder_name: String,
        playlist_title: String,
        thumbnail_url: Option<String>,
        thumbnail_bytes: Option<Vec<u8>>,
        is_resync: bool,
    ) {
        let job_id = job.job_id;
        let folder_path_str = target_dir.to_string_lossy().to_string();

        if let Err(e) = std::fs::create_dir_all(&target_dir) {
            emit_import(
                &app,
                SpotifyImportProgressEvent {
                    job_id,
                    phase: "error".to_string(),
                    message: format!("Could not create download folder: {e}"),
                    playlist_title,
                    spotify_url: preview.canonical_url,
                    folder_id: None,
                    folder_path: Some(folder_path_str),
                    total_tracks: None,
                    downloaded_count: 0,
                    skipped_count: 0,
                    failed_count: 0,
                    current_track: None,
                    recent_event: None,
                    log_line: None,
                    is_resync,
                    error: Some(format!("Could not create download folder: {e}")),
                },
            );
            return;
        }

        let folder = match db.upsert_folder(&folder_path_str, &folder_name, FolderKind::Music) {
            Ok(f) => f,
            Err(e) => {
                emit_import(
                    &app,
                    SpotifyImportProgressEvent {
                        job_id,
                        phase: "error".to_string(),
                        message: format!("Failed registering folder: {e}"),
                        playlist_title,
                        spotify_url: preview.canonical_url,
                        folder_id: None,
                        folder_path: Some(folder_path_str),
                        total_tracks: None,
                        downloaded_count: 0,
                        skipped_count: 0,
                        failed_count: 0,
                        current_track: None,
                        recent_event: None,
                        log_line: None,
                        is_resync,
                        error: Some(e),
                    },
                );
                return;
            }
        };

        // Apply playlist cover art if user hasn't set one yet
        if folder.custom_art_hash.is_none() {
            if let Some(bytes) = thumbnail_bytes {
                if let Some(hash) = art_cache.store_artwork(&bytes) {
                    let _ = db.set_folder_custom_art(folder.id, Some(&hash));
                }
            }
        }

        let before_files = list_audio_filenames(&target_dir);
        let archive_path = target_dir.join(".marcy-spotdl-archive.txt");

        emit_import(
            &app,
            SpotifyImportProgressEvent {
                job_id,
                phase: "downloading".to_string(),
                message: if is_resync {
                    format!("Checking \"{}\" for new songs...", folder.name)
                } else {
                    format!("Starting download for \"{}\"...", folder.name)
                },
                playlist_title: playlist_title.clone(),
                spotify_url: preview.canonical_url.clone(),
                folder_id: Some(folder.id),
                folder_path: Some(folder_path_str.clone()),
                total_tracks: None,
                downloaded_count: 0,
                skipped_count: 0,
                failed_count: 0,
                current_track: None,
                recent_event: None,
                log_line: None,
                is_resync,
                error: None,
            },
        );

        let mut cmd = runner.build_command();
        cmd.arg("download")
            .arg(&preview.canonical_url)
            .arg("--simple-tui")
            .arg("--format")
            .arg(&settings.audio_format)
            .arg("--overwrite")
            .arg("skip")
            .arg("--archive")
            .arg(&archive_path)
            .arg("--output")
            .arg("{artist} - {title}.{output-ext}")
            .current_dir(&target_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(ff) = ffmpeg_path {
            cmd.arg("--ffmpeg").arg(ff);
        }

        let mut _cred_temp_guard: Option<TempDirCleanup> = None;
        if let Some(tools_root) = tools_dir(&app) {
            cleanup_stale_cred_dirs(&tools_root);
        }
        let client_id = crate::db::validate_spotify_credential(
            "Spotify Client ID",
            &settings.spotify_client_id,
        )
        .unwrap_or_default();
        let client_secret = crate::db::validate_spotify_credential(
            "Spotify Client Secret",
            &settings.spotify_client_secret,
        )
        .unwrap_or_default();

        if !client_id.is_empty() && !client_secret.is_empty() {
            let base_root = tools_dir(&app).unwrap_or_else(std::env::temp_dir);
            let temp_home = base_root.join(format!(
                "job-cred-{job_id}-{}",
                std::process::id()
            ));
            let spotdl_cfg_dir = temp_home.join(".spotdl");
            let xdg_cfg_dir = temp_home.join(".config").join("spotdl");
            let write_res = (|| -> Result<(), String> {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
                    let mut db = std::fs::DirBuilder::new();
                    db.recursive(true).mode(0o700);
                    db.create(&spotdl_cfg_dir).map_err(|e| e.to_string())?;
                    db.create(&xdg_cfg_dir).map_err(|e| e.to_string())?;
                    let cfg_json = serde_json::json!({
                        "client_id": client_id,
                        "client_secret": client_secret,
                        "load_config": true
                    });
                    let cfg_bytes = serde_json::to_vec(&cfg_json).map_err(|e| e.to_string())?;
                    for dir in [&spotdl_cfg_dir, &xdg_cfg_dir] {
                        let mut f = std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .mode(0o600)
                            .open(dir.join("config.json"))
                            .map_err(|e| e.to_string())?;
                        std::io::Write::write_all(&mut f, &cfg_bytes).map_err(|e| e.to_string())?;
                    }
                }
                #[cfg(not(unix))]
                {
                    std::fs::create_dir_all(&spotdl_cfg_dir).map_err(|e| e.to_string())?;
                    let cfg_json = serde_json::json!({
                        "client_id": client_id,
                        "client_secret": client_secret,
                        "load_config": true
                    });
                    let cfg_bytes = serde_json::to_vec(&cfg_json).map_err(|e| e.to_string())?;
                    std::fs::write(spotdl_cfg_dir.join("config.json"), cfg_bytes)
                        .map_err(|e| e.to_string())?;
                }
                let _ = &xdg_cfg_dir;
                Ok(())
            })();

            match write_res {
                Ok(()) => {
                    _cred_temp_guard = Some(TempDirCleanup(temp_home.clone()));
                    cmd.arg("--config")
                        .env("SPOTIPY_CLIENT_ID", &client_id)
                        .env("SPOTIPY_CLIENT_SECRET", &client_secret)
                        .env("HOME", &temp_home)
                        .env("USERPROFILE", &temp_home)
                        .env("XDG_CONFIG_HOME", temp_home.join(".config"));
                }
                Err(e) => {
                    let err = format!("Failed creating temporary Spotify config: {e}");
                    emit_import(
                        &app,
                        SpotifyImportProgressEvent {
                            job_id,
                            phase: "error".to_string(),
                            message: err.clone(),
                            playlist_title,
                            spotify_url: preview.canonical_url,
                            folder_id: Some(folder.id),
                            folder_path: Some(folder_path_str),
                            total_tracks: None,
                            downloaded_count: 0,
                            skipped_count: 0,
                            failed_count: 0,
                            current_track: None,
                            recent_event: None,
                            log_line: None,
                            is_resync,
                            error: Some(err),
                        },
                    );
                    return;
                }
            }
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let err = format!("Failed to launch spotDL: {e}");
                emit_import(
                    &app,
                    SpotifyImportProgressEvent {
                        job_id,
                        phase: "error".to_string(),
                        message: err.clone(),
                        playlist_title,
                        spotify_url: preview.canonical_url,
                        folder_id: Some(folder.id),
                        folder_path: Some(folder_path_str),
                        total_tracks: None,
                        downloaded_count: 0,
                        skipped_count: 0,
                        failed_count: 0,
                        current_track: None,
                        recent_event: None,
                        log_line: None,
                        is_resync,
                        error: Some(err),
                    },
                );
                return;
            }
        };

        // Re-check cancel_flag under child_pid lock to close the race where cancel_import()
        // ran between cmd.spawn() and storing Some(pid).
        let pid = child.id();
        let should_kill = {
            let mut pid_guard = job.child_pid.lock().unwrap_or_else(|e| e.into_inner());
            *pid_guard = Some(pid);
            job.cancel_flag.load(Ordering::SeqCst)
        };
        if should_kill {
            terminate_process_tree(pid);
        }

        let (tx, rx) = mpsc::channel::<String>();
        let stdout_handle = child.stdout.take().map(|out| {
            let tx_out = tx.clone();
            std::thread::spawn(move || pump_stream_lines(out, tx_out))
        });
        let stderr_handle = child.stderr.take().map(|err| {
            let tx_err = tx.clone();
            std::thread::spawn(move || pump_stream_lines(err, tx_err))
        });
        drop(tx);

        let mut total_tracks: Option<u32> = None;
        let mut downloaded_count: u32 = 0;
        let mut skipped_count: u32 = 0;
        let mut failed_count: u32 = 0;
        let mut current_track: Option<String> = None;
        let mut last_error_line: Option<String> = None;

        let mut known_disk_files: HashSet<String> = before_files.clone();
        let mut seen_downloaded: HashSet<String> = HashSet::new();
        let mut seen_skipped: HashSet<String> = HashSet::new();
        let mut last_disk_poll = Instant::now();

        let poll_disk_additions =
            |known: &mut HashSet<String>,
             seen_dl: &mut HashSet<String>,
             dl_count: &mut u32,
             cur_track: &mut Option<String>,
             total: Option<u32>,
             skipped: u32,
             failed: u32| {
                let current_map = list_audio_files_map(&target_dir);
                let mut new_stems = Vec::new();
                for (lower_name, stem) in current_map {
                    if known.insert(lower_name) {
                        let norm = stem.trim().to_ascii_lowercase();
                        if seen_dl.insert(norm) {
                            *dl_count += 1;
                            *cur_track = Some(stem.clone());
                            new_stems.push(stem);
                        }
                    }
                }
                for stem in new_stems {
                    emit_import(
                        &app,
                        SpotifyImportProgressEvent {
                            job_id,
                            phase: "downloading".to_string(),
                            message: format!("Downloaded {stem}"),
                            playlist_title: playlist_title.clone(),
                            spotify_url: preview.canonical_url.clone(),
                            folder_id: Some(folder.id),
                            folder_path: Some(folder_path_str.clone()),
                            total_tracks: total,
                            downloaded_count: *dl_count,
                            skipped_count: skipped,
                            failed_count: failed,
                            current_track: cur_track.clone(),
                            recent_event: Some(SpotifyTrackEvent {
                                status: "downloaded".to_string(),
                                label: stem,
                            }),
                            log_line: None,
                            is_resync,
                            error: None,
                        },
                    );
                }
            };

        loop {
            match rx.recv_timeout(Duration::from_millis(600)) {
                Ok(raw_line) => {
                    if job.cancel_flag.load(Ordering::SeqCst) {
                        continue;
                    }

                    let action = parse_spotdl_line(&raw_line);
                    let mut recent_event: Option<SpotifyTrackEvent> = None;
                    let cleaned_log: Option<String>;
                    let mut message = if is_resync {
                        format!("Syncing \"{}\"...", folder.name)
                    } else {
                        format!("Downloading \"{}\"...", folder.name)
                    };

                    match action {
                        SpotdlLineAction::TotalTracks(n) => {
                            total_tracks = Some(n);
                            message = format!("Found {n} songs in \"{}\"", folder.name);
                            cleaned_log = Some(strip_ansi_codes(&raw_line).trim().to_string());
                        }
                        SpotdlLineAction::Downloaded(label) => {
                            let norm = label.trim().to_ascii_lowercase();
                            if seen_downloaded.insert(norm) {
                                downloaded_count += 1;
                                current_track = Some(label.clone());
                                recent_event = Some(SpotifyTrackEvent {
                                    status: "downloaded".to_string(),
                                    label: label.clone(),
                                });
                            }
                            message = format!("Downloaded {label}");
                            cleaned_log = Some(format!("Downloaded {label}"));
                        }
                        SpotdlLineAction::Skipped(label) => {
                            let norm = label.trim().to_ascii_lowercase();
                            if seen_skipped.insert(norm) {
                                skipped_count += 1;
                                current_track = Some(label.clone());
                                recent_event = Some(SpotifyTrackEvent {
                                    status: "skipped".to_string(),
                                    label: label.clone(),
                                });
                            }
                            message = format!("Skipped existing: {label}");
                            cleaned_log = Some(format!("Skipped {label}"));
                        }
                        SpotdlLineAction::Failed(err_line) => {
                            failed_count += 1;
                            last_error_line = Some(err_line.clone());
                            message = err_line.clone();
                            recent_event = Some(SpotifyTrackEvent {
                                status: "failed".to_string(),
                                label: err_line.clone(),
                            });
                            cleaned_log = Some(err_line);
                        }
                        SpotdlLineAction::Log(line) => {
                            if line.is_empty() {
                                continue;
                            }
                            cleaned_log = Some(line);
                        }
                    }

                    emit_import(
                        &app,
                        SpotifyImportProgressEvent {
                            job_id,
                            phase: "downloading".to_string(),
                            message,
                            playlist_title: playlist_title.clone(),
                            spotify_url: preview.canonical_url.clone(),
                            folder_id: Some(folder.id),
                            folder_path: Some(folder_path_str.clone()),
                            total_tracks,
                            downloaded_count,
                            skipped_count,
                            failed_count,
                            current_track: current_track.clone(),
                            recent_event,
                            log_line: cleaned_log,
                            is_resync,
                            error: None,
                        },
                    );

                    if last_disk_poll.elapsed() >= Duration::from_millis(1200) {
                        poll_disk_additions(
                            &mut known_disk_files,
                            &mut seen_downloaded,
                            &mut downloaded_count,
                            &mut current_track,
                            total_tracks,
                            skipped_count,
                            failed_count,
                        );
                        last_disk_poll = Instant::now();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !job.cancel_flag.load(Ordering::SeqCst)
                        && last_disk_poll.elapsed() >= Duration::from_millis(1200)
                    {
                        poll_disk_additions(
                            &mut known_disk_files,
                            &mut seen_downloaded,
                            &mut downloaded_count,
                            &mut current_track,
                            total_tracks,
                            skipped_count,
                            failed_count,
                        );
                        last_disk_poll = Instant::now();
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if !job.cancel_flag.load(Ordering::SeqCst) {
                        poll_disk_additions(
                            &mut known_disk_files,
                            &mut seen_downloaded,
                            &mut downloaded_count,
                            &mut current_track,
                            total_tracks,
                            skipped_count,
                            failed_count,
                        );
                    }
                    break;
                }
            }
        }

        if let Some(h) = stdout_handle {
            let _ = h.join();
        }
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }

        let exit_status = child.wait();
        *job.child_pid.lock().unwrap_or_else(|e| e.into_inner()) = None;

        let cancelled = job.cancel_flag.load(Ordering::SeqCst);
        // Reconcile stdout/stderr counters with actual new files on disk (handles quiet/buffered output).
        let after_files = list_audio_filenames(&target_dir);
        let disk_added = after_files.difference(&before_files).count() as u32;
        if disk_added > downloaded_count {
            downloaded_count = disk_added;
        }
        if !cancelled {
            if let Some(total) = total_tracks {
                let accounted = downloaded_count.saturating_add(failed_count);
                let implied_skipped = total.saturating_sub(accounted);
                if implied_skipped > skipped_count {
                    skipped_count = implied_skipped;
                }
            }
        }

        // Always index any tracks on disk (even after cancel) so Marcy reflects what was saved
        emit_import(
            &app,
            SpotifyImportProgressEvent {
                job_id,
                phase: "scanning".to_string(),
                message: format!("Scanning \"{}\" into Marcy library...", folder.name),
                playlist_title: playlist_title.clone(),
                spotify_url: preview.canonical_url.clone(),
                folder_id: Some(folder.id),
                folder_path: Some(folder_path_str.clone()),
                total_tracks,
                downloaded_count,
                skipped_count,
                failed_count,
                current_track: None,
                recent_event: None,
                log_line: None,
                is_resync,
                error: None,
            },
        );

        let mut post_errors: Vec<String> = Vec::new();
        if let Err(err) = scanner::scan_folder(&app, &db, &art_cache, folder.id) {
            eprintln!("[Marcy] Post-import scan failed for folder {}: {err}", folder.id);
            post_errors.push(format!("Library scan failed: {err}"));
        }
        if let Err(err) = db.upsert_spotify_import(
            folder.id,
            &preview.canonical_key,
            &preview.canonical_url,
            &preview.kind,
            &playlist_title,
            thumbnail_url.as_deref(),
            downloaded_count,
            skipped_count,
        ) {
            eprintln!("[Marcy] Failed to record Spotify import for folder {}: {err}", folder.id);
            post_errors.push(format!("Saving import record failed: {err}"));
        }
        let _ = app.emit("marcy://library-updated", ());

        if cancelled {
            emit_import(
                &app,
                SpotifyImportProgressEvent {
                    job_id,
                    phase: "cancelled".to_string(),
                    message: format!(
                        "Cancelled. {downloaded_count} new song(s) kept in \"{}\".",
                        folder.name
                    ),
                    playlist_title,
                    spotify_url: preview.canonical_url,
                    folder_id: Some(folder.id),
                    folder_path: Some(folder_path_str),
                    total_tracks,
                    downloaded_count,
                    skipped_count,
                    failed_count,
                    current_track: None,
                    recent_event: None,
                    log_line: None,
                    is_resync,
                    error: None,
                },
            );
            return;
        }

        let succeeded = exit_status.as_ref().is_ok_and(|s| s.success());
        if !succeeded && downloaded_count == 0 && skipped_count == 0 {
            let base_err = last_error_line.unwrap_or_else(|| {
                format!(
                    "spotDL exited with status {}",
                    exit_status
                        .map(|s| s.to_string())
                        .unwrap_or_else(|e| e.to_string())
                )
            });
            let friendly_err = if base_err.contains("429")
                || base_err.to_ascii_lowercase().contains("rate")
            {
                format!(
                    "{base_err} — Tip: Add your own Spotify Client ID & Secret in Settings below to bypass shared rate limits."
                )
            } else {
                base_err
            };
            emit_import(
                &app,
                SpotifyImportProgressEvent {
                    job_id,
                    phase: "error".to_string(),
                    message: friendly_err.clone(),
                    playlist_title,
                    spotify_url: preview.canonical_url,
                    folder_id: Some(folder.id),
                    folder_path: Some(folder_path_str),
                    total_tracks,
                    downloaded_count,
                    skipped_count,
                    failed_count,
                    current_track: None,
                    recent_event: None,
                    log_line: None,
                    is_resync,
                    error: Some(friendly_err),
                },
            );
            return;
        }

        if !post_errors.is_empty() {
            let joined = post_errors.join(" | ");
            emit_import(
                &app,
                SpotifyImportProgressEvent {
                    job_id,
                    phase: "error".to_string(),
                    message: format!("Downloads finished, but post-import failed: {joined}"),
                    playlist_title,
                    spotify_url: preview.canonical_url,
                    folder_id: Some(folder.id),
                    folder_path: Some(folder_path_str),
                    total_tracks,
                    downloaded_count,
                    skipped_count,
                    failed_count,
                    current_track: None,
                    recent_event: None,
                    log_line: None,
                    is_resync,
                    error: Some(joined),
                },
            );
            return;
        }

        let summary_msg = if skipped_count > 0 {
            format!(
                "Finished \"{}\": {} new added, {} already in playlist (skipped).",
                folder.name, downloaded_count, skipped_count
            )
        } else {
            format!(
                "Finished \"{}\": {} song(s) ready to play.",
                folder.name, downloaded_count
            )
        };

        emit_import(
            &app,
            SpotifyImportProgressEvent {
                job_id,
                phase: "done".to_string(),
                message: summary_msg,
                playlist_title,
                spotify_url: preview.canonical_url,
                folder_id: Some(folder.id),
                folder_path: Some(folder_path_str),
                total_tracks,
                downloaded_count,
                skipped_count,
                failed_count,
                current_track: None,
                recent_event: None,
                log_line: None,
                is_resync,
                error: None,
            },
        );
    }
}

/// Returns whether the importer is supported and whether `spotDL` + `FFmpeg` are ready.
pub fn check_importer_status<R: Runtime>(app: &AppHandle<R>) -> ImporterStatus {
    platform::check_status(app)
}

/// Installs/verifies `spotDL` and `FFmpeg` on desktop (unsupported stub on Android).
pub async fn install_importer_tools<R: Runtime>(
    app: AppHandle<R>,
    importer: Arc<SpotifyImporter>,
) -> Result<ImporterStatus, String> {
    platform::install_tools(app, importer).await
}

/// Removes Marcy-managed `spotDL` tools, archive files, and DB import records (desktop only).
pub async fn uninstall_importer_tools<R: Runtime>(
    app: AppHandle<R>,
    db: Arc<Database>,
    importer: Arc<SpotifyImporter>,
) -> Result<UninstallImporterResult, String> {
    platform::uninstall_tools(app, db, importer).await
}

/// Starts a Spotify import or re-sync job and returns its monotonic `job_id` (desktop only).
pub async fn start_spotify_import<R: Runtime>(
    app: AppHandle<R>,
    db: Arc<Database>,
    art_cache: Arc<ArtCache>,
    importer: Arc<SpotifyImporter>,
    raw_url: String,
    force_folder_id: Option<i64>,
) -> Result<u64, String> {
    platform::start_import(app, db, art_cache, importer, raw_url, force_folder_id).await
}

/// Cancels the active Spotify import job and returns `true` if one was running.
pub fn cancel_spotify_import(importer: &SpotifyImporter) -> Result<bool, String> {
    platform::cancel_import(importer)
}

/// Reads plain text from the OS clipboard (Windows PowerShell helper; errors elsewhere).
pub fn read_clipboard_text() -> Result<String, String> {
    platform::read_clipboard_text()
}

/// Lists all recorded Spotify import entries from SQLite.
pub fn list_imports(db: &Database) -> Result<Vec<SpotifyImportRecord>, String> {
    db.list_spotify_imports()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spotify_urls_uris_and_short_links() {
        assert_eq!(
            parse_spotify_url("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123")
                .unwrap(),
            ParsedSpotifyTarget::Direct(ParsedSpotifyUrl {
                kind: "playlist".into(),
                spotify_id: "37i9dQZF1DXcBWIGoYBM5M".into(),
                canonical_key: "playlist:37i9dQZF1DXcBWIGoYBM5M".into(),
                canonical_url: "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into(),
            })
        );

        assert_eq!(
            parse_spotify_url("https://open.spotify.com/intl-es/album/4aawyAB9vmqN3uQ7FjRGTy#foo")
                .unwrap(),
            ParsedSpotifyTarget::Direct(ParsedSpotifyUrl {
                kind: "album".into(),
                spotify_id: "4aawyAB9vmqN3uQ7FjRGTy".into(),
                canonical_key: "album:4aawyAB9vmqN3uQ7FjRGTy".into(),
                canonical_url: "https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy".into(),
            })
        );

        assert_eq!(
            parse_spotify_url("spotify:track:11dFghVXANMlKmJXsNCbNl").unwrap(),
            ParsedSpotifyTarget::Direct(ParsedSpotifyUrl {
                kind: "track".into(),
                spotify_id: "11dFghVXANMlKmJXsNCbNl".into(),
                canonical_key: "track:11dFghVXANMlKmJXsNCbNl".into(),
                canonical_url: "https://open.spotify.com/track/11dFghVXANMlKmJXsNCbNl".into(),
            })
        );

        assert_eq!(
            parse_spotify_url("https://spotify.link/abc123XYZ").unwrap(),
            ParsedSpotifyTarget::ShortLink("https://spotify.link/abc123XYZ".into())
        );

        assert!(parse_spotify_url("https://youtube.com/watch?v=123").is_err());
        assert!(parse_spotify_url("https://open.spotify.com/user/test").is_err());
        assert!(parse_spotify_url("   ").is_err());
    }

    #[test]
    fn sanitizes_folder_names_including_windows_reserved_and_illegal_chars() {
        assert_eq!(
            sanitize_folder_name("Late Night: Drives / 2026?*", "37i9dQZF"),
            "Late Night Drives 2026"
        );
        assert_eq!(
            sanitize_folder_name("Rock & Roll!", "37i9dQZF"),
            "Rock & Roll!"
        );
        assert_eq!(sanitize_folder_name("CON", "37i9dQZF12"), "Spotify 37i9dQZF");
        assert_eq!(sanitize_folder_name("...", "1234567890"), "Spotify 12345678");
    }

    #[test]
    fn parses_spotdl_simple_tui_output_lines_and_strips_ansi() {
        assert_eq!(
            parse_spotdl_line("\x1b[32mFound 18 songs in Road Trip (Playlist)\x1b[0m"),
            SpotdlLineAction::TotalTracks(18)
        );
        assert_eq!(
            parse_spotdl_line("Downloaded \"Daft Punk - Instant Crush\": https://youtube.com/watch?v=1"),
            SpotdlLineAction::Downloaded("Daft Punk - Instant Crush".into())
        );
        assert_eq!(
            parse_spotdl_line("Skipping Daft Punk - Get Lucky (file already exists)"),
            SpotdlLineAction::Skipped("Daft Punk - Get Lucky".into())
        );
        assert_eq!(
            parse_spotdl_line("Skipping Taylor Swift - Anti-Hero (file already exists) (duplicate)"),
            SpotdlLineAction::Skipped("Taylor Swift - Anti-Hero".into())
        );
        assert_eq!(
            parse_spotdl_line("Message: 'Skipping %s (file already exists)'"),
            SpotdlLineAction::Log("Message: 'Skipping %s (file already exists)'".into())
        );
        assert_eq!(
            parse_spotdl_line("Arguments: ('Hellogoodbye - Here (In Your Arms)', 'Getting audio meta')"),
            SpotdlLineAction::Log("Arguments: ('Hellogoodbye - Here (In Your Arms)', 'Getting audio meta')".into())
        );
        assert_eq!(
            parse_spotdl_line("File \"rich\\logging.py\", line 180, in emit"),
            SpotdlLineAction::Log("File \"rich\\logging.py\", line 180, in emit".into())
        );
        assert!(matches!(
            parse_spotdl_line("AudioProviderError: YT-DLP download error - HTTP Error 429"),
            SpotdlLineAction::Failed(_)
        ));
    }

    #[test]
    fn validates_spotify_redirect_and_thumbnail_allowlists() {
        assert!(is_allowed_spotify_redirect_host("open.spotify.com"));
        assert!(is_allowed_spotify_redirect_host("spotify.link"));
        assert!(!is_allowed_spotify_redirect_host("evil-spotify.com"));
        assert!(!is_allowed_spotify_redirect_host("127.0.0.1"));

        assert!(validate_spotify_thumbnail_url("https://i.scdn.co/image/abc").is_some());
        assert!(validate_spotify_thumbnail_url("https://image-cdn-ak.spotifycdn.com/image/abc").is_some());
        assert!(validate_spotify_thumbnail_url("http://i.scdn.co/image/abc").is_none());
        assert!(validate_spotify_thumbnail_url("https://169.254.169.254/latest/meta-data").is_none());
        assert!(validate_spotify_thumbnail_url("javascript:alert(1)").is_none());
        assert!(validate_spotify_thumbnail_url("https://user:pass@i.scdn.co/image/abc").is_none());
        assert!(validate_spotify_thumbnail_url("https://evilscdn.co/image/abc").is_none());
    }

    #[test]
    fn validates_spotdl_release_url_and_sha256_integrity_helpers() {
        assert!(validate_spotdl_download_url(
            "https://github.com/spotDL/spotify-downloader/releases/download/v4.2.10/spotdl-4.2.10-win32.exe"
        )
        .is_ok());
        assert!(validate_spotdl_download_url("https://evil.example/spotdl-win32.exe").is_err());
        assert!(validate_spotdl_download_url(
            "http://github.com/spotDL/spotify-downloader/releases/download/v4.2.10/spotdl-win32.exe"
        )
        .is_err());
        assert!(validate_spotdl_download_url(
            "https://github.com/spotDL/spotify-downloader/releases/download/../../attacker/repo/releases/download/v1/spotdl-win32.exe"
        )
        .is_err());
        assert!(validate_spotdl_download_url(
            "https://github.com:8443/spotDL/spotify-downloader/releases/download/v4.2.10/spotdl-win32.exe"
        )
        .is_err());

        #[cfg(not(target_os = "android"))]
        {
            let good_assets = vec![
                platform::GitHubAsset {
                    name: "other-tool.exe".into(),
                    browser_download_url: "https://github.com/spotDL/spotify-downloader/releases/download/v4.2.10/other-tool.exe".into(),
                    digest: None,
                },
                platform::GitHubAsset {
                    name: "spotdl-4.2.10-win32.exe".into(),
                    browser_download_url: "https://github.com/spotDL/spotify-downloader/releases/download/v4.2.10/spotdl-4.2.10-win32.exe".into(),
                    digest: Some(format!("sha256:{}", "a".repeat(64))),
                },
            ];
            let picked = platform::select_windows_asset(&good_assets).unwrap();
            assert_eq!(picked.name, "spotdl-4.2.10-win32.exe");
            assert_eq!(
                platform::parse_asset_sha256_digest(picked).unwrap(),
                "a".repeat(64)
            );

            let bad_only = vec![platform::GitHubAsset {
                name: "unrelated.exe".into(),
                browser_download_url: "https://github.com/spotDL/spotify-downloader/releases/download/v4.2.10/unrelated.exe".into(),
                digest: None,
            }];
            assert!(platform::select_windows_asset(&bad_only).is_none());

            let cs_text = format!(
                "{}  ./spotdl-4.2.10-win32.exe\n{}  spotdl-linux\n",
                "b".repeat(64),
                "c".repeat(64)
            );
            assert_eq!(
                platform::find_checksum_in_text(&cs_text, "spotdl-4.2.10-win32.exe", false).unwrap(),
                "b".repeat(64)
            );
            assert!(platform::find_checksum_in_text(&cs_text, "missing.exe", false).is_none());
            // Bare hash only allowed for dedicated per-asset checksum files
            assert!(platform::find_checksum_in_text(&"d".repeat(64), "spotdl-4.2.10-win32.exe", false).is_none());
            assert_eq!(
                platform::find_checksum_in_text(&"d".repeat(64), "spotdl-4.2.10-win32.exe", true).unwrap(),
                "d".repeat(64)
            );
        }
    }
}
