//! Parser for standard and enhanced LRC synchronized lyrics files.
//!
//! ## Role in Marcy
//! Called by [`crate::lyrics`] to convert raw `.lrc` sidecar text, embedded tag
//! lyrics, and LRCLIB `syncedLyrics` payloads into sorted [`LyricLine`] entries
//! plus a stripped plain-text fallback for display and caching.
//!
//! ## Key invariants
//! - `[offset:N]` uses the standard LRC sign convention: positive values shift
//!   lyrics earlier (`raw_ms - offset_ms`), negative values delay them.
//! - Timestamps are bounded to [`MAX_LRC_TIMESTAMP_MS`] (24 hours) and computed
//!   with checked/saturating arithmetic so malformed tags never overflow or panic.
//! - Leading UTF-8 BOM (`\u{FEFF}`) and CRLF line endings are stripped safely.

use serde::{Deserialize, Serialize};

/// Upper bound (24 hours in milliseconds) accepted for any parsed LRC timestamp.
/// Guards downstream UI seeking/sorting math against absurdly large values.
const MAX_LRC_TIMESTAMP_MS: u64 = 24 * 60 * 60 * 1_000;

/// Single timestamped lyric cue returned to the frontend lyrics view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// Adjusted cue position in milliseconds (`>= 0`, after `[offset:]` is applied).
    pub time_ms: u64,
    /// Display text with leading timestamps and inline enhanced `<mm:ss.xx>` tags stripped.
    pub text: String,
}

/// Complete result of parsing a raw LRC document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedLrc {
    /// Timestamped cues sorted in ascending [`LyricLine::time_ms`] order.
    pub lines: Vec<LyricLine>,
    /// Raw `[offset:]` value in milliseconds (positive = earlier, negative = later).
    pub offset_ms: i64,
    /// Non-empty lyric lines joined by `\n`, excluding metadata-only tag lines.
    pub plain_text: String,
}

