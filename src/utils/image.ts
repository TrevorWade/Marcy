/**
 * @file image.ts
 * Browser-side image preprocessing for user-selected folder and playlist cover artwork.
 *
 * Consumers: UI cover upload controls pass the returned byte array directly to
 * `setFolderCustomArt` / `setUserPlaylistCustomArt` (`src/api/library.ts`), which expect
 * Tauri-serialized `number[]` JPEG bytes.
 */

/**
 * Center-crops `file` to a square and re-encodes it as a `size x size` JPEG (quality `0.9`),
 * returning raw bytes as `number[]` for Tauri IPC serialization.
 *
 * Fallback & cleanup:
 * - If decoding, canvas creation, or JPEG encoding fails, falls back to returning the original
 *   unmodified file bytes so the backend can attempt handling/validation.
 * - Always revokes the temporary object URL in `finally` to prevent blob memory leaks.
 */
export async function prepareSquareCoverJpeg(
  file: File,
  size = 512
): Promise<number[]> {
  const objectUrl = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error("Failed to decode selected image"));
      el.src = objectUrl;
    });

    const w = img.naturalWidth || img.width;
    const h = img.naturalHeight || img.height;
    if (w <= 0 || h <= 0) {
      throw new Error("Selected image has invalid dimensions");
    }

    // Center-crop rectangle covering the largest square inside the source image.
    const side = Math.min(w, h);
    const sx = Math.floor((w - side) / 2);
    const sy = Math.floor((h - side) / 2);

    const canvas = document.createElement("canvas");
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      throw new Error("Canvas context unavailable");
    }

    ctx.drawImage(img, sx, sy, side, side, 0, 0, size, size);
    const blob = await new Promise<Blob | null>((resolve) =>
      canvas.toBlob(resolve, "image/jpeg", 0.9)
    );
    if (!blob) {
      throw new Error("Failed to encode JPEG cover");
    }
    const buf = await blob.arrayBuffer();
    return Array.from(new Uint8Array(buf));
  } catch {
    // Fall back to raw uploaded bytes if browser canvas decode/encode is unavailable.
    const buf = await file.arrayBuffer();
    return Array.from(new Uint8Array(buf));
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
}
