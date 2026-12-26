//! Smart audiobook detection, metadata rescue, series extraction, and sibling reconciliation.
//!
//! Pure-Rust implementation (no regex crate) so `cargo test --offline` stays self-contained
//! and every string operation respects UTF-8 char boundaries.

use std::collections::HashMap;

use crate::audio::MediaType;
use crate::db::{FolderKind, NewChapterInput, NewTrackInput};

/// Minimum duration (45 minutes in ms) for a file with an audiobook sibling to auto-classify
/// as `MediaType::Audiobook` inside a `FolderKind::Music` directory.
const LONG_SIBLING_AUDIOBOOK_MS: u64 = 2_700_000;

/// Minimum duration (20 minutes in ms) for a `"Spoken Word"` genre tag to classify as an
/// audiobook so short spoken-word music/poetry tracks stay in Music.
const SPOKEN_WORD_AUDIOBOOK_MS: u64 = 1_200_000;

/// Known audio extensions stripped from filenames (`.m4b.mp4` handled before single exts).
const AUDIO_EXTS: &[&str] = &[
    ".m4b.mp4", ".m4b", ".m4a", ".mp4", ".mp3", ".flac", ".ogg", ".wav", ".aac", ".opus",
];

/// Generic folder names that must never be inferred as a series name.
const GENERIC_PARENT_DIRS: &[&str] = &[
    "audiobooks",
    "audiobook",
    "books",
    "book",
    "downloads",
    "download",
    "music",
    "media",
    "android mediastore",
    "podcasts",
    "podcast",
    "audio",
    "library",
    "root",
    "unknown",
];

/// Signals collected from filesystem/MediaStore/tags for multi-signal audiobook detection.
#[derive(Debug, Clone)]
pub struct AudioSignals {
    pub folder_kind: FolderKind,
    pub file_name: String,
    pub parent_dir: Option<String>,
    pub sibling_has_audiobook: bool,
    pub is_mediastore_audiobook: bool,
    pub mp4_media_type_is_audiobook: bool,
    pub genre: Option<String>,
    pub chapter_count: usize,
    pub duration_ms: u64,
}

/// Cleaned title, optional tagline subtitle, and inferred series metadata for an audiobook.
#[derive(Debug, Clone, PartialEq)]
pub struct CleanedBookMeta {
    pub title: String,
    pub subtitle: Option<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
}

/// Returns `true` for `.m4b` and double-extension `.m4b.mp4` filenames (case-insensitive).
pub(crate) fn is_m4b_file(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".m4b") || lower.ends_with(".m4b.mp4")
}

/// Classifies an audio item as `MediaType::Audiobook` or `MediaType::Music` using multi-signal
/// heuristics (Spec §5.3.2).
pub fn resolve_audiobook_media_type(signals: &AudioSignals) -> MediaType {
    if signals.folder_kind == FolderKind::Audiobook
        || is_m4b_file(&signals.file_name)
        || signals.is_mediastore_audiobook
        || signals.mp4_media_type_is_audiobook
        || signals.chapter_count >= 2
        || (signals.duration_ms >= LONG_SIBLING_AUDIOBOOK_MS && signals.sibling_has_audiobook)
    {
        return MediaType::Audiobook;
    }

    if let Some(genre) = signals.genre.as_deref() {
        let g = genre.to_ascii_lowercase();
        if g.contains("audiobook")
            || g.contains("audio book")
            || (g.contains("spoken word") && signals.duration_ms >= SPOKEN_WORD_AUDIOBOOK_MS)
        {
            return MediaType::Audiobook;
        }
    }

    MediaType::Music
}

/// Strips a known audio extension (including `.m4b.mp4`) without eating dots in titles like `Vol. 2.5`.
pub(crate) fn strip_audio_extensions(file_name: &str) -> &str {
    let trimmed = file_name.trim();
    let lower = trimmed.to_ascii_lowercase();
    for ext in AUDIO_EXTS {
        if lower.ends_with(ext) && trimmed.len() > ext.len() {
            return trimmed[..trimmed.len() - ext.len()].trim();
        }
    }
    trimmed
}

