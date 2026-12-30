// Wikipedia search, article fetch and ingestion into the local SQLite store.
// The network-facing functions accept an optional `fetch` override so tests
// can run without touching the network.

import { htmlToMarkdown, normalizeTitle, stripHtml, summaryFromMarkdown, titleKey } from "./markdown.js";

export const WIKI_API = "https://en.wikipedia.org/w/api.php";
export const WIKI_SEARCH_LIMIT = 10;
export const MAX_IMAGES_PER_ARTICLE = 4;
export const MAX_IMAGE_BYTES = 3 * 1024 * 1024;

function apiUrl(params) {
  const pairs = [];
  for (const key of Object.keys(params)) {
    pairs.push(encodeURIComponent(key) + "=" + encodeURIComponent(String(params[key])));
  }
  return WIKI_API + "?" + pairs.join("&");
}

function fetcherFor(options) {
  const fetcher = options !== null && options !== undefined ? options.fetch : undefined;
  if (typeof fetcher === "function") {
    return fetcher;
  }
  if (typeof globalThis.fetch !== "function") {
    throw new Error("Wikipedia requests need fetch()");
  }
  return globalThis.fetch;
}

export function articleUrl(title) {
  return "https://en.wikipedia.org/wiki/" + encodeURIComponent(normalizeTitle(title).replace(/ /g, "_"));
}

function errorText(error) {
  if (error !== null && typeof error === "object" && typeof error.message === "string") {
    return error.message;
  }
  return String(error);
}

export async function searchWikipedia(term, options = {}) {
  const fetcher = fetcherFor(options);
  const limit = options.limit === undefined ? WIKI_SEARCH_LIMIT : Number(options.limit);
  const url = apiUrl({
    action: "query",
    list: "search",
    srsearch: term,
    srnamespace: "0",
    srlimit: String(limit),
    format: "json",
    formatversion: "2",
    utf8: "1",
    origin: "*",
  });
  const response = await fetcher(url);
  if (response === null || response === undefined || response.ok === false) {
    const status = response !== null && response !== undefined ? response.status : "unknown";
    throw new Error("Wikipedia search failed with status " + status);
  }
  const payload = await response.json();
  const results =
    payload !== null &&
    payload !== undefined &&
    payload.query !== null &&
    payload.query !== undefined &&
    Array.isArray(payload.query.search)
      ? payload.query.search
      : [];
  return results.map((item) => ({
    title: normalizeTitle(item.title === undefined ? "" : item.title),
    snippet: stripHtml(item.snippet === undefined ? "" : item.snippet),
    pageid: item.pageid === undefined ? null : item.pageid,
  }));
}

export async function fetchWikipediaArticle(title, options = {}) {
  const fetcher = fetcherFor(options);
  const url = apiUrl({
    action: "parse",
    page: normalizeTitle(title),
    prop: "text",
    format: "json",
    formatversion: "2",
    redirects: "1",
    disableeditsection: "1",
    disablelimitreport: "1",
    disabletoc: "1",
  });
  const response = await fetcher(url);
  if (response === null || response === undefined || response.ok === false) {
    const status = response !== null && response !== undefined ? response.status : "unknown";
    throw new Error("Wikipedia article request failed with status " + status);
  }
  const payload = await response.json();
  if (payload !== null && payload !== undefined && payload.error !== undefined) {
    const info = payload.error.info || payload.error.code || "unknown error";
    throw new Error("Wikipedia article `" + title + "` failed: " + info);
  }
  const page = payload !== null && payload !== undefined ? payload.parse : undefined;
  if (page === null || page === undefined) {
    throw new Error("Wikipedia article `" + title + "` was not found");
  }
  const html = typeof page.text === "string" ? page.text : page.text && page.text["*"] ? page.text["*"] : "";
  const converted = htmlToMarkdown(html);
  const resolvedTitle = typeof page.title === "string" && page.title.length > 0 ? normalizeTitle(page.title) : normalizeTitle(title);
  return {
    title: resolvedTitle,
    titleKey: titleKey(resolvedTitle),
    url: articleUrl(resolvedTitle),
    summary: summaryFromMarkdown(converted.markdown),
    markdown: converted.markdown,
    images: converted.images,
  };
}

