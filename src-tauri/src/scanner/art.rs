//! Content-addressed artwork thumbnail cache for embedded audio covers and
//! Spotify playlist thumbnails.
//!
//! ## Role in Marcy
//! - Called by [`crate::scanner`] during library scans to persist embedded cover art
//!   and by [`crate::importer`] to persist downloaded Spotify playlist thumbnails.
//! - Resolved by the `marcy-art://` custom protocol handler (via [`ArtCache::resolve_path`])
//!   to serve cached JPEG thumbnails to the webview.
//!
//! ## Security & storage invariants
//! - Raw input is capped at [`MAX_ARTWORK_INPUT_BYTES`] (20 MiB).
//! - Image decoding applies [`image::Limits`] capping dimensions at
//!   [`MAX_ARTWORK_DIMENSION`] (8192x8192) and decode allocations at
//!   [`MAX_ARTWORK_DECODE_ALLOC_BYTES`] (128 MiB) to block decompression bombs.
//! - Files are keyed by the first 16 bytes (32 lowercase hex chars) of the raw
//!   input's SHA-256 digest and stored as `{hash}.jpg`.
//! - Writes go to a process- and sequence-unique `.tmp` file before atomic rename
//!   so concurrent scan workers never expose partial JPEGs.
//! - [`ArtCache::resolve_path`] enforces hex-only hashes (`<= 64` chars) to block
//!   path traversal.

use std::fs::File;
use std::io::{BufWriter, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageReader, Limits};
use sha2::{Digest, Sha256};

/// Maximum accepted raw artwork payload size (20 MiB).
const MAX_ARTWORK_INPUT_BYTES: usize = 20 * 1024 * 1024;
/// Maximum allowed image width or height (in pixels) before decoding.
const MAX_ARTWORK_DIMENSION: u32 = 8192;
/// Maximum memory allocation (128 MiB) permitted inside the `image` decoder.
const MAX_ARTWORK_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

/// Builds defensive [`Limits`] applied before reading dimensions or decoding pixels.
fn artwork_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_ARTWORK_DIMENSION);
    limits.max_image_height = Some(MAX_ARTWORK_DIMENSION);
    limits.max_alloc = Some(MAX_ARTWORK_DECODE_ALLOC_BYTES);
    limits
}

/// Manages a flat directory of content-addressed `{hash}.jpg` artwork thumbnails.
pub struct ArtCache {
    root: PathBuf,
}

/// Monotonic counter paired with `std::process::id()` to make temp filenames unique
/// across threads and overlapping writers for the same content hash.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl ArtCache {
    /// Opens or creates the artwork cache directory at `root`.
    pub fn new(root: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&root)
            .map_err(|e| format!("Failed to create artwork cache directory: {e}"))?;
        Ok(Self { root })
    }

    /// Generates a unique temporary sibling path in `self.root` so atomic rename
    /// stays on the same filesystem.
    fn unique_tmp_path(&self, hash: &str) -> PathBuf {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        self.root.join(format!("{hash}.{pid}.{seq}.tmp"))
    }

    /// Validates, optionally resizes/re-encodes, and stores artwork bytes, returning
    /// the 32-character hex cache key on success or `None` if rejected/corrupt.
    ///
    /// Deduplication & storage path:
    /// 1. Rejects empty inputs or inputs larger than [`MAX_ARTWORK_INPUT_BYTES`].
    /// 2. Computes SHA-256 over `raw_bytes` and takes the first 16 bytes (32 hex chars).
    ///    If `{hash}.jpg` already exists, returns immediately without decoding.
    /// 3. **Compact JPEG fast-path**: JPEGs `<= 250_000` bytes (magic `FF D8 FF`) whose
    ///    header dimensions fit in `1..=512 x 1..=512` are written verbatim without
    ///    full pixel decode/re-encode.
    /// 4. **Decode & normalize path**: other valid images are decoded under
    ///    [`artwork_limits()`], resized with `FilterType::Triangle` to fit within
    ///    `512x512` if larger, converted to RGB8, and JPEG-encoded at quality 85.
    ///
    /// Concurrent writers race safely on rename; if rename fails because another
    /// worker finished writing `dest`, the temp file is cleaned up and `dest` is used.
    pub fn store_artwork(&self, raw_bytes: &[u8]) -> Option<String> {
        if raw_bytes.is_empty() || raw_bytes.len() > MAX_ARTWORK_INPUT_BYTES {
            return None;
        }
        let mut hasher = Sha256::new();
        hasher.update(raw_bytes);
        let digest = hasher.finalize();
        let hash = hex_encode(&digest[..16]);
        let dest = self.root.join(format!("{hash}.jpg"));

        if dest.exists() {
            return Some(hash);
        }

        // Fast-path: already-compact JPEG artwork within 512x512 doesn't need full pixel decode/re-encode
        if raw_bytes.len() <= 250_000 && raw_bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            if let Ok(mut reader) = ImageReader::new(Cursor::new(raw_bytes)).with_guessed_format() {
                reader.limits(artwork_limits());
                if let Ok((w, h)) = reader.into_dimensions() {
                    if w > 0 && h > 0 && w <= 512 && h <= 512 {
                        let tmp_dest = self.unique_tmp_path(&hash);
                        if std::fs::write(&tmp_dest, raw_bytes).is_ok() {
                            if std::fs::rename(&tmp_dest, &dest).is_ok() {
                                return Some(hash);
                            }
                            let _ = std::fs::remove_file(&tmp_dest);
                            if dest.exists() {
                                return Some(hash);
                            }
                        } else {
                            let _ = std::fs::remove_file(&tmp_dest);
                        }
                    }
                }
            }
        }

        let mut reader = ImageReader::new(Cursor::new(raw_bytes))
            .with_guessed_format()
            .ok()?;
        reader.limits(artwork_limits());
        let img = reader.decode().ok()?;
        let resized = if img.width() > 512 || img.height() > 512 {
            img.resize(512, 512, FilterType::Triangle)
        } else {
            img
        };
        let rgb = resized.to_rgb8();

        let tmp_dest = self.unique_tmp_path(&hash);
        {
            // Scope BufWriter/File so handles flush and close before rename (required on Windows).
            let file = File::create(&tmp_dest).ok()?;
            let mut writer = BufWriter::new(file);
            let mut encoder = JpegEncoder::new_with_quality(&mut writer, 85);
            encoder
                .encode(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .ok()?;
        }
        let _ = std::fs::rename(&tmp_dest, &dest);
        if dest.exists() {
            Some(hash)
        } else {
            let _ = std::fs::remove_file(&tmp_dest);
            None
        }
    }

    /// Resolves a cache key (with or without trailing `.jpg`) to an existing file path.
    ///
    /// Strictly allows 1..=64 ASCII hex characters to prevent directory traversal
    /// from custom-protocol requests.
    pub fn resolve_path(&self, hash: &str) -> Option<PathBuf> {
        let clean = hash.trim_end_matches(".jpg");
        if clean.is_empty() || clean.len() > 64 || !clean.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let path = self.root.join(format!("{clean}.jpg"));
        path.exists().then_some(path)
    }

    /// Returns the filesystem root directory holding cached `{hash}.jpg` files.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Encodes raw bytes as lowercase hexadecimal.
fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;
    use tempfile::tempdir;

    #[test]
    fn stores_compact_jpeg_via_fast_path_and_resizes_large_images() {
        let dir = tempdir().unwrap();
        let cache = ArtCache::new(dir.path().to_path_buf()).unwrap();

        let small = RgbImage::from_fn(64, 64, |x, y| image::Rgb([(x * 3) as u8, (y * 3) as u8, 40]));
        let mut small_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut small_bytes, 85)
            .encode(small.as_raw(), 64, 64, image::ExtendedColorType::Rgb8)
            .unwrap();

        let small_hash = cache.store_artwork(&small_bytes).unwrap();
        let small_path = cache.resolve_path(&small_hash).unwrap();
        assert_eq!(std::fs::read(small_path).unwrap(), small_bytes);

        let large = RgbImage::from_fn(700, 600, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 120])
        });
        let mut large_bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut large_bytes, 85)
            .encode(large.as_raw(), 700, 600, image::ExtendedColorType::Rgb8)
            .unwrap();

        let large_hash = cache.store_artwork(&large_bytes).unwrap();
        let large_path = cache.resolve_path(&large_hash).unwrap();
        let (w, h) = ImageReader::open(large_path)
            .unwrap()
            .into_dimensions()
            .unwrap();
        assert!(w <= 512 && h <= 512);
    }

    #[test]
    fn rejects_oversized_raw_artwork_input() {
        let dir = tempdir().unwrap();
        let cache = ArtCache::new(dir.path().to_path_buf()).unwrap();
        let oversized = vec![0u8; MAX_ARTWORK_INPUT_BYTES + 1];
        assert!(cache.store_artwork(&oversized).is_none());
    }

    #[test]
    fn rejects_decompression_bomb_dimensions() {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc: u32 = 0xFFFF_FFFF;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }

        let dir = tempdir().unwrap();
        let cache = ArtCache::new(dir.path().to_path_buf()).unwrap();
        // Minimal valid-CRC PNG header claiming 10000x10000 RGBA (exceeds MAX_ARTWORK_DIMENSION = 8192)
        let mut ihdr = Vec::with_capacity(17);
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&10_000u32.to_be_bytes());
        ihdr.extend_from_slice(&10_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = Vec::new();
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&crc32(b"IEND").to_be_bytes());

        let mut reader = ImageReader::new(Cursor::new(&png))
            .with_guessed_format()
            .unwrap();
        reader.limits(artwork_limits());
        assert!(matches!(
            reader.decode(),
            Err(image::ImageError::Limits(_))
        ));
        assert!(cache.store_artwork(&png).is_none());
    }
}
