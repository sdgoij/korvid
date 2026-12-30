import { expect, test } from "korvid/test";
import {
  decodeEntities,
  htmlToMarkdown,
  markdownBlocks,
  stripHtml,
  stripInlineMarkdown,
  summaryFromMarkdown,
  titleKey,
} from "../src/markdown.js";
import {
  buildIngestRecord,
  fetchWikipediaArticle,
  ingestMissingFromWikipedia,
  searchWikipedia,
} from "../src/wikipedia.js";

function jsonResponse(payload) {
  return {
    ok: true,
    status: 200,
    headers: {
      get() {
        return "application/json";
      },
    },
    json() {
      return Promise.resolve(payload);
    },
    bytes() {
      return Promise.resolve(new Uint8Array(0));
    },
  };
}

function imageResponse(bytes, mime) {
  return {
    ok: true,
    status: 200,
    headers: {
      get(name) {
        return String(name).toLowerCase() === "content-type" ? mime : null;
      },
    },
    json() {
      return Promise.resolve({});
    },
    bytes() {
      return Promise.resolve(bytes);
    },
  };
}

function makeStore(existingKeys = []) {
  const existing = new Set(existingKeys);
  const records = [];
  return {
    records,
    existingTitles(keys) {
      return keys.filter((key) => existing.has(key));
    },
    ingestArticle(record) {
      records.push(record);
      existing.add(record.titleKey);
      return { id: records.length, inserted: true };
    },
  };
}

test("htmlToMarkdown converts headings, links, emphasis, lists and paragraphs", () => {
  const html =
    '<h1>Rust</h1><p><b>Rust</b> is a <a href="./Programming_language">language</a>.</p>' +
    "<ul><li>Fast</li><li>Safe</li></ul>";
  const converted = htmlToMarkdown(html);
  expect(converted.markdown).toContain("# Rust");
  expect(converted.markdown).toContain("**Rust** is a [language](https://en.wikipedia.org/wiki/Programming_language).");
  expect(converted.markdown).toContain("- Fast");
  expect(converted.markdown).toContain("- Safe");
  expect(converted.images).toEqual([]);
});

test("htmlToMarkdown strips scripts, styles, reference superscripts and tables", () => {
  const html =
    '<style>.x{}</style><script>alert(1)</script><p>Body<sup class="reference">[1]</sup></p>' +
    "<table><tr><td>Infobox</td></tr></table><p>Tail</p>";
  const converted = htmlToMarkdown(html);
  expect(converted.markdown).toContain("Body");
  expect(converted.markdown).toContain("Tail");
  expect(converted.markdown.includes("alert")).toBe(false);
  expect(converted.markdown.includes("Infobox")).toBe(false);
  expect(converted.markdown.includes("[1]")).toBe(false);
});

test("htmlToMarkdown extracts and normalizes article images", () => {
  const html =
    '<figure><img src="//upload.wikimedia.org/wikipedia/commons/thumb/a/Cat.png/220px-Cat.png" alt="A cat"/>' +
    '<img src="//upload.wikimedia.org/wikipedia/commons/thumb/a/Cat.png/220px-Cat.png" alt="Duplicate"/>' +
    '<img src="https://example.com/tracker.png" alt="Ignored"/></figure>';
  const converted = htmlToMarkdown(html);
  expect(converted.images.length).toBe(1);
  expect(converted.images[0].url).toBe(
    "https://upload.wikimedia.org/wikipedia/commons/thumb/a/Cat.png/220px-Cat.png",
  );
  expect(converted.images[0].alt).toBe("A cat");
});

test("htmlToMarkdown preserves code fences and decodes entities", () => {
  const html =
    "<pre><code>let x = 1 &amp;&amp; 2;</code></pre><p>A&nbsp;&amp;&nbsp;B &mdash; C</p>";
  const converted = htmlToMarkdown(html);
  expect(converted.markdown).toContain("```\nlet x = 1 && 2;\n```");
  expect(converted.markdown).toContain("A & B — C");
});

test("entity, snippet and Markdown block helpers agree", () => {
  expect(decodeEntities("&lt;&#x41;&gt; &amp;")).toBe("<A> &");
  expect(stripHtml('<span class="searchmatch">Hi</span> &amp; bye')).toBe("Hi & bye");
  expect(stripInlineMarkdown("**Bold** and [link](https://example.com)")).toBe("Bold and link");
  expect(summaryFromMarkdown("# Title\n\n**Bold** [link](https://example.com) text")).toBe("Title Bold link text");

  const blocks = markdownBlocks("# Title\n\nFirst **bold** line.\n\n- One\n- Two\n\n```\ncode\n```\n\n> quote");
  expect(blocks[0].kind).toBe("heading");
  expect(blocks[0].level).toBe(1);
  expect(blocks[0].text).toBe("Title");
  expect(blocks[1].kind).toBe("paragraph");
  expect(blocks[1].text).toBe("First bold line.");
  expect(blocks[2].kind).toBe("list");
  expect(blocks[2].text).toBe("One");
  expect(blocks[3].kind).toBe("list");
  expect(blocks[3].text).toBe("Two");
  expect(blocks[4].kind).toBe("code");
  expect(blocks[4].text).toBe("code");
  expect(blocks[5].kind).toBe("quote");
  expect(blocks[5].text).toBe("quote");
});

