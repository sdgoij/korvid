//! SQLite storage for the Wikipedia SearchIndex example.
//!
//! The plugin exposes one ES module, `wiki_db`, with a small JSON-in/JSON-out
//! API. Articles and their images live in a local SQLite database; the
//! `articles_fts` FTS5 table backs full-text search and snippets.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use korvid_plugin::{Plugin, PluginCall, PluginHost, PluginValue};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS articles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    title_key TEXT NOT NULL UNIQUE,
    url TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    markdown TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS articles_fts USING fts5(
    title,
    summary,
    markdown,
    content='articles',
    content_rowid='id',
    tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS articles_ai AFTER INSERT ON articles BEGIN
    INSERT INTO articles_fts(rowid, title, summary, markdown)
    VALUES (new.id, new.title, new.summary, new.markdown);
END;
CREATE TRIGGER IF NOT EXISTS articles_ad AFTER DELETE ON articles BEGIN
    INSERT INTO articles_fts(articles_fts, rowid, title, summary, markdown)
    VALUES ('delete', old.id, old.title, old.summary, old.markdown);
END;
CREATE TRIGGER IF NOT EXISTS articles_au AFTER UPDATE ON articles BEGIN
    INSERT INTO articles_fts(articles_fts, rowid, title, summary, markdown)
    VALUES ('delete', old.id, old.title, old.summary, old.markdown);
    INSERT INTO articles_fts(rowid, title, summary, markdown)
    VALUES (new.id, new.title, new.summary, new.markdown);
END;
CREATE TABLE IF NOT EXISTS images (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    alt TEXT NOT NULL DEFAULT '',
    mime TEXT NOT NULL DEFAULT '',
    data BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS image_variants (
    image_id INTEGER NOT NULL REFERENCES images(id) ON DELETE CASCADE,
    variant TEXT NOT NULL,
    mime TEXT NOT NULL DEFAULT '',
    data BLOB NOT NULL,
    PRIMARY KEY (image_id, variant)
);
"#;

static CONNECTIONS: OnceLock<Mutex<HashMap<String, Connection>>> = OnceLock::new();

fn connections() -> &'static Mutex<HashMap<String, Connection>> {
    CONNECTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_connection<T>(path: &str, action: impl FnOnce(&mut Connection) -> Result<T, String>) -> Result<T, String> {
    let mut map = connections()
        .lock()
        .map_err(|_| "wiki_db connection lock poisoned".to_owned())?;
    if !map.contains_key(path) {
        if path != ":memory:" {
            if let Some(parent) = Path::new(path).parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("create database directory `{}`: {error}", parent.display()))?;
            }
        }
        let connection = Connection::open(path).map_err(|error| format!("open sqlite database `{path}`: {error}"))?;
        connection
            .execute_batch(SCHEMA)
            .map_err(|error| format!("initialise sqlite schema: {error}"))?;
        map.insert(path.to_owned(), connection);
    }
    let connection = map
        .get_mut(path)
        .ok_or_else(|| format!("sqlite database `{path}` is not open"))?;
    action(connection)
}

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn fts_query(term: &str) -> Option<String> {
    let tokens: Vec<String> = term
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{token}\"*"))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