/// Parses standard LRC, multi-timestamp chorus lines, and enhanced word-level LRC.
///
/// Behavior:
/// - Strips a leading UTF-8 BOM and trailing `\r` characters.
/// - Parses leading `[...]` tags per line as timestamps or recognized metadata
///   (`ar`, `ti`, `al`, `au`, `by`, `length`, `re`, `ve`, `tool`, `offset`).
/// - Expands multi-timestamp lines (e.g. `[00:12.00][01:05.500]Chorus`) into one
///   [`LyricLine`] per timestamp, while appending the lyric text only once to
///   `plain_text`.
/// - Strips inline enhanced timing tags (`<mm:ss.xx>`) while preserving literal
///   `<` text such as `<3`.
/// - Applies `[offset:]` globally after scanning all lines (so an `[offset:]`
///   tag anywhere in the file affects every cue), clamps negative adjusted times
///   to `0`, and sorts cues by `time_ms`.
pub fn parse_lrc(raw: &str) -> ParsedLrc {
    let cleaned = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let mut offset_ms: i64 = 0;
    let mut raw_lines: Vec<(u64, String)> = Vec::new();
    let mut plain_parts: Vec<String> = Vec::new();

    for line in cleaned.lines() {
        let mut rest = line.trim_end_matches('\r').trim_start();
        if rest.is_empty() {
            continue;
        }

        let mut timestamps: Vec<u64> = Vec::new();
        let mut consumed_metadata = false;

        // Consume all consecutive leading `[...]` tags (multiple timestamps or metadata headers).
        // Stop at the first malformed or unrecognized bracket so literal bracketed lyrics pass through.
        while rest.starts_with('[') {
            let Some(close_idx) = rest.find(']') else {
                break;
            };
            let tag = rest[1..close_idx].trim();
            if let Some(ms) = parse_timestamp_ms(tag) {
                timestamps.push(ms);
                rest = rest[close_idx + 1..].trim_start();
            } else if let Some((key, val)) = tag.split_once(':') {
                let k = key.trim().to_ascii_lowercase();
                if matches!(
                    k.as_str(),
                    "ar" | "ti" | "al" | "au" | "by" | "length" | "re" | "ve" | "tool" | "offset"
                ) {
                    if k == "offset" {
                        if let Ok(parsed) = val.trim().parse::<i64>() {
                            offset_ms = parsed;
                        }
                    }
                    consumed_metadata = true;
                    rest = rest[close_idx + 1..].trim_start();
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        let text = strip_enhanced_tags(rest).trim().to_string();

        if !timestamps.is_empty() {
            if !text.is_empty() {
                // Record text once in plain_text even when expanded across multiple timestamps.
                plain_parts.push(text.clone());
            }
            for raw_ms in timestamps {
                raw_lines.push((raw_ms, text.clone()));
            }
        } else if !consumed_metadata && !text.is_empty() {
            // Keep untimed non-metadata lines so mixed/plain lyric bodies aren't dropped.
            plain_parts.push(text);
        }
    }

    let mut lines: Vec<LyricLine> = raw_lines
        .into_iter()
        .map(|(raw_ms, text)| {
            // Standard LRC sign convention: positive offset shifts lyrics earlier (subtract),
            // negative offset delays them (add). Saturating arithmetic guards against i64::MIN/MAX.
            let raw_i64 = i64::try_from(raw_ms).unwrap_or(i64::MAX);
            let adjusted = raw_i64.saturating_sub(offset_ms).max(0) as u64;
            LyricLine {
                time_ms: adjusted,
                text,
            }
        })
        .collect();

    lines.sort_by_key(|l| l.time_ms);

    ParsedLrc {
        lines,
        offset_ms,
        plain_text: plain_parts.join("\n"),
    }
}

/// Parses an LRC timestamp body (without surrounding `[]` or `<>`) into milliseconds.
///
/// Supported forms:
/// - 2-part: `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx`
/// - 3-part with decimal: `hh:mm:ss.xx`
/// - 3-part without decimal: `mm:ss:xx` (legacy colon-separated fraction)
///
/// Returns `None` on invalid digits, arithmetic overflow, or values above
/// [`MAX_LRC_TIMESTAMP_MS`].
fn parse_timestamp_ms(tag: &str) -> Option<u64> {
    let trimmed = tag.trim();
    let parts: Vec<&str> = trimmed.split(':').collect();
    let ms = match parts.len() {
        // [mm:ss], [mm:ss.xx], [mm:ss.xxx]
        2 => {
            let mins: u64 = parts[0].trim().parse().ok()?;
            let (secs, frac_ms) = parse_seconds_and_fraction(parts[1].trim())?;
            mins.checked_mul(60_000)?
                .checked_add(secs.checked_mul(1_000)?)?
                .checked_add(frac_ms)?
        }
        // [hh:mm:ss.xx] or [mm:ss:xx]
        3 => {
            let a: u64 = parts[0].trim().parse().ok()?;
            let b: u64 = parts[1].trim().parse().ok()?;
            if parts[2].contains('.') {
                let (secs, frac_ms) = parse_seconds_and_fraction(parts[2].trim())?;
                a.checked_mul(3_600_000)?
                    .checked_add(b.checked_mul(60_000)?)?
                    .checked_add(secs.checked_mul(1_000)?)?
                    .checked_add(frac_ms)?
            } else {
                let frac_ms = parse_fraction_digits(parts[2].trim())?;
                a.checked_mul(60_000)?
                    .checked_add(b.checked_mul(1_000)?)?
                    .checked_add(frac_ms)?
            }
        }
        _ => return None,
    };
    (ms <= MAX_LRC_TIMESTAMP_MS).then_some(ms)
}

/// Splits `ss` or `ss.frac` into `(whole_seconds, fraction_ms)`.
fn parse_seconds_and_fraction(raw: &str) -> Option<(u64, u64)> {
    if let Some((s_str, frac_str)) = raw.split_once('.') {
        let secs: u64 = s_str.parse().ok()?;
        let frac_ms = parse_fraction_digits(frac_str)?;
        Some((secs, frac_ms))
    } else {
        let secs: u64 = raw.parse().ok()?;
        Some((secs, 0))
    }
}

/// Converts 1-, 2-, or 3+-digit decimal fractions into milliseconds clamped to `0..=999`.
///
/// Note: only the first 3 ASCII digits are parsed (`"5"` -> 500 ms, `"50"` -> 500 ms,
/// `"500"` -> 500 ms), though every character in `frac` must be an ASCII digit.
fn parse_fraction_digits(frac: &str) -> Option<u64> {
    if frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let val: u64 = frac.chars().take(3).collect::<String>().parse().ok()?;
    let ms = match frac.len() {
        1 => val * 100,
        2 => val * 10,
        _ => val,
    };
    Some(ms.min(999))
}

/// Removes inline enhanced-LRC word timing tags (`<mm:ss.xx>`) while leaving
/// non-timestamp angle brackets (such as `<3` or `<chorus>`) intact.
fn strip_enhanced_tags(input: &str) -> String {
    if !input.contains('<') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('>') {
            let inside = &after[..end];
            if parse_timestamp_ms(inside).is_some() {
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('<');
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_multi_timestamp_and_offset_lrc() {
        let sample = "\u{FEFF}[ar:Marceline]\r\n[ti:Everything Stays]\r\n[offset:500]\r\n[00:12.00][01:05.500]<00:12.10>Let's go in the garden\r\n[00:15.5]You'll find something waiting\r\n[broken_bracket line without close\r\nJust plain text <3\r\n[00:10.00]Intro line";
        let parsed = parse_lrc(sample);

        assert_eq!(parsed.offset_ms, 500);
        // Sorted by adjusted timestamp:
        // 10_000 - 500 = 9_500
        // 12_000 - 500 = 11_500
        // 15_500 - 500 = 15_000
        // 65_500 - 500 = 65_000
        assert_eq!(parsed.lines.len(), 4);
        assert_eq!(parsed.lines[0].time_ms, 9_500);
        assert_eq!(parsed.lines[0].text, "Intro line");
        assert_eq!(parsed.lines[1].time_ms, 11_500);
        assert_eq!(parsed.lines[1].text, "Let's go in the garden");
        assert_eq!(parsed.lines[2].time_ms, 15_000);
        assert_eq!(parsed.lines[2].text, "You'll find something waiting");
        assert_eq!(parsed.lines[3].time_ms, 65_000);
        assert_eq!(parsed.lines[3].text, "Let's go in the garden");
        assert!(parsed.plain_text.contains("Just plain text <3"));
    }

    #[test]
    fn negative_offset_delays_timestamps() {
        let parsed = parse_lrc("[offset:-300]\n[00:01.00]Line 1");
        assert_eq!(parsed.lines[0].time_ms, 1_300);
    }

    #[test]
    fn handles_extreme_timestamps_and_offsets_without_panicking() {
        let sample = "\
[99999999999999999:00.00]Overflow two-part
[99999999999:99:99.999]Overflow three-part
[offset:-9223372036854775808]
[00:05.00]Valid with min offset";
        let parsed_min = parse_lrc(sample);
        assert_eq!(parsed_min.lines.len(), 1);
        assert_eq!(parsed_min.lines[0].text, "Valid with min offset");
        assert_eq!(parsed_min.lines[0].time_ms, i64::MAX as u64);

        let parsed_max = parse_lrc("[offset:9223372036854775807]\n[00:05.00]Valid with max offset");
        assert_eq!(parsed_max.lines.len(), 1);
        assert_eq!(parsed_max.lines[0].text, "Valid with max offset");
        assert_eq!(parsed_max.lines[0].time_ms, 0);
    }
}
