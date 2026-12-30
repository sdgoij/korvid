// Native image resizing through @napi-rs/image. Wikipedia images are often
// much larger than the article view needs, so ingestion normalizes them to
// WebP while storing the result in SQLite.

import { ResizeFit, ResizeFilterType, Transformer } from "@napi-rs/image";

export const MAX_IMAGE_DIMENSION = 640;
export const IMAGE_QUALITY = 80;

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
