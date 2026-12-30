// JS wrapper over the `wiki_db` host module. The host API is JSON-in/JSON-out;
// this module owns the database path and decodes stored images for `img()`.

import { Buffer } from "node:buffer";
import {
  existingTitles as hostExistingTitles,
  getArticle as hostGetArticle,
  getImageVariant as hostGetImageVariant,
  ingestArticle as hostIngestArticle,
  openDb,
  putImageVariant as hostPutImageVariant,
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

function decodeBytes(dataBase64) {
  return new Uint8Array(Buffer.from(dataBase64, "base64"));
}

function decodeImage(image) {
  return {
    id: image.id,
    url: image.url,
    alt: image.alt || "",
    mime: image.mime && image.mime.length > 0 ? image.mime : undefined,
    bytes: decodeBytes(image.dataBase64),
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

  getImageVariant(imageId, variant) {
    ensureOpen();
    const found = JSON.parse(hostGetImageVariant(dbPath, Number(imageId), String(variant)));
    if (found === null || found === undefined) {
      return null;
    }
    return {
      mime: found.mime && found.mime.length > 0 ? found.mime : undefined,
      bytes: decodeBytes(found.dataBase64),
    };
  },

  putImageVariant(imageId, variant, mime, bytes) {
    ensureOpen();
    const encoded = Buffer.from(bytes).toString("base64");
    return JSON.parse(hostPutImageVariant(dbPath, Number(imageId), String(variant), String(mime || ""), encoded));
  },
};
