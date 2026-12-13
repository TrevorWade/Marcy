use std::fs::File;
use std::io::{BufWriter, Cursor};
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::ImageReader;
use sha2::{Digest, Sha256};

pub struct ArtCache {
    root: PathBuf,
}

impl ArtCache {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&root)
            .map_err(|e| format!("Failed to create artwork cache directory: {e}"))?;
        Ok(Self { root })
    }

    pub fn store_artwork(&self, raw_bytes: &[u8]) -> Option<String> {
        if raw_bytes.is_empty() {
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
            if let Ok(reader) = ImageReader::new(Cursor::new(raw_bytes)).with_guessed_format() {
                if let Ok((w, h)) = reader.into_dimensions() {
                    if w > 0 && h > 0 && w <= 512 && h <= 512 {
                        let tmp_dest = self.root.join(format!("{hash}.tmp"));
                        if std::fs::write(&tmp_dest, raw_bytes).is_ok() {
                            let _ = std::fs::rename(&tmp_dest, &dest);
                            if dest.exists() {
                                return Some(hash);
                            }
                        }
                        let _ = std::fs::remove_file(&tmp_dest);
                    }
                }
            }
        }

        let img = image::load_from_memory(raw_bytes).ok()?;
        let resized = if img.width() > 512 || img.height() > 512 {
            img.resize(512, 512, FilterType::Triangle)
        } else {
            img
        };
        let rgb = resized.to_rgb8();

        let tmp_dest = self.root.join(format!("{hash}.tmp"));
        {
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

    pub fn resolve_path(&self, hash: &str) -> Option<PathBuf> {
        let clean = hash.trim_end_matches(".jpg");
        if clean.is_empty() || clean.len() > 64 || !clean.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let path = self.root.join(format!("{clean}.jpg"));
        path.exists().then_some(path)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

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
}
