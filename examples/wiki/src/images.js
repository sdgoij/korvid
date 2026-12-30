// Native image resizing through @napi-rs/image. Articles store their images in
// the original downloaded format; the article view asks for a resized WebP
// variant, which is computed on first use and cached in SQLite.

import { ResizeFit, ResizeFilterType, Transformer } from "@napi-rs/image";

export const MAX_IMAGE_DIMENSION = 640;
export const IMAGE_QUALITY = 80;
export const DISPLAY_VARIANT = "webp:" + MAX_IMAGE_DIMENSION + "x" + IMAGE_QUALITY;

export async function resizeImage(bytes, options = undefined) {
  const settings = options !== null && options !== undefined ? options : {};
  const maxDimension = settings.maxDimension === undefined ? MAX_IMAGE_DIMENSION : Number(settings.maxDimension);
  const quality = settings.quality === undefined ? IMAGE_QUALITY : Number(settings.quality);
  const resized = await new Transformer(bytes)
    .resize({
      width: maxDimension,
      height: maxDimension,
      fit: ResizeFit.Inside,
      filter: ResizeFilterType.Lanczos3,
    })
    .webp(quality);
  return {
    bytes: new Uint8Array(resized),
    mime: "image/webp",
  };
}

// Return the display variant for an article image, reusing a cached SQLite
// variant when present and falling back to the stored original when the native
// resize fails.
export async function displayImage(store, image, options = undefined) {
  const settings = options !== null && options !== undefined ? options : {};
  const maxDimension = settings.maxDimension === undefined ? MAX_IMAGE_DIMENSION : Number(settings.maxDimension);
  const quality = settings.quality === undefined ? IMAGE_QUALITY : Number(settings.quality);
  const variant = (settings.variant === undefined ? "webp" : String(settings.variant)) + ":" + maxDimension + "x" + quality;
  if (typeof store.getImageVariant === "function" && image.id !== undefined) {
    try {
      const cached = store.getImageVariant(image.id, variant);
      if (cached !== null && cached !== undefined && cached.bytes.length > 0) {
        return { bytes: cached.bytes, mime: cached.mime || "image/webp", cached: true };
      }
    } catch (error) {
      // A cache read failure should not prevent showing the image.
    }
  }
  const transform = typeof settings.transform === "function" ? settings.transform : resizeImage;
  let resized;
  try {
    resized = await transform(image.bytes, {
      maxDimension: maxDimension,
      quality: quality,
    });
  } catch (error) {
    return { bytes: image.bytes, mime: image.mime || "", cached: false };
  }
  if (typeof store.putImageVariant === "function" && image.id !== undefined) {
    try {
      store.putImageVariant(image.id, variant, resized.mime, resized.bytes);
    } catch (error) {
      // Caching is best-effort; the resized image is still returned.
    }
  }
  return { bytes: resized.bytes, mime: resized.mime, cached: false };
}
