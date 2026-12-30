// JS wrapper over the `wiki_db` host module. The host API is JSON-in/JSON-out;
// this module owns the database path and decodes stored images for `img()`.

import { Buffer } from "node:buffer";
import {
  existingTitles as hostExistingTitles,
  getArticle as hostGetArticle,
  ingestArticle as hostIngestArticle,
  openDb,
  searchArticles,
} from "wiki_db";

export const DB_PATH = "wiki.db";

let dbPath = DB_PATH;
let opened = false;

function ensureOpen() {
  if (!opened) {
    openDb(dbPath);
    opened = true;
  }
}

function decodeImage(image) {
  const bytes = new Uint8Array(Buffer.from(image.dataBase64, "base64"));
  return {
    url: image.url,
    alt: image.alt || "",
    mime: image.mime && image.mime.length > 0 ? image.mime : undefined,
    bytes: bytes,
  };
}

export const store = {
  open(path = DB_PATH) {
    if (typeof path === "string" && path.length > 0 && path !== dbPath) {
      dbPath = path;
      opened = false;
    }
    ensureOpen();
    return true;
  },

  search(query, limit, offset) {
    ensureOpen();
    const result = JSON.parse(searchArticles(dbPath, query, limit, offset));
    return {
      items: Array.isArray(result.items) ? result.items : [],
      hasMore: result.hasMore === true,
    };
  },

  existingTitles(keys) {
    ensureOpen();
    const result = JSON.parse(hostExistingTitles(dbPath, JSON.stringify(keys)));
    return Array.isArray(result) ? result : [];
  },

  getArticle(key) {
    ensureOpen();
    const article = JSON.parse(hostGetArticle(dbPath, key));
    if (article === null || article === undefined) {
      return null;
    }
    return {
      id: article.id,
      title: article.title,
      titleKey: article.titleKey,
      url: article.url,
      summary: article.summary || "",
      markdown: article.markdown || "",
      updatedAt: article.updatedAt,
      images: (article.images || []).map(decodeImage),
    };
  },

  ingestArticle(record) {
    ensureOpen();
    return JSON.parse(hostIngestArticle(dbPath, JSON.stringify(record)));
  },
};
