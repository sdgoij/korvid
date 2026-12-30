# Wikipedia SearchIndex

An example app that searches a local SQLite full-text index while also querying
Wikipedia, ingesting any missing articles into the local index.

## What it shows

- A Rust host plugin (`examples/wiki/rust`) exposing a `wiki_db` module backed
  by SQLite (`rusqlite` with the bundled SQLite amalgamation and FTS5).
- `[capabilities] net` restricted to `en.wikipedia.org` and
  `upload.wikimedia.org`.
- Article HTML converted to Markdown in JS (`src/markdown.js`), with related
  images downloaded and stored in their original format as SQLite BLOBs. The
  article view resizes an image to a WebP display variant through the
  `@napi-rs/image` native npm package on first use and caches that variant in
  SQLite (ADR 027: the package entry is replaced by the project adapter
  `src/image-adapter.js`, which loads the admitted platform addon through the
  Node-API bridge).
- `img().data(bytes, mimeType)` rendering downloaded images from the database.
- A Google-style results list built with `uniformList()` and endless scrolling
  (`onScroll` loads the next page from the local index).
- Pure JS tests (`tests/wiki.test.js`, `tests/image.test.js`) that exercise
  the converter, the Wikipedia client and the native image adapter without
  network access.

## Run

```sh
cd examples/wiki
cargo run -p cli -- run
```

The database is created at `wiki.db` in the current working directory. Search
for a topic and press Enter: existing matches appear immediately from the local
index, then missing Wikipedia results are fetched, converted to Markdown and
indexed. Click a result to read the article; go **Back** to return to the
results and keep scrolling to load more pages.

Run the tests with:

```sh
cargo run -p cli -- test
```