/// Collapses non-alphanumeric runs to single spaces and lowercases for guarded equality checks.
fn normalize_cmp(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn is_generic_parent_dir(cleaned_dir: &str) -> bool {
    let norm = normalize_cmp(cleaned_dir);
    norm.is_empty() || GENERIC_PARENT_DIRS.contains(&norm.as_str())
}

/// Recognizes ASCII colon and common filesystem-safe Unicode colon lookalikes
/// (`꞉` U+A789 modifier letter colon, `：` U+FF1A fullwidth colon, `∶` U+2236 ratio, `˸` U+02F8).
fn is_colon_char(c: char) -> bool {
    matches!(c, ':' | '\u{A789}' | '\u{FF1A}' | '\u{2236}' | '\u{02F8}')
}

/// Strips a trailing hyphen-wrapped Audible ASIN tag such as `"-B0DK282SYV-"` or `"[B0DK282SYV]"`.
fn strip_trailing_asin_tag(s: &str) -> &str {
    let t = s.trim();
    for (open, close) in [('-', '-'), ('[', ']'), ('(', ')')] {
        if let Some(without_close) = t.strip_suffix(close) {
            if let Some(open_pos) = without_close.rfind(open) {
                let candidate = &without_close[open_pos + open.len_utf8()..];
                if candidate.len() == 10
                    && candidate.starts_with("B0")
                    && candidate.bytes().all(|b| b.is_ascii_alphanumeric())
                {
                    return without_close[..open_pos].trim();
                }
            }
        }
    }
    t
}

/// Collapses internal whitespace runs and trims surrounding delimiter punctuation.
fn clean_segment(s: &str) -> String {
    let trimmed = s
        .trim()
        .trim_matches(|c: char| is_colon_char(c) || matches!(c, ',' | ';' | '-' | '–' | '—' | '|'))
        .trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

/// Strips bracketed/parenthesized edition tags such as `[Unabridged]`, `(Abridged)`, `[M4B]`.
/// Returns `(cleaned_text, extracted_subtitle)`.
fn strip_release_tags(input: &str) -> (String, Option<String>) {
    const EDITION_TAGS: &[&str] = &[
        "unabridged",
        "abridged",
        "full cast",
        "audiobook",
        "m4b",
        "mp3",
        "a novel",
    ];

    let mut out = String::with_capacity(input.len());
    let mut subtitle: Option<String> = None;
    let mut rest = input;

    while let Some((open_idx, open_ch)) = rest
        .char_indices()
        .find(|(_, c)| *c == '[' || *c == '(')
    {
        let close_ch = if open_ch == '[' { ']' } else { ')' };
        let after_open = &rest[open_idx + open_ch.len_utf8()..];
        if let Some(close_rel) = after_open.find(close_ch) {
            let inner = after_open[..close_rel].trim();
            let inner_lower = inner.to_ascii_lowercase();
            let is_edition = EDITION_TAGS.contains(&inner_lower.as_str());
            if is_edition {
                out.push_str(&rest[..open_idx]);
                out.push(' ');
                if subtitle.is_none()
                    && (inner_lower == "unabridged"
                        || inner_lower == "abridged"
                        || inner_lower == "a novel"
                        || inner_lower == "full cast")
                {
                    subtitle = Some(inner.to_string());
                }
                rest = &after_open[close_rel + close_ch.len_utf8()..];
                continue;
            }
            // Keep non-edition brackets intact and continue scanning after closing delimiter.
            let end = open_idx + open_ch.len_utf8() + close_rel + close_ch.len_utf8();
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else {
            out.push_str(rest);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    let cleaned = strip_trailing_asin_tag(&out);
    (clean_segment(cleaned), subtitle)
}

/// Splits trailing marketing taglines (`A LitRPG...`, `A Novel`, `Unabridged`, etc.).
fn split_tagline(input: &str) -> (String, Option<String>) {
    const TAGLINE_PHRASES: &[&str] = &[
        "a litrpg",
        "a progression fantasy",
        "a gamelit",
        "a novel",
        "a sci-fi",
        "a fantasy novel",
        "unabridged",
        "abridged",
    ];

    let trimmed = input.trim();
    // Use ASCII-only lowercase mapping? Guard byte-length parity so offsets stay exact.
    if trimmed.is_ascii() {
        let lower = trimmed.to_ascii_lowercase();
        let mut best_split: Option<usize> = None;
        for phrase in TAGLINE_PHRASES {
            let mut search_from = 0;
            while let Some(rel) = lower[search_from..].find(phrase) {
                let idx = search_from + rel;
                let before_ok = idx > 0
                    && trimmed[..idx].chars().last().is_some_and(|c| {
                        c.is_whitespace() || is_colon_char(c) || matches!(c, '-' | '–' | '—' | ',' | '|')
                    });
                let after_idx = idx + phrase.len();
                let is_prefix_genre =
                    *phrase == "a litrpg" || *phrase == "a gamelit";
                let after_ok = is_prefix_genre
                    || after_idx == lower.len()
                    || lower[after_idx..].chars().next().is_some_and(|c| {
                        c.is_whitespace() || is_colon_char(c) || matches!(c, ',' | '-' | '–' | '—' | '.')
                    });
                if before_ok && after_ok {
                    // For "a novel" / "unabridged" / "abridged", only split when at the end or separated.
                    let base_candidate = clean_segment(&trimmed[..idx]);
                    if !base_candidate.is_empty() {
                        best_split = Some(best_split.map_or(idx, |prev| prev.min(idx)));
                        break;
                    }
                }
                search_from = idx + phrase.len();
            }
        }
        if let Some(idx) = best_split {
            let base = clean_segment(&trimmed[..idx]);
            let tag = clean_segment(&trimmed[idx..]);
            if !base.is_empty() && !tag.is_empty() {
                return (base, Some(tag));
            }
        }
        return (trimmed.to_string(), None);
    }

    // Unicode-safe fallback: scan word boundaries via char_indices.
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    for (ci, &(byte_idx, ch)) in chars.iter().enumerate() {
        if ci == 0 {
            continue;
        }
        let prev = chars[ci - 1].1;
        if !(prev.is_whitespace() || is_colon_char(prev) || matches!(prev, '-' | '–' | '—' | ',' | '|')) {
            continue;
        }
        if !ch.is_ascii() {
            continue;
        }
        let tail = &trimmed[byte_idx..];
        let tail_prefix_ascii: String = tail
            .chars()
            .take(24)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        for phrase in TAGLINE_PHRASES {
            if tail_prefix_ascii.starts_with(phrase) {
                let is_prefix_genre =
                    *phrase == "a litrpg" || *phrase == "a gamelit";
                let after_ok = is_prefix_genre
                    || tail.len() == phrase.len()
                    || tail[phrase.len()..].chars().next().is_some_and(|c| {
                        c.is_whitespace() || is_colon_char(c) || matches!(c, ',' | '-' | '–' | '—' | '.')
                    });
                if after_ok {
                    let base = clean_segment(&trimmed[..byte_idx]);
                    let tag = clean_segment(tail);
                    if !base.is_empty() && !tag.is_empty() {
                        return (base, Some(tag));
                    }
                }
            }
        }
    }

    (trimmed.to_string(), None)
}

/// Parses a positive series number (`0 < n < 500`, supporting optional single decimal like `2.5`)
/// from the start of `s`, returning `(value, bytes_consumed)`.
fn parse_bounded_number(s: &str) -> Option<(f64, usize)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    let mut end = i;
    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        let mut j = i + 1;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        end = j;
    }
    let val: f64 = s[..end].parse().ok()?;
    if val.is_finite() && val > 0.0 && val < 500.0 {
        Some((val, end))
    } else {
        None
    }
}

/// Extracts a leading book index `< 500` from filenames or titles such as
/// `"1 Dungeon Crawler Carl"`, `"02 - Title"`, `"2.5 Side Story"`, `"03. Title"`.
/// Ignores bare numbers like `"1984"` and 4-digit years `>= 500`.
fn extract_leading_number(input: &str) -> (Option<f64>, &str) {
    let trimmed = input.trim();
    let Some((num, consumed)) = parse_bounded_number(trimmed) else {
        return (None, trimmed);
    };
    let after = &trimmed[consumed..];
    let Some(first_sep) = after.chars().next() else {
        // Pure number with no title remainder (e.g. "42").
        return (None, trimmed);
    };
    let valid_sep =
        first_sep.is_whitespace() || matches!(first_sep, '.' | '-' | '_' | '–' | '—');
    if !valid_sep {
        // Reject patterns like "20,000 Leagues" or "3rd" or "2Fast".
        return (None, trimmed);
    }
    let rem = after
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '.' | '-' | '_' | '–' | '—' | ':')
        })
        .trim();
    if rem.is_empty() {
        (None, trimmed)
    } else {
        (Some(num), rem)
    }
}