function bytesToBase64(bytes) {
  let binary = "";
  const chunkSize = 0x8000;
  for (let index = 0; index < bytes.length; index += chunkSize) {
    const chunk = bytes.subarray(index, Math.min(index + chunkSize, bytes.length));
    const codes = [];
    for (let offset = 0; offset < chunk.length; offset++) {
      codes.push(chunk[offset]);
    }
    binary += String.fromCharCode.apply(null, codes);
  }
  return btoa(binary);
}

export async function fetchImage(url, options = {}) {
  const fetcher = fetcherFor(options);
  const response = await fetcher(url);
  if (response === null || response === undefined || response.ok === false) {
    const status = response !== null && response !== undefined ? response.status : "unknown";
    throw new Error("image request failed with status " + status);
  }
  let mime = "";
  if (response.headers !== null && response.headers !== undefined && typeof response.headers.get === "function") {
    mime = String(response.headers.get("content-type") || "")
      .split(";")[0]
      .trim()
      .toLowerCase();
  }
  if (mime.length > 0 && !mime.startsWith("image/")) {
    throw new Error("not an image: " + mime);
  }
  let bytes;
  if (typeof response.bytes === "function") {
    bytes = await response.bytes();
  } else {
    bytes = new Uint8Array(await response.arrayBuffer());
  }
  if (!(bytes instanceof Uint8Array)) {
    bytes = new Uint8Array(bytes);
  }
  if (bytes.length === 0) {
    throw new Error("image is empty");
  }
  if (bytes.length > MAX_IMAGE_BYTES) {
    throw new Error("image exceeds " + MAX_IMAGE_BYTES + " bytes");
  }
  return { url: url, mime: mime, bytes: bytes };
}

export async function buildIngestRecord(title, options = {}) {
  const article = await fetchWikipediaArticle(title, options);
  const limit = options.maxImages === undefined ? MAX_IMAGES_PER_ARTICLE : Number(options.maxImages);
  const images = [];
  for (const image of article.images.slice(0, limit)) {
    try {
      const downloaded = await fetchImage(image.url, options);
      let bytes = downloaded.bytes;
      let mime = downloaded.mime;
      if (typeof options.transformImage === "function") {
        try {
          const transformed = await options.transformImage(bytes, mime);
          if (transformed && transformed.bytes instanceof Uint8Array) {
            bytes = transformed.bytes;
            mime = transformed.mime === undefined ? mime : transformed.mime;
          }
        } catch (error) {
          // Keep the original bytes when the optional native transform fails.
        }
      }
      images.push({
        url: image.url,
        alt: image.alt,
        mime: mime,
        dataBase64: bytesToBase64(bytes),
      });
    } catch (error) {
      // A missing image should not discard an otherwise useful article.
    }
  }
  return {
    title: article.title,
    titleKey: article.titleKey,
    url: article.url,
    summary: article.summary,
    markdown: article.markdown,
    images: images,
  };
}

export async function ingestMissingFromWikipedia(term, store, options = {}) {
  const results = await searchWikipedia(term, options);
  const keys = results.map((item) => titleKey(item.title));
  const existing = new Set(keys.length === 0 ? [] : store.existingTitles(keys));
  const missing = results.filter((item) => !existing.has(titleKey(item.title)));
  const stats = {
    searched: results.length,
    existing: results.length - missing.length,
    missing: missing.length,
    ingested: 0,
    failed: 0,
    errors: [],
  };
  for (const item of missing) {
    if (typeof options.isCancelled === "function" && options.isCancelled()) {
      return stats;
    }
    try {
      const record = await buildIngestRecord(item.title, options);
      if (typeof options.isCancelled === "function" && options.isCancelled()) {
        return stats;
      }
      store.ingestArticle(record);
      stats.ingested++;
    } catch (error) {
      stats.failed++;
      stats.errors.push(item.title + ": " + errorText(error));
    }
    if (typeof options.onProgress === "function") {
      options.onProgress(item.title, stats, missing.length);
    }
  }
  return stats;
}
