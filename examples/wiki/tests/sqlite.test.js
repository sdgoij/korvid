import { expect, test } from "korvid/test";
import { store } from "../src/db.js";
import { titleKey } from "../src/markdown.js";

test("wiki_db stores articles, images and full-text matches", () => {
  store.open(":memory:");
  const suffix = String(Date.now());
  const title = "Test Article " + suffix;
  const key = titleKey(title);
  const record = {
    title: title,
    titleKey: key,
    url: "https://en.wikipedia.org/wiki/" + encodeURIComponent(title.replace(/ /g, "_")),
    summary: "A quantum widget article for " + suffix,
    markdown: "# " + title + "\n\nA quantum widget explains search indexing.\n\n```\nexample\n```",
    images: [
      {
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/example.png",
        alt: "Example image",
        mime: "image/png",
        dataBase64: "iVBORw==",
      },
    ],
  };

  const ingested = store.ingestArticle(record);
  expect(ingested.inserted).toBe(true);
  expect(store.existingTitles([key, "missing-" + suffix])).toEqual([key]);

  const page = store.search("quantum widget " + suffix, 10, 0);
  expect(page.items.length).toBe(1);
  expect(page.items[0].titleKey).toBe(key);
  expect(page.items[0].snippet).toContain("quantum");
  expect(page.hasMore).toBe(false);

  const article = store.getArticle(key);
  expect(article.title).toBe(title);
  expect(article.markdown).toContain("search indexing");
  expect(article.images.length).toBe(1);
  expect(article.images[0].id).not.toBeUndefined();
  expect(article.images[0].mime).toBe("image/png");
  expect(article.images[0].bytes.length).toBe(4);

  const imageId = article.images[0].id;
  store.putImageVariant(imageId, "thumb", "image/webp", new Uint8Array([1, 2, 3]));
  const variant = store.getImageVariant(imageId, "thumb");
  expect(variant).not.toBeNull();
  expect(variant.mime).toBe("image/webp");
  expect(variant.bytes.length).toBe(3);
  expect(store.getImageVariant(imageId, "other")).toBeNull();

  const updated = {
    title: title,
    titleKey: key,
    url: record.url,
    summary: "Updated summary for " + suffix,
    markdown: "# " + title + "\n\nReplacement body with nebula words.",
    images: [],
  };
  const second = store.ingestArticle(updated);
  expect(second.inserted).toBe(false);
  const after = store.getArticle(key);
  expect(after.markdown).toContain("nebula");
  expect(after.images.length).toBe(0);
  expect(store.getImageVariant(imageId, "thumb")).toBeNull();
  expect(store.search("quantum widget", 10, 0).items.some((item) => item.titleKey === key)).toBe(false);
  expect(store.search("nebula " + suffix, 10, 0).items.length).toBe(1);
});