#[derive(Debug, Default)]
struct InlineSeriesMatch {
    series: Option<String>,
    series_index: Option<f64>,
    title_remainder: Option<String>,
}

/// Looks for `Book N`, `Bk. N`, `Vol. N`, `Volume N`, `Part N`, `Pt. N`, or `#N` inside `text`
/// and returns `(match_start, match_end, parsed_number)`.
fn find_inline_marker(text: &str) -> Option<(usize, usize, f64)> {
    const KEYWORDS: &[&str] = &["volume", "book", "part", "vol.", "vol", "bk.", "bk", "pt.", "pt"];

    for (idx, ch) in text.char_indices() {
        if ch == '#' {
            let prev_ok = idx == 0
                || text[..idx]
                    .chars()
                    .last()
                    .is_some_and(|c| !c.is_alphanumeric());
            if !prev_ok {
                continue;
            }
            let after_hash = &text[idx + 1..];
            let ws_len = after_hash
                .bytes()
                .take_while(|b| b.is_ascii_whitespace())
                .count();
            if let Some((num, consumed)) = parse_bounded_number(&after_hash[ws_len..]) {
                let end = idx + 1 + ws_len + consumed;
                let after_ok = end == text.len()
                    || text[end..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_alphanumeric());
                if after_ok {
                    return Some((idx, end, num));
                }
            }
            continue;
        }

        if !ch.is_ascii_alphabetic() {
            continue;
        }
        let prev_ok = idx == 0
            || text[..idx]
                .chars()
                .last()
                .is_some_and(|c| !c.is_alphanumeric());
        if !prev_ok {
            continue;
        }

        let tail = &text[idx..];
        let tail_lower_prefix: String = tail
            .chars()
            .take(10)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        for kw in KEYWORDS {
            if !tail_lower_prefix.starts_with(kw) {
                continue;
            }
            let after_kw = &tail[kw.len()..];
            let ws_len = after_kw
                .bytes()
                .take_while(|b| b.is_ascii_whitespace() || *b == b'.' || *b == b'#')
                .count();
            // Require at least one separator char between keyword and digit so "Book1" doesn't overmatch accidentally.
            // Wait: allow "Book 7", "Vol.3", "Book #7".
            if ws_len == 0 {
                continue;
            }
            if let Some((num, consumed)) = parse_bounded_number(&after_kw[ws_len..]) {
                let end = idx + kw.len() + ws_len + consumed;
                let after_ok = end == text.len()
                    || text[end..]
                        .chars()
                        .next()
                        .is_some_and(|c| !c.is_alphanumeric());
                if after_ok {
                    return Some((idx, end, num));
                }
            }
        }
    }
    None
}

/// Splits `s` on the last `:` or spaced dash (` - `, ` – `, ` — `), returning `(left, right)`.
fn split_last_major_delimiter(s: &str) -> Option<(String, String)> {
    let mut best: Option<(usize, usize)> = None;
    for (idx, ch) in s.char_indices() {
        if is_colon_char(ch) {
            best = Some((idx, ch.len_utf8()));
        } else if matches!(ch, '-' | '–' | '—') {
            let prev_ws = idx > 0 && s[..idx].chars().last().is_some_and(|c| c.is_whitespace());
            let next_idx = idx + ch.len_utf8();
            let next_ws = next_idx < s.len()
                && s[next_idx..].chars().next().is_some_and(|c| c.is_whitespace());
            if prev_ws && next_ws {
                best = Some((idx, ch.len_utf8()));
            }
        }
    }
    let (idx, len) = best?;
    let left = clean_segment(&s[..idx]);
    let right = clean_segment(&s[idx + len..]);
    if !left.is_empty() && !right.is_empty() {
        Some((left, right))
    } else {
        None
    }
}

fn is_only_trailing_bracket_tag(s: &str) -> bool {
    let t = s.trim();
    (t.starts_with('[') && t.ends_with(']') && !t[1..t.len() - 1].contains(']'))
        || (t.starts_with('(') && t.ends_with(')') && !t[1..t.len() - 1].contains(')'))
}

/// Extracts inline series metadata from forms like:
/// - `"This Inevitable Ruin: Dungeon Crawler Carl, Book 7"`
/// - `"This Inevitable Ruin: Dungeon Crawler Carl, Book 7 [B0DJ2P6R9G]"`
/// - `"This Inevitable Ruin: Dungeon Crawler Carl, Book 7 - A LitRPG Adventure"`
/// - `"This Inevitable Ruin (Dungeon Crawler Carl, Book 7)"`
/// - `"Dungeon Crawler Carl, Book 7: This Inevitable Ruin"`
/// - `"Dungeon Crawler Carl #2.5"`
fn extract_inline_series(input: &str) -> Option<InlineSeriesMatch> {
    // Pass 1: check parenthesized/bracketed inline markers like "Title (Series, Book 7)".
    let mut search = 0;
    while let Some(rel_open) = input[search..].find(['(', '[']) {
        let open_idx = search + rel_open;
        let open_ch = input[open_idx..].chars().next()?;
        let close_ch = if open_ch == '(' { ')' } else { ']' };
        let inner_start = open_idx + open_ch.len_utf8();
        if let Some(rel_close) = input[inner_start..].find(close_ch) {
            let close_idx = inner_start + rel_close;
            let inner = &input[inner_start..close_idx];
            if let Some((m_start, _m_end, num)) = find_inline_marker(inner) {
                let series_raw = clean_segment(&inner[..m_start]);
                let mut title_raw = String::with_capacity(input.len());
                title_raw.push_str(&input[..open_idx]);
                title_raw.push(' ');
                title_raw.push_str(&input[close_idx + close_ch.len_utf8()..]);
                let title_clean = clean_segment(&title_raw);
                return Some(InlineSeriesMatch {
                    series: (!series_raw.is_empty()).then_some(series_raw),
                    series_index: Some(num),
                    title_remainder: (!title_clean.is_empty()).then_some(title_clean),
                });
            }
            search = close_idx + close_ch.len_utf8();
        } else {
            break;
        }
    }

    // Pass 2: unbracketed inline marker.
    let (m_start, m_end, num) = find_inline_marker(input)?;
    let before = clean_segment(&input[..m_start]);
    let raw_after = input[m_end..].trim_start();
    let after_starts_with_colon = raw_after.chars().next().is_some_and(is_colon_char);
    let after_raw = clean_segment(&input[m_end..]);
    let after = if is_only_trailing_bracket_tag(&after_raw) {
        String::new()
    } else {
        after_raw
    };

    if !before.is_empty() {
        // e.g. "This Inevitable Ruin: Dungeon Crawler Carl, Book 7" (with optional trailing
        // bracket/ASIN tag or tagline) — NOT "Star Wars: Thrawn, Book 1: Heir to the Empire".
        let trailing_is_non_title = after.is_empty()
            || raw_after.starts_with(['-', '–', '—', '[', '('])
            || split_tagline(&after).1.is_some();
        if !after_starts_with_colon && trailing_is_non_title {
            if let Some((left, right)) = split_last_major_delimiter(&before) {
                return Some(InlineSeriesMatch {
                    series: Some(right),
                    series_index: Some(num),
                    title_remainder: Some(left),
                });
            }
        }
        if after.is_empty() {
            return Some(InlineSeriesMatch {
                series: Some(before),
                series_index: Some(num),
                title_remainder: None,
            });
        }
    }

    if !before.is_empty() && !after.is_empty() {
        // e.g. "Dungeon Crawler Carl, Book 7: This Inevitable Ruin"
        return Some(InlineSeriesMatch {
            series: Some(before),
            series_index: Some(num),
            title_remainder: Some(after),
        });
    }

    // e.g. "Book 7: This Inevitable Ruin"
    Some(InlineSeriesMatch {
        series: None,
        series_index: Some(num),
        title_remainder: (!after.is_empty()).then_some(after),
    })
}

