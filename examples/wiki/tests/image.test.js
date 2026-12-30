import { Buffer } from "node:buffer";
import { expect, test } from "korvid/test";
import { resizeImage } from "../src/images.js";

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
