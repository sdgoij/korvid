import { Buffer } from "node:buffer";
import { expect, test } from "korvid/test";
import { store } from "../src/db.js";
import { DISPLAY_VARIANT, displayImage, resizeImage } from "../src/images.js";
import { titleKey } from "../src/markdown.js";

// 1x1 transparent PNG.
const PIXEL_PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

test("the @napi-rs/image adapter resizes and transcodes to WebP", async () => {
  const source = new Uint8Array(Buffer.from(PIXEL_PNG, "base64"));
  const result = await resizeImage(source, { maxDimension: 32, quality: 70 });
  expect(result.mime).toBe("image/webp");
  expect(result.bytes instanceof Uint8Array).toBe(true);
  expect(result.bytes.length > 12).toBe(true);
  expect(result.bytes[0]).toBe(0x52); // R
  expect(result.bytes[1]).toBe(0x49); // I
  expect(result.bytes[2]).toBe(0x46); // F
  expect(result.bytes[3]).toBe(0x46); // F
  expect(result.bytes[8]).toBe(0x57); // W
  expect(result.bytes[9]).toBe(0x45); // E
  expect(result.bytes[10]).toBe(0x42); // B
  expect(result.bytes[11]).toBe(0x50); // P
});

test("article images keep the original format and cache resized variants", async () => {
  store.open(":memory:");
  const suffix = String(Date.now());
  const title = "Image Cache " + suffix;
  const key = titleKey(title);
  const source = new Uint8Array(Buffer.from(PIXEL_PNG, "base64"));
  store.ingestArticle({
    title: title,
    titleKey: key,
    url: "https://en.wikipedia.org/wiki/Pixel",
    summary: "A single pixel image.",
    markdown: "# " + title,
    images: [
      {
        url: "https://upload.wikimedia.org/wikipedia/commons/pixel.png",
        alt: "Pixel",
        mime: "image/png",
        dataBase64: Buffer.from(source).toString("base64"),
      },
    ],
  });

  const article = store.getArticle(key);
  expect(article.images.length).toBe(1);
  expect(article.images[0].id).not.toBeUndefined();
  expect(article.images[0].mime).toBe("image/png");
  expect(article.images[0].bytes.length).toBe(source.length);
  expect(store.getImageVariant(article.images[0].id, DISPLAY_VARIANT)).toBeNull();

  const webp = new Uint8Array([0x52, 0x49, 0x46, 0x46, 1, 2, 3, 4, 0x57, 0x45, 0x42, 0x50]);
  const transform = async (bytes) => ({ bytes: webp, mime: "image/webp" });

  const first = await displayImage(store, article.images[0], { transform });
  expect(first.cached).toBe(false);
  expect(first.mime).toBe("image/webp");
  expect(first.bytes[0]).toBe(0x52); // R

  const cached = store.getImageVariant(article.images[0].id, DISPLAY_VARIANT);
  expect(cached).not.toBeNull();
  expect(cached.mime).toBe("image/webp");
  expect(cached.bytes.length).toBe(webp.length);

  const second = await displayImage(store, article.images[0], {
    transform: async () => {
      throw new Error("cached variant should be reused");
    },
  });
  expect(second.cached).toBe(true);
  expect(second.mime).toBe("image/webp");
  expect(second.bytes.length).toBe(webp.length);
});