fn is_junk_title(raw_title: &str, chapters: &[NewChapterInput]) -> bool {
    let trimmed = raw_title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    const JUNK: &[&str] = &[
        "opening credits",
        "opening credit",
        "intro",
        "introduction",
        "prologue",
        "title",
        "cover",
        "chapter 1",
        "chapter 01",
        "chapter 001",
        "ch 1",
        "ch 01",
        "track 1",
        "track 01",
        "track 001",
        "unknown",
        "unknown title",
        "untitled",
        "audiobook",
    ];
    if JUNK.contains(&lower.as_str()) {
        return true;
    }
    if let Some(ch0) = chapters.first() {
        let ch0_trimmed = ch0.title.trim();
        if !ch0_trimmed.is_empty() && trimmed.eq_ignore_ascii_case(ch0_trimmed) {
            return true;
        }
    }
    false
}

fn clean_parent_dir_name(parent_dir: Option<&str>) -> Option<String> {
    parent_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            let (no_tags, _) = strip_release_tags(raw);
            let (base, _) = split_tagline(&no_tags);
            clean_segment(&base)
        })
        .filter(|s| !s.is_empty())
}

fn infer_parent_dir_series(
    parent_dir_clean: Option<&str>,
    artist: &str,
    album_artist: &str,
    title: &str,
    series_index: Option<f64>,
    sibling_audiobook_count: usize,
) -> Option<String> {
    let pdir = parent_dir_clean?;
    let not_generic = !is_generic_parent_dir(pdir);
    let enough_evidence = sibling_audiobook_count >= 2 || series_index.is_some();
    let pdir_norm = normalize_cmp(pdir);
    let artist_norm = normalize_cmp(artist);
    let album_artist_norm = normalize_cmp(album_artist);
    let title_norm = normalize_cmp(title);

    let matches_artist = !artist_norm.is_empty()
        && artist_norm != "unknown artist"
        && pdir_norm == artist_norm;
    let matches_album_artist = !album_artist_norm.is_empty()
        && album_artist_norm != "unknown artist"
        && pdir_norm == album_artist_norm;
    let not_author_folder = !matches_artist && !matches_album_artist;

    // Standalone book folder where parent_dir == title stays series = None,
    // while a self-titled Book 1 inside a multi-book series folder (sibling_count >= 2)
    // keeps the series (e.g. "1 Dungeon Crawler Carl.m4b" in a 7-book DCC folder).
    let not_standalone_title_folder =
        pdir_norm != title_norm || sibling_audiobook_count >= 2;

    if not_generic && enough_evidence && not_author_folder && not_standalone_title_folder {
        Some(pdir.to_string())
    } else {
        None
    }
}