fn search(connection: &mut Connection, query: &str, limit: usize, offset: usize) -> Result<Value, String> {
    let fetch_limit = limit + 1;
    let mut items = Vec::new();
    if let Some(fts) = fts_query(query) {
        let mut statement = connection
            .prepare(
                "SELECT a.id, a.title, a.title_key, a.url, a.summary,
                        snippet(articles_fts, 2, '', '', '…', 24)
                 FROM articles_fts
                 JOIN articles a ON a.id = articles_fts.rowid
                 WHERE articles_fts MATCH ?1
                 ORDER BY bm25(articles_fts, 10.0, 4.0, 1.0), a.updated_at DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .map_err(|error| format!("prepare search: {error}"))?;
        let rows = statement
            .query_map(params![fts, fetch_limit as i64, offset as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|error| format!("search articles: {error}"))?;
        for row in rows {
            let (id, title, title_key, url, summary, snippet) =
                row.map_err(|error| format!("read search row: {error}"))?;
            items.push(json!({
                "id": id,
                "title": title,
                "titleKey": title_key,
                "url": url,
                "summary": summary,
                "snippet": snippet.unwrap_or_default(),
            }));
        }
    } else {
        let mut statement = connection
            .prepare(
                "SELECT id, title, title_key, url, summary,
                        substr(CASE WHEN length(summary) > 0 THEN summary ELSE markdown END, 1, 220)
                 FROM articles
                 ORDER BY updated_at DESC
                 LIMIT ?1 OFFSET ?2",
            )
            .map_err(|error| format!("prepare listing: {error}"))?;
        let rows = statement
            .query_map(params![fetch_limit as i64, offset as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(|error| format!("list articles: {error}"))?;
        for row in rows {
            let (id, title, title_key, url, summary, snippet) =
                row.map_err(|error| format!("read article row: {error}"))?;
            items.push(json!({
                "id": id,
                "title": title,
                "titleKey": title_key,
                "url": url,
                "summary": summary,
                "snippet": snippet.unwrap_or_default(),
            }));
        }
    }
    let has_more = items.len() > limit;
    items.truncate(limit);
    Ok(json!({ "items": items, "hasMore": has_more }))
}

fn existing_titles(connection: &mut Connection, keys: &[String]) -> Result<Vec<String>, String> {
    let mut statement = connection
        .prepare("SELECT 1 FROM articles WHERE title_key = ?1 LIMIT 1")
        .map_err(|error| format!("prepare existing-title lookup: {error}"))?;
    let mut found = Vec::new();
    for key in keys {
        let present: Option<i64> = statement
            .query_row(params![key], |row| row.get(0))
            .optional()
            .map_err(|error| format!("look up title `{key}`: {error}"))?;
        if present.is_some() {
            found.push(key.clone());
        }
    }
    Ok(found)
}

fn get_article(connection: &mut Connection, key: &str) -> Result<Value, String> {
    let article: Option<(i64, String, String, String, String, String, i64)> = connection
        .query_row(
            "SELECT id, title, title_key, url, summary, markdown, updated_at
             FROM articles WHERE title_key = ?1",
            params![key],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()
        .map_err(|error| format!("load article `{key}`: {error}"))?;
    let Some((id, title, title_key, url, summary, markdown, updated_at)) = article else {
        return Ok(Value::Null);
    };

    let mut statement = connection
        .prepare("SELECT id, url, alt, mime, data FROM images WHERE article_id = ?1 ORDER BY id")
        .map_err(|error| format!("prepare image lookup: {error}"))?;
    let rows = statement
        .query_map(params![id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Vec<u8>>(4)?,
            ))
        })
        .map_err(|error| format!("load article images: {error}"))?;
    let mut images = Vec::new();
    for row in rows {
        let (image_id, image_url, alt, mime, data) = row.map_err(|error| format!("read image row: {error}"))?;
        if data.is_empty() {
            continue;
        }
        images.push(json!({
            "id": image_id,
            "url": image_url,
            "alt": alt,
            "mime": mime,
            "dataBase64": BASE64.encode(&data),
        }));
    }

    Ok(json!({
        "id": id,
        "title": title,
        "titleKey": title_key,
        "url": url,
        "summary": summary,
        "markdown": markdown,
        "updatedAt": updated_at,
        "images": images,
    }))
}

fn get_image_variant(connection: &mut Connection, image_id: i64, variant: &str) -> Result<Value, String> {
    let row: Option<(String, Vec<u8>)> = connection
        .query_row(
            "SELECT mime, data FROM image_variants WHERE image_id = ?1 AND variant = ?2",
            params![image_id, variant],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| format!("load image variant `{variant}` for image {image_id}: {error}"))?;
    Ok(match row {
        Some((mime, data)) => json!({
            "mime": mime,
            "dataBase64": BASE64.encode(&data),
        }),
        None => Value::Null,
    })
}

fn put_image_variant(
    connection: &mut Connection,
    image_id: i64,
    variant: &str,
    mime: &str,
    data: &[u8],
) -> Result<Value, String> {
    if variant.is_empty() {
        return Err("image variant name is empty".to_owned());
    }
    if data.is_empty() {
        return Err("image variant data is empty".to_owned());
    }
    let transaction = connection
        .transaction()
        .map_err(|error| format!("begin image variant transaction: {error}"))?;
    transaction
        .execute(
            "INSERT INTO image_variants (image_id, variant, mime, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(image_id, variant) DO UPDATE SET mime = excluded.mime, data = excluded.data",
            params![image_id, variant, mime, data],
        )
        .map_err(|error| format!("store image variant `{variant}` for image {image_id}: {error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("commit image variant for image {image_id}: {error}"))?;
    Ok(json!({ "imageId": image_id, "variant": variant, "bytes": data.len() }))
}

#[derive(Debug, Deserialize)]
struct IngestImage {
    url: String,
    #[serde(default)]
    alt: String,
    #[serde(default)]
    mime: String,
    #[serde(rename = "dataBase64", default)]
    data_base64: String,
}

#[derive(Debug, Deserialize)]
struct IngestArticle {
    title: String,
    #[serde(rename = "titleKey", default)]
    title_key: String,
    url: String,
    #[serde(default)]
    summary: String,
    markdown: String,
    #[serde(default)]
    images: Vec<IngestImage>,
}

fn ingest_article(connection: &mut Connection, payload: &str) -> Result<Value, String> {
    let article: IngestArticle =
        serde_json::from_str(payload).map_err(|error| format!("invalid article payload: {error}"))?;
    let title_key = if article.title_key.is_empty() {
        article.title.trim().to_lowercase()
    } else {
        article.title_key.clone()
    };
    if title_key.is_empty() {
        return Err("article payload has an empty title".to_owned());
    }
    let updated_at = unix_millis();
    let transaction = connection
        .transaction()
        .map_err(|error| format!("begin ingest transaction: {error}"))?;
    let existing: Option<i64> = transaction
        .query_row(
            "SELECT id FROM articles WHERE title_key = ?1",
            params![title_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("look up article `{title_key}`: {error}"))?;
    let (id, inserted) = match existing {
        Some(id) => {
            transaction
                .execute(
                    "UPDATE articles
                     SET title = ?1, url = ?2, summary = ?3, markdown = ?4, updated_at = ?5
                     WHERE id = ?6",
                    params![
                        article.title,
                        article.url,
                        article.summary,
                        article.markdown,
                        updated_at,
                        id
                    ],
                )
                .map_err(|error| format!("update article `{title_key}`: {error}"))?;
            (id, false)
        }
        None => {
            transaction
                .execute(
                    "INSERT INTO articles (title, title_key, url, summary, markdown, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        article.title,
                        title_key,
                        article.url,
                        article.summary,
                        article.markdown,
                        updated_at
                    ],
                )
                .map_err(|error| format!("insert article `{title_key}`: {error}"))?;
            (transaction.last_insert_rowid(), true)
        }
    };
    transaction
        .execute("DELETE FROM images WHERE article_id = ?1", params![id])
        .map_err(|error| format!("clear article images: {error}"))?;
    for image in &article.images {
        if image.data_base64.is_empty() {
            continue;
        }
        let bytes = BASE64
            .decode(image.data_base64.as_bytes())
            .map_err(|error| format!("invalid image base64 for `{}`: {error}", image.url))?;
        if bytes.is_empty() {
            continue;
        }
        transaction
            .execute(
                "INSERT INTO images (article_id, url, alt, mime, data) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, image.url, image.alt, image.mime, bytes],
            )
            .map_err(|error| format!("insert image `{}`: {error}", image.url))?;
    }
    transaction
        .commit()
        .map_err(|error| format!("commit article `{title_key}`: {error}"))?;
    Ok(json!({ "id": id, "inserted": inserted }))
}

fn arg_string(call: &PluginCall<'_>, index: usize, label: &str) -> Result<String, String> {
    call.arg(index)
        .and_then(|value| call.string_of(value))
        .ok_or_else(|| format!("wiki_db: {label} must be a string"))
}

fn arg_usize(call: &PluginCall<'_>, index: usize, label: &str) -> Result<usize, String> {
    let value = call
        .arg(index)
        .and_then(|value| call.number_of(value))
        .ok_or_else(|| format!("wiki_db: {label} must be a number"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("wiki_db: {label} must be a non-negative number"));
    }
    Ok(value as usize)
}

fn arg_i64(call: &PluginCall<'_>, index: usize, label: &str) -> Result<i64, String> {
    let value = call
        .arg(index)
        .and_then(|value| call.number_of(value))
        .ok_or_else(|| format!("wiki_db: {label} must be a number"))?;
    if !value.is_finite() || value < 0.0 || value > i64::MAX as f64 {
        return Err(format!("wiki_db: {label} must be a non-negative integer"));
    }
    Ok(value as i64)
}

fn handle_open(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let count = with_connection(&path, |connection| {
        connection
            .query_row("SELECT COUNT(*) FROM articles", [], |row| row.get::<_, i64>(0))
            .map_err(|error| format!("count articles: {error}"))
    })?;
    Ok(call.value_number(count as f64))
}

fn handle_search(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let query = arg_string(call, 1, "query")?;
    let limit = arg_usize(call, 2, "limit")?.clamp(1, 100);
    let offset = arg_usize(call, 3, "offset")?;
    let result = with_connection(&path, |connection| search(connection, &query, limit, offset))?;
    let text = serde_json::to_string(&result).map_err(|error| format!("encode search result: {error}"))?;
    Ok(call.value_string(&text))
}

fn handle_existing_titles(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let keys_json = arg_string(call, 1, "keys")?;
    let keys: Vec<String> =
        serde_json::from_str(&keys_json).map_err(|error| format!("invalid title-key list: {error}"))?;
    let found = with_connection(&path, |connection| existing_titles(connection, &keys))?;
    let text = serde_json::to_string(&found).map_err(|error| format!("encode title lookup: {error}"))?;
    Ok(call.value_string(&text))
}

fn handle_get_article(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let key = arg_string(call, 1, "titleKey")?;
    let article = with_connection(&path, |connection| get_article(connection, &key))?;
    let text = serde_json::to_string(&article).map_err(|error| format!("encode article: {error}"))?;
    Ok(call.value_string(&text))
}

fn handle_get_image_variant(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let image_id = arg_i64(call, 1, "imageId")?;
    let variant = arg_string(call, 2, "variant")?;
    let found = with_connection(&path, |connection| get_image_variant(connection, image_id, &variant))?;
    let text = serde_json::to_string(&found).map_err(|error| format!("encode image variant: {error}"))?;
    Ok(call.value_string(&text))
}

fn handle_put_image_variant(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let image_id = arg_i64(call, 1, "imageId")?;
    let variant = arg_string(call, 2, "variant")?;
    let mime = arg_string(call, 3, "mime")?;
    let encoded = arg_string(call, 4, "dataBase64")?;
    let bytes = BASE64
        .decode(encoded.as_bytes())
        .map_err(|error| format!("invalid image variant base64: {error}"))?;
    let result = with_connection(&path, |connection| {
        put_image_variant(connection, image_id, &variant, &mime, &bytes)
    })?;
    let text = serde_json::to_string(&result).map_err(|error| format!("encode image variant result: {error}"))?;
    Ok(call.value_string(&text))
}

fn handle_ingest_article(call: &PluginCall<'_>) -> Result<PluginValue, String> {
    let path = arg_string(call, 0, "path")?;
    let payload = arg_string(call, 1, "payload")?;
    let result = with_connection(&path, |connection| ingest_article(connection, &payload))?;
    let text = serde_json::to_string(&result).map_err(|error| format!("encode ingest result: {error}"))?;
    Ok(call.value_string(&text))
}

/// The example host plugin.
pub struct WikiDemo;

impl Plugin for WikiDemo {
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {
        host.register_module("wiki_db", |module| {
            module.export_fn("openDb", 1, handle_open)?;
            module.export_fn("searchArticles", 4, handle_search)?;
            module.export_fn("existingTitles", 2, handle_existing_titles)?;
            module.export_fn("getArticle", 2, handle_get_article)?;
            module.export_fn("ingestArticle", 2, handle_ingest_article)?;
            module.export_fn("getImageVariant", 3, handle_get_image_variant)?;
            module.export_fn("putImageVariant", 5, handle_put_image_variant)?;
            Ok(())
        })?;
        Ok(())
    }
}

korvid_plugin::export_plugin!(WikiDemo, WikiDemo);