test("titleKey normalizes case and whitespace", () => {
  expect(titleKey("  Rust (programming language)  ")).toBe("rust (programming language)");
  expect(titleKey("Rust\u00a0Language")).toBe("rust language");
});

test("searchWikipedia requests the API and strips result snippets", async () => {
  const calls = [];
  const fetchImpl = (url) => {
    calls.push(String(url));
    return Promise.resolve(
      jsonResponse({
        query: {
          search: [
            { title: "Rust", snippet: '<span class="searchmatch">Rust</span> language', pageid: 1 },
            { title: "Cargo", snippet: "Cargo package manager", pageid: 2 },
          ],
        },
      }),
    );
  };
  const results = await searchWikipedia("rust lang", { fetch: fetchImpl, limit: 5 });
  expect(calls.length).toBe(1);
  expect(calls[0]).toContain("action=query");
  expect(calls[0]).toContain("list=search");
  expect(calls[0]).toContain("srsearch=rust%20lang");
  expect(calls[0]).toContain("srlimit=5");
  expect(results.length).toBe(2);
  expect(results[0].title).toBe("Rust");
  expect(results[0].snippet).toBe("Rust language");
  expect(results[1].title).toBe("Cargo");
});

test("fetchWikipediaArticle converts parse HTML into Markdown", async () => {
  const fetchImpl = (url) => {
    expect(String(url)).toContain("action=parse");
    expect(String(url)).toContain("page=Rust");
    return Promise.resolve(
      jsonResponse({
        parse: {
          title: "Rust",
          text: '<h1>Rust</h1><p><b>Rust</b> is a language.</p><img src="//upload.wikimedia.org/wikipedia/commons/thumb/r.png" alt="R"/>',
        },
      }),
    );
  };
  const article = await fetchWikipediaArticle("Rust", { fetch: fetchImpl });
  expect(article.title).toBe("Rust");
  expect(article.titleKey).toBe("rust");
  expect(article.url).toBe("https://en.wikipedia.org/wiki/Rust");
  expect(article.markdown).toContain("# Rust");
  expect(article.summary).toContain("Rust is a language.");
  expect(article.images.length).toBe(1);
  expect(article.images[0].url).toBe("https://upload.wikimedia.org/wikipedia/commons/thumb/r.png");
});

test("buildIngestRecord downloads article images as base64", async () => {
  const fetchImpl = (url) => {
    const text = String(url);
    if (text.startsWith("https://en.wikipedia.org/w/api.php")) {
      return Promise.resolve(
        jsonResponse({
          parse: {
            title: "Rust",
            text: '<p>Intro</p><img src="//upload.wikimedia.org/wikipedia/commons/thumb/a.png" alt="A"/>',
          },
        }),
      );
    }
    if (text.startsWith("https://upload.wikimedia.org/")) {
      return Promise.resolve(imageResponse(new Uint8Array([137, 80, 78, 71]), "image/png"));
    }
    throw new Error("unexpected url " + text);
  };
  const record = await buildIngestRecord("Rust", { fetch: fetchImpl });
  expect(record.title).toBe("Rust");
  expect(record.titleKey).toBe("rust");
  expect(record.markdown).toContain("Intro");
  expect(record.images.length).toBe(1);
  expect(record.images[0].mime).toBe("image/png");
  expect(record.images[0].dataBase64).toBe("iVBORw==");
});

test("ingestMissingFromWikipedia skips indexed titles and stores missing ones", async () => {
  const store = makeStore(["rust"]);
  const calls = [];
  const fetchImpl = (url) => {
    const text = String(url);
    calls.push(text);
    if (text.includes("list=search")) {
      return Promise.resolve(
        jsonResponse({
          query: {
            search: [
              { title: "Rust", snippet: "Existing", pageid: 1 },
              { title: "Ferris (cat)", snippet: "Missing", pageid: 2 },
            ],
          },
        }),
      );
    }
    if (text.includes("action=parse")) {
      expect(text).toContain("page=Ferris%20(cat)");
      return Promise.resolve(
        jsonResponse({
          parse: {
            title: "Ferris (cat)",
            text: '<h1>Ferris</h1><p>A cat.</p><img src="//upload.wikimedia.org/wikipedia/commons/thumb/cat.png" alt="Cat"/>',
          },
        }),
      );
    }
    if (text.startsWith("https://upload.wikimedia.org/")) {
      return Promise.resolve(imageResponse(new Uint8Array([1, 2, 3]), "image/png"));
    }
    throw new Error("unexpected url " + text);
  };
  const progress = [];
  const stats = await ingestMissingFromWikipedia("rust", store, {
    fetch: fetchImpl,
    onProgress: (title, current, total) => progress.push(title + ":" + current.ingested + "/" + total),
  });
  expect(stats.searched).toBe(2);
  expect(stats.existing).toBe(1);
  expect(stats.missing).toBe(1);
  expect(stats.ingested).toBe(1);
  expect(stats.failed).toBe(0);
  expect(store.records.length).toBe(1);
  expect(store.records[0].title).toBe("Ferris (cat)");
  expect(store.records[0].titleKey).toBe("ferris (cat)");
  expect(store.records[0].images.length).toBe(1);
  expect(progress).toEqual(["Ferris (cat):1/1"]);
  expect(calls.some((url) => url.includes("page=Rust"))).toBe(false);
});