/// Executes the full audiobook metadata cleanup pipeline:
/// 1. Series & series index extraction cascade (embedded tags -> inline patterns -> leading filename index + guarded `parent_dir`)
/// 2. Title rescue (when `raw_title` is junk or matches `chapters[0].title`), skipping `album` when it matches `series`/`parent_dir`
/// 3. Leading number stripping and tagline/subtitle splitting while preserving genuine colon titles.
#[allow(clippy::too_many_arguments)]
pub fn clean_audiobook_metadata(
    raw_title: &str,
    album: &str,
    artist: &str,
    album_artist: &str,
    file_name: &str,
    parent_dir: Option<&str>,
    chapters: &[NewChapterInput],
    tag_series: Option<&str>,
    tag_series_index: Option<f64>,
    track_no: Option<u32>,
    sibling_audiobook_count: usize,
) -> CleanedBookMeta {
    let file_stem = strip_audio_extensions(file_name);
    let (file_no_tags, file_tag_subtitle) = strip_release_tags(file_stem);
    let (file_base, file_tagline) = split_tagline(&file_no_tags);
    let mut subtitle: Option<String> = file_tag_subtitle.or(file_tagline);

    // Clean parent_dir for guarded inference and album/title comparisons.
    let parent_dir_clean = clean_parent_dir_name(parent_dir);

    // Priority 1: embedded tags
    let mut series: Option<String> = tag_series
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let mut series_index: Option<f64> =
        tag_series_index.filter(|v| v.is_finite() && *v > 0.0);

    // Priority 2: inline patterns (`Book N`, `#N`, `Part N`, `Vol. N`, decimals like `2.5`)
    let mut inline_title: Option<String> = None;
    let inline_from_file = extract_inline_series(&file_base);
    let inline_from_title = if inline_from_file.is_none() {
        let (title_no_tags, _) = strip_release_tags(raw_title);
        extract_inline_series(&title_no_tags)
    } else {
        None
    };
    if let Some(m) = inline_from_file.or(inline_from_title) {
        if series.is_none() {
            series = m.series;
        }
        if series_index.is_none() {
            series_index = m.series_index;
        }
        inline_title = m.title_remainder;
    }

    // Priority 3: leading filename index (< 500) + guarded parent_dir inference
    let (leading_idx_from_file, file_after_leading) = extract_leading_number(&file_base);
    let file_after_leading = clean_segment(file_after_leading);
    if series_index.is_none() {
        if let Some(idx) = leading_idx_from_file {
            series_index = Some(idx);
        }
    }

    // Determine provisional title BEFORE parent_dir equality guard (so self-titled standalone
    // books are caught properly).
    let raw_junk = is_junk_title(raw_title, chapters);
    let (raw_no_tags, raw_tag_sub) = strip_release_tags(raw_title);
    let (raw_base, raw_tagline) = split_tagline(&raw_no_tags);
    if subtitle.is_none() {
        subtitle = raw_tag_sub.or(raw_tagline);
    }

    let album_trimmed = album.trim();
    let album_is_unknown =
        album_trimmed.is_empty() || album_trimmed.eq_ignore_ascii_case("Unknown Album");

    let pick_album_fallback = |resolved_series: Option<&str>| -> Option<String> {
        if album_is_unknown || is_junk_title(album_trimmed, chapters) {
            return None;
        }
        let album_norm = normalize_cmp(album_trimmed);
        if album_norm.is_empty() {
            return None;
        }
        if let Some(ser) = resolved_series {
            if album_norm == normalize_cmp(ser) {
                return None;
            }
        }
        if let Some(pdir) = parent_dir_clean.as_deref() {
            if album_norm == normalize_cmp(pdir) {
                return None;
            }
        }
        Some(album_trimmed.to_string())
    };

    let provisional_title = if raw_junk {
        inline_title
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| pick_album_fallback(series.as_deref()))
            .or_else(|| (!file_after_leading.is_empty()).then(|| file_after_leading.clone()))
            .unwrap_or_else(|| file_base.clone())
    } else if let Some(ref it) = inline_title {
        if !it.is_empty() {
            it.clone()
        } else {
            raw_base.clone()
        }
    } else {
        let (title_leading, title_rem) = extract_leading_number(&raw_base);
        if let Some(n) = title_leading {
            if series_index == Some(n) || (series_index.is_none() && series.is_some()) {
                clean_segment(title_rem)
            } else {
                raw_base.clone()
            }
        } else {
            raw_base.clone()
        }
    };

    if series.is_none() {
        series = infer_parent_dir_series(
            parent_dir_clean.as_deref(),
            artist,
            album_artist,
            &provisional_title,
            series_index,
            sibling_audiobook_count,
        );
    }

    // Track number fallback only when a series is already identified among sibling books.
    if series.is_some() && series_index.is_none() && sibling_audiobook_count >= 2 {
        if let Some(tno) = track_no {
            if tno > 0 && tno < 500 {
                series_index = Some(tno as f64);
            }
        }
    }

    let mut final_title = if raw_junk {
        inline_title
            .filter(|s| !s.is_empty())
            .or_else(|| pick_album_fallback(series.as_deref()))
            .or_else(|| (!file_after_leading.is_empty()).then_some(file_after_leading))
            .unwrap_or(file_base)
    } else {
        provisional_title
    };

    // Strip any stray leading book number from final title if it matches our extracted series_index.
    if let (Some(n), rem) = extract_leading_number(&final_title) {
        if series_index == Some(n) {
            let cleaned = clean_segment(rem);
            if !cleaned.is_empty() {
                final_title = cleaned;
            }
        }
    }

    final_title = clean_segment(&final_title);
    if final_title.is_empty() {
        final_title = strip_audio_extensions(file_name).to_string();
    }

    CleanedBookMeta {
        title: final_title,
        subtitle,
        series,
        series_index,
    }
}

/// Normalizes sibling audiobook tracks sharing the same `parent_dir` to the shortest canonical
/// extracted series name when it is a case-insensitive prefix of sibling folder-derived series
/// names (or differs only in casing).
pub fn reconcile_folder_series(tracks: &mut [NewTrackInput]) {
    let mut by_dir: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, track) in tracks.iter().enumerate() {
        if track.media_type != MediaType::Audiobook {
            continue;
        }
        if let Some(dir) = track.parent_dir.as_deref().map(str::trim) {
            if !dir.is_empty() {
                by_dir.entry(dir.to_string()).or_default().push(idx);
            }
        }
    }

    for (dir_name, indices) in by_dir {
        if indices.len() < 2 {
            continue;
        }
        let actual_count = indices.len();
        let dir_lower = dir_name.to_ascii_lowercase();
        let dir_base = clean_parent_dir_name(Some(&dir_name));
        let dir_base_lower = dir_base
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        // Backfill series from parent_dir for audiobooks that initially had `series: None`
        // because the pre-pass undercounted tag-/chapter-/duration-detected siblings inside
        // a `FolderKind::Music` directory. All generic, author-folder, and standalone guards
        // still apply via `infer_parent_dir_series`.
        for &i in &indices {
            let missing_series = tracks[i]
                .series
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty);
            if missing_series {
                tracks[i].series = infer_parent_dir_series(
                    dir_base.as_deref(),
                    &tracks[i].artist,
                    &tracks[i].album_artist,
                    &tracks[i].title,
                    tracks[i].series_index,
                    actual_count,
                );
            }
        }

        let candidates: Vec<String> = indices
            .iter()
            .filter_map(|&i| tracks[i].series.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();

        if candidates.len() < 2 {
            continue;
        }

        // Find the shortest canonical name that prefixes at least one sibling series (or matches case-insensitively).
        let mut sorted = candidates.clone();
        sorted.sort_by_key(|s| s.len());
        sorted.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        for canon in &sorted {
            let canon_lower = canon.to_ascii_lowercase();
            for &i in &indices {
                let Some(current) = tracks[i].series.as_deref() else {
                    continue;
                };
                let curr_trimmed = current.trim();
                let curr_lower = curr_trimmed.to_ascii_lowercase();
                if curr_trimmed == canon.as_str() {
                    continue;
                }
                if curr_lower == canon_lower {
                    tracks[i].series = Some(canon.clone());
                    continue;
                }
                if curr_lower.starts_with(&canon_lower) {
                    let rest = &curr_lower[canon_lower.len()..];
                    let has_boundary = rest
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_whitespace() || is_colon_char(c) || matches!(c, '-' | '–' | '—' | ','));
                    let is_folder_derived =
                        curr_lower == dir_lower || curr_lower == dir_base_lower;
                    let (_, rest_tagline) = split_tagline(curr_trimmed);
                    if has_boundary && (is_folder_derived || rest_tagline.is_some()) {
                        tracks[i].series = Some(canon.clone());
                        continue;
                    }
                }
                if canon.len() >= 3 {
                    if let Some((_left, right)) = split_last_major_delimiter(curr_trimmed) {
                        if right.eq_ignore_ascii_case(canon) {
                            tracks[i].series = Some(canon.clone());
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::CURRENT_METADATA_VERSION;

    fn base_signals() -> AudioSignals {
        AudioSignals {
            folder_kind: FolderKind::Music,
            file_name: "track.m4a".to_string(),
            parent_dir: Some("Library".to_string()),
            sibling_has_audiobook: false,
            is_mediastore_audiobook: false,
            mp4_media_type_is_audiobook: false,
            genre: None,
            chapter_count: 0,
            duration_ms: 180_000,
        }
    }

    fn make_track_input(
        file_name: &str,
        parent_dir: Option<&str>,
        meta: &CleanedBookMeta,
    ) -> NewTrackInput {
        NewTrackInput {
            folder_id: 1,
            uri: format!("/books/{file_name}"),
            file_name: file_name.to_string(),
            media_type: MediaType::Audiobook,
            title: meta.title.clone(),
            artist: "Matt Dinniman".to_string(),
            album_artist: "Matt Dinniman".to_string(),
            album: "Dungeon Crawler Carl".to_string(),
            track_no: None,
            disc_no: None,
            duration_ms: 36_000_000,
            art_hash: None,
            mtime: 1000,
            size_bytes: 1000,
            lrc_uri: None,
            series: meta.series.clone(),
            series_index: meta.series_index,
            subtitle: meta.subtitle.clone(),
            parent_dir: parent_dir.map(|s| s.to_string()),
            scanned_folder_kind: FolderKind::Audiobook,
            metadata_version: CURRENT_METADATA_VERSION,
        }
    }

    #[test]
    fn multi_signal_detects_m4a_audiobook_with_sibling_m4b_or_chapters() {
        let mut s = base_signals();
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Music);

        s.chapter_count = 2;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        let mut s = base_signals();
        s.mp4_media_type_is_audiobook = true;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        let mut s = base_signals();
        s.is_mediastore_audiobook = true;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        let mut s = base_signals();
        s.genre = Some("Audiobooks / Sci-Fi".to_string());
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        let mut s = base_signals();
        s.genre = Some("Audio Book".to_string());
        s.duration_ms = 300_000;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        // Short spoken-word music tracks (e.g., 4-min Watsky MP3s) stay Music.
        let mut s = base_signals();
        s.file_name = "Welcome To The Family.mp3".to_string();
        s.genre = Some("Spoken Word".to_string());
        s.duration_ms = 240_000;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Music);

        // Long spoken-word recordings (>= 20 min) classify as Audiobook.
        let mut s = base_signals();
        s.genre = Some("Spoken Word".to_string());
        s.duration_ms = 1_800_000;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        let mut s = base_signals();
        s.duration_ms = 2_700_000;
        s.sibling_has_audiobook = true;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Audiobook);

        // Long track WITHOUT sibling audiobook stays music
        let mut s = base_signals();
        s.duration_ms = 2_700_000;
        s.sibling_has_audiobook = false;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Music);

        // Short track WITH sibling audiobook stays music
        let mut s = base_signals();
        s.duration_ms = 180_000;
        s.sibling_has_audiobook = true;
        assert_eq!(resolve_audiobook_media_type(&s), MediaType::Music);
    }

    #[test]
    fn title_rescue_ignores_opening_credits_and_series_named_album() {
        let chapters = vec![NewChapterInput {
            index: 0,
            title: "Opening Credits".to_string(),
            start_ms: 0,
            end_ms: 15_000,
        }];
        let meta = clean_audiobook_metadata(
            "Opening Credits",
            "Dungeon Crawler Carl",
            "Matt Dinniman",
            "Matt Dinniman",
            "This Inevitable Ruin: Dungeon Crawler Carl, Book 7 [Unabridged].m4b",
            Some("Dungeon Crawler Carl A LitRPGG..."),
            &chapters,
            None,
            None,
            None,
            7,
        );
        assert_eq!(meta.title, "This Inevitable Ruin");
        assert_eq!(meta.series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(meta.series_index, Some(7.0));
    }

    #[test]
    fn series_extraction_handles_dcc_folder_numbers_and_book_7_reconciliation() {
        let parent = Some("Dungeon Crawler Carl A LitRPGG...");
        let files = [
            ("1 Dungeon Crawler Carl.m4b", "Dungeon Crawler Carl", 1.0),
            ("2 Carl's Doomsday Scenario.m4b", "Carl's Doomsday Scenario", 2.0),
            (
                "3 The Dungeon Anarchist's Cookbook.m4b",
                "The Dungeon Anarchist's Cookbook",
                3.0,
            ),
            (
                "4 The Gate of the Feral Gods.m4b",
                "The Gate of the Feral Gods",
                4.0,
            ),
            ("5 The Butcher's Masquerade.m4a", "The Butcher's Masquerade", 5.0),
            (
                "6 The Eye of the Bedlam Bride.m4b",
                "The Eye of the Bedlam Bride",
                6.0,
            ),
            (
                "This Inevitable Ruin: Dungeon Crawler Carl, Book 7.m4b",
                "This Inevitable Ruin",
                7.0,
            ),
        ];

        let mut tracks: Vec<NewTrackInput> = files
            .iter()
            .map(|(fname, expected_title, _)| {
                let raw_title = if fname.starts_with("This Inevitable") {
                    "Opening Credits"
                } else {
                    *expected_title
                };
                let meta = clean_audiobook_metadata(
                    raw_title,
                    "Dungeon Crawler Carl",
                    "Matt Dinniman",
                    "Matt Dinniman",
                    fname,
                    parent,
                    &[],
                    None,
                    None,
                    None,
                    files.len(),
                );
                make_track_input(fname, parent, &meta)
            })
            .collect();

        reconcile_folder_series(&mut tracks);

        for (track, (_, expected_title, expected_idx)) in tracks.iter().zip(files.iter()) {
            assert_eq!(
                track.series.as_deref(),
                Some("Dungeon Crawler Carl"),
                "file: {}",
                track.file_name
            );
            assert_eq!(
                track.series_index,
                Some(*expected_idx),
                "file: {}",
                track.file_name
            );
            assert_eq!(track.title, *expected_title, "file: {}", track.file_name);
        }
    }

    #[test]
    fn parent_dir_guards_prevent_standalone_and_author_folders_becoming_series() {
        let standalone = clean_audiobook_metadata(
            "Project Hail Mary",
            "Project Hail Mary",
            "Andy Weir",
            "Andy Weir",
            "Project Hail Mary.m4b",
            Some("Project Hail Mary"),
            &[],
            None,
            None,
            None,
            1,
        );
        assert_eq!(standalone.series, None);
        assert_eq!(standalone.title, "Project Hail Mary");

        let author_martian = clean_audiobook_metadata(
            "The Martian",
            "The Martian",
            "Andy Weir",
            "Andy Weir",
            "The Martian.m4b",
            Some("Andy Weir"),
            &[],
            None,
            None,
            None,
            2,
        );
        let author_phm = clean_audiobook_metadata(
            "Project Hail Mary",
            "Project Hail Mary",
            "Andy Weir",
            "Andy Weir",
            "Project Hail Mary.m4b",
            Some("Andy Weir"),
            &[],
            None,
            None,
            None,
            2,
        );
        assert_eq!(author_martian.series, None);
        assert_eq!(author_phm.series, None);

        let author_with_narrator = clean_audiobook_metadata(
            "The Martian",
            "The Martian",
            "Andy Weir, R.C. Bray",
            "Andy Weir",
            "The Martian.m4b",
            Some("Andy Weir"),
            &[],
            None,
            None,
            None,
            2,
        );
        assert_eq!(author_with_narrator.series, None);
    }

    #[test]
    fn title_rescue_prefers_valid_album_over_numeric_stem_and_skips_junk_album() {
        let valid_album = clean_audiobook_metadata(
            "Opening Credits",
            "Project Hail Mary",
            "Andy Weir",
            "Andy Weir",
            "01.m4b",
            Some("Audiobooks"),
            &[],
            None,
            None,
            None,
            1,
        );
        assert_eq!(valid_album.title, "Project Hail Mary");

        let junk_album = clean_audiobook_metadata(
            "Opening Credits",
            "Opening Credits",
            "Andy Weir",
            "Andy Weir",
            "01_book_one.m4b",
            Some("Audiobooks"),
            &[],
            None,
            None,
            None,
            1,
        );
        assert_ne!(junk_album.title, "Opening Credits");
        assert!(!junk_album.title.eq_ignore_ascii_case("opening credits"));
    }

    #[test]
    fn leading_number_ignores_four_digit_years_like_1984() {
        let book_1984 = clean_audiobook_metadata(
            "1984",
            "1984",
            "George Orwell",
            "George Orwell",
            "1984.m4b",
            Some("Audiobooks"),
            &[],
            None,
            None,
            None,
            1,
        );
        assert_eq!(book_1984.title, "1984");
        assert_eq!(book_1984.series_index, None);
        assert_eq!(book_1984.series, None);

        let star_wars = clean_audiobook_metadata(
            "Star Wars: Heir to the Empire",
            "Thrawn Trilogy",
            "Timothy Zahn",
            "Timothy Zahn",
            "Star Wars: Heir to the Empire.m4b",
            Some("Audiobooks"),
            &[],
            None,
            None,
            None,
            1,
        );
        assert_eq!(star_wars.title, "Star Wars: Heir to the Empire");
        assert_eq!(star_wars.series_index, None);
    }

    #[test]
    fn reconcile_folder_series_backfills_missed_siblings_and_preserves_guards() {
        // Two tag-/chapter-detected .m4a audiobooks inside a Music folder were initially
        // parsed with sibling_audiobook_count = 0, leaving series = None.
        let parent = Some("Dungeon Crawler Carl A LitRPGG...");
        let m1 = clean_audiobook_metadata(
            "Dungeon Crawler Carl",
            "Unknown Album",
            "Matt Dinniman",
            "Matt Dinniman",
            "Dungeon Crawler Carl.m4a",
            parent,
            &[],
            None,
            None,
            None,
            0,
        );
        let m2 = clean_audiobook_metadata(
            "Carl's Doomsday Scenario",
            "Unknown Album",
            "Matt Dinniman",
            "Matt Dinniman",
            "Carl's Doomsday Scenario.m4a",
            parent,
            &[],
            None,
            None,
            None,
            0,
        );
        assert_eq!(m1.series, None);
        assert_eq!(m2.series, None);

        // Standalone book folder (1 audiobook) and author folder (2 books by Andy Weir)
        // must remain series = None even after reconciliation.
        let standalone = clean_audiobook_metadata(
            "Project Hail Mary",
            "Project Hail Mary",
            "Andy Weir",
            "Andy Weir",
            "Project Hail Mary.m4a",
            Some("Project Hail Mary"),
            &[],
            None,
            None,
            None,
            0,
        );
        let author_a = clean_audiobook_metadata(
            "The Martian",
            "The Martian",
            "Andy Weir",
            "Andy Weir",
            "The Martian.m4a",
            Some("Andy Weir"),
            &[],
            None,
            None,
            None,
            0,
        );
        let author_b = clean_audiobook_metadata(
            "Project Hail Mary",
            "Project Hail Mary",
            "Andy Weir",
            "Andy Weir",
            "Project Hail Mary.m4a",
            Some("Andy Weir"),
            &[],
            None,
            None,
            None,
            0,
        );

        let mut tracks = vec![
            make_track_input("Dungeon Crawler Carl.m4a", parent, &m1),
            make_track_input("Carl's Doomsday Scenario.m4a", parent, &m2),
            {
                let mut t = make_track_input("Project Hail Mary.m4a", Some("Project Hail Mary"), &standalone);
                t.artist = "Andy Weir".to_string();
                t.album_artist = "Andy Weir".to_string();
                t
            },
            {
                let mut t = make_track_input("The Martian.m4a", Some("Andy Weir"), &author_a);
                t.artist = "Andy Weir, R.C. Bray".to_string();
                t.album_artist = "Andy Weir".to_string();
                t
            },
            {
                let mut t = make_track_input("Project Hail Mary.m4a", Some("Andy Weir"), &author_b);
                t.artist = "Andy Weir".to_string();
                t.album_artist = "Andy Weir".to_string();
                t
            },
        ];

        reconcile_folder_series(&mut tracks);

        assert_eq!(tracks[0].series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(tracks[1].series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(tracks[2].series, None);
        assert_eq!(tracks[3].series, None);
        assert_eq!(tracks[4].series, None);
    }

    #[test]
    fn inline_series_handles_trailing_asin_or_tagline_after_book_n() {
        let chapters = vec![NewChapterInput {
            index: 0,
            title: "Opening Credits".to_string(),
            start_ms: 0,
            end_ms: 15_000,
        }];

        let m_asin = clean_audiobook_metadata(
            "Opening Credits",
            "Unknown Album",
            "Matt Dinniman",
            "Matt Dinniman",
            "This Inevitable Ruin: Dungeon Crawler Carl, Book 7 [B0DJ2P6R9G].m4b",
            Some("Dungeon Crawler Carl A LitRPGG..."),
            &chapters,
            None,
            None,
            None,
            6,
        );
        assert_eq!(m_asin.title, "This Inevitable Ruin");
        assert_eq!(m_asin.series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(m_asin.series_index, Some(7.0));

        let m_tag = clean_audiobook_metadata(
            "Opening Credits",
            "Unknown Album",
            "Matt Dinniman",
            "Matt Dinniman",
            "This Inevitable Ruin: Dungeon Crawler Carl, Book 7 - A LitRPG Adventure.m4b",
            Some("Dungeon Crawler Carl A LitRPGG..."),
            &chapters,
            None,
            None,
            None,
            6,
        );
        assert_eq!(m_tag.title, "This Inevitable Ruin");
        assert_eq!(m_tag.series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(m_tag.series_index, Some(7.0));
    }

    #[test]
    fn reconcile_folder_series_normalizes_title_colon_series_suffix() {
        let mut tracks = vec![
            make_track_input(
                "1 Dungeon Crawler Carl.m4b",
                Some("DCC"),
                &CleanedBookMeta {
                    title: "Dungeon Crawler Carl".to_string(),
                    subtitle: None,
                    series: Some("Dungeon Crawler Carl".to_string()),
                    series_index: Some(1.0),
                },
            ),
            make_track_input(
                "This Inevitable Ruin.m4b",
                Some("DCC"),
                &CleanedBookMeta {
                    title: "This Inevitable Ruin".to_string(),
                    subtitle: None,
                    series: Some("This Inevitable Ruin: Dungeon Crawler Carl".to_string()),
                    series_index: Some(7.0),
                },
            ),
        ];

        reconcile_folder_series(&mut tracks);
        assert_eq!(tracks[0].series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(tracks[1].series.as_deref(), Some("Dungeon Crawler Carl"));
    }

    #[test]
    fn real_device_dcc_folder_with_unicode_colon_and_trailing_asin() {
        let parent = Some("Dungeon Crawler Carl A LitRPGGamelit Adventure");
        let files = [
            "1 Dungeon Crawler Carl.m4b.mp4",
            "2 Carl's Doomsday Scenario.m4b.mp4",
            "3 The Dungeon Anarchist's Cookbook.m4b.mp4",
            "4 The Gate of the Feral Gods.m4b.mp4",
            "5 The Butcher's Masquerade.m4a",
            "6 The Eye of the Bedlam Bride.m4b.mp4",
            "This Inevitable Ruin\u{A789} Dungeon Crawler Carl, Book 7 -B0DK282SYV-.m4b.mp4",
        ];
        let chapters = vec![NewChapterInput {
            index: 0,
            title: "Opening Credits".to_string(),
            start_ms: 0,
            end_ms: 15_000,
        }];

        let mut tracks: Vec<NewTrackInput> = files
            .iter()
            .map(|file_name| {
                let meta = clean_audiobook_metadata(
                    "Opening Credits",
                    "Dungeon Crawler Carl",
                    "Matt Dinniman",
                    "Matt Dinniman",
                    file_name,
                    parent,
                    &chapters,
                    None,
                    None,
                    None,
                    6,
                );
                make_track_input(file_name, parent, &meta)
            })
            .collect();

        reconcile_folder_series(&mut tracks);

        for (i, t) in tracks.iter().enumerate() {
            assert_eq!(
                t.series.as_deref(),
                Some("Dungeon Crawler Carl"),
                "file {} had wrong series",
                files[i]
            );
            assert_eq!(
                t.series_index,
                Some((i + 1) as f64),
                "file {} had wrong index",
                files[i]
            );
        }
        assert_eq!(tracks[6].title, "This Inevitable Ruin");
    }

    #[test]
    fn extract_inline_series_preserves_title_after_book_colon() {
        let m = extract_inline_series("Star Wars: Thrawn, Book 1: Heir to the Empire")
            .expect("expected inline series match");
        assert_eq!(m.series.as_deref(), Some("Star Wars: Thrawn"));
        assert_eq!(m.series_index, Some(1.0));
        assert_eq!(m.title_remainder.as_deref(), Some("Heir to the Empire"));

        let m2 = extract_inline_series("The Horus Heresy: Siege of Terra, Book 1: The Solar War")
            .expect("expected inline series match");
        assert_eq!(m2.series.as_deref(), Some("The Horus Heresy: Siege of Terra"));
        assert_eq!(m2.series_index, Some(1.0));
        assert_eq!(m2.title_remainder.as_deref(), Some("The Solar War"));

        let m3 = extract_inline_series(
            "This Inevitable Ruin\u{A789} Dungeon Crawler Carl, Book 7 -B0DK282SYV-",
        )
        .expect("expected inline series match");
        assert_eq!(m3.series.as_deref(), Some("Dungeon Crawler Carl"));
        assert_eq!(m3.series_index, Some(7.0));
        assert_eq!(m3.title_remainder.as_deref(), Some("This Inevitable Ruin"));
    }
}
