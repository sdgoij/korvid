import { div, h, img, input, rgb, uniformList, useRef, useState } from "korvid";
import { store } from "./db.js";
import { displayImage } from "./images.js";
import { markdownBlocks, stripInlineMarkdown } from "./markdown.js";
import { ingestMissingFromWikipedia } from "./wikipedia.js";

const WIDTH = 900;
const HEIGHT = 680;
const PAGE_SIZE = 20;

const BG = rgb(0x0b1220);
const PANEL = rgb(0x111827);
const BORDER = rgb(0x1f2937);
const FG = rgb(0xf9fafb);
const MUTED = rgb(0x9ca3af);
const ACCENT = rgb(0x2563eb);
const LINK = rgb(0x93c5fd);
const URL_COLOR = rgb(0x86efac);

function errorText(error) {
  if (error !== null && typeof error === "object" && typeof error.message === "string") {
    return error.message;
  }
  return String(error);
}

function SearchBar(props) {
  return div()
    .flexRow()
    .itemsCenter()
    .gap(8)
    .child(
      input()
        .id("search")
        .w(520)
        .px(12)
        .py(8)
        .rounded(6)
        .bg(PANEL)
        .border(1)
        .borderColor(BORDER)
        .textColor(FG)
        .placeholder("Search Wikipedia")
        .value(props.value)
        .onInput((event) => {
          if (props.onInput) {
            props.onInput(event.value);
          }
        })
        .onSubmit((event) => {
          if (props.onSubmit) {
            props.onSubmit(event.value);
          }
        }),
    )
    .child(
      div()
        .id("search-button")
        .px(14)
        .py(8)
        .rounded(6)
        .bg(ACCENT)
        .cursorPointer()
        .child("Search")
        .onClick(() => {
          if (props.onSubmit) {
            props.onSubmit(props.value);
          }
        }),
    );
}

export function ResultRow(props) {
  const item = props.item;
  const snippet = stripInlineMarkdown(item.snippet || item.summary || "");
  return div()
    .id("result-" + item.id)
    .h(128)
    .w(WIDTH)
    .px(20)
    .py(10)
    .flex()
    .flexCol()
    .gap(2)
    .borderB(1)
    .borderColor(BORDER)
    .cursorPointer()
    .hover((style) => style.bg(PANEL))
    .child(div().textLg().textColor(LINK).lineClamp(1).flexShrink(0).child(item.title))
    .child(div().textXs().textColor(URL_COLOR).truncate().flexShrink(0).child(item.url))
    .child(div().textSm().textColor(MUTED).lineClamp(2).flexShrink(0).child(snippet))
    .onClick(() => {
      if (props.onOpen) {
        props.onOpen(item.titleKey);
      }
    });
}

function ResultScrollbar(info) {
  const viewportWidth = Number(info.bounds.size.width);
  const viewportHeight = Number(info.bounds.size.height);
  const contentHeight = Number(info.itemCount) * Number(info.itemHeight);
  if (!(viewportHeight > 0) || !(contentHeight > viewportHeight)) {
    return div();
  }
  const maxScroll = contentHeight - viewportHeight;
  const scrollTop = -Number(info.scrollOffset.y);
  const offset = Math.min(Math.max(scrollTop, 0), maxScroll);
  const thumbHeight = Math.max(28, (viewportHeight * viewportHeight) / contentHeight);
  const thumbTop = (viewportHeight - thumbHeight) * (offset / maxScroll);
  // Decorations are positioned in content space (origin shifted by
  // scrollOffset); offset the overlay by the scroll distance so it stays
  // pinned to the visible list bounds.
  return div()
    .absolute()
    .top(scrollTop)
    .left(0)
    .w(viewportWidth)
    .h(viewportHeight)
    .child(
      div()
        .absolute()
        .top(0)
        .right(2)
        .w(8)
        .h(viewportHeight)
        .rounded(4)
        .bg(rgb(0x1f2937))
        .child(
          div()
            .absolute()
            .top(thumbTop)
            .left(0)
            .w(8)
            .h(thumbHeight)
            .rounded(4)
            .bg(rgb(0x4b5563)),
        ),
    );
}

function markdownBlockElement(block, index) {
  const id = "block-" + index;
  if (block.kind === "heading") {
    const size = block.level === 1 ? 28 : block.level === 2 ? 22 : 18;
    return div().id(id).textSize(size).bold().mt(8).child(block.text);
  }
  if (block.kind === "list") {
    return div().id(id).pl(12).textBase().lineHeight(24).child("• " + block.text);
  }
  if (block.kind === "code") {
    return div()
      .id(id)
      .p(10)
      .rounded(6)
      .bg(rgb(0x020617))
      .textSm()
      .lineHeight(20)
      .child(block.text);
  }
  if (block.kind === "quote") {
    return div().id(id).pl(12).py(2).borderL(3).borderColor(ACCENT).italic().child(block.text);
  }
  return div().id(id).textBase().lineHeight(24).child(block.text);
}

function ArticleView(props) {
  const article = props.article;
  const blocks = markdownBlocks(article.markdown);
  const content = [div().textXs().textColor(LINK).child(article.url)];
  if (article.images.length > 0) {
    content.push(
      div()
        .flexRow()
        .flexWrap()
        .gap(10)
        .children(
          article.images.map((image, index) =>
            img()
              .data(image.bytes, image.mime)
              .id("article-image-" + index)
              .w(250)
              .h(160)
              .objectFit("cover")
              .rounded(8)
              .border(1)
              .borderColor(rgb(0x374151)),
          ),
        ),
    );
  }
  for (let index = 0; index < blocks.length; index++) {
    content.push(markdownBlockElement(blocks[index], index));
  }
  return div()
    .flex()
    .flexCol()
    .size(WIDTH, HEIGHT)
    .bg(BG)
    .textColor(FG)
    .child(
      div()
        .flexRow()
        .itemsCenter()
        .gap(12)
        .px(20)
        .py(14)
        .borderB(1)
        .borderColor(BORDER)
        .child(
          div()
            .id("back")
            .px(12)
            .py(6)
            .rounded(6)
            .bg(rgb(0x1f2937))
            .cursorPointer()
            .child("← Back")
            .onClick(() => {
              if (props.onBack) {
                props.onBack();
              }
            }),
        )
        .child(div().flex1().textLg().bold().lineClamp(1).child(article.title)),
    )
    .child(
      div()
        .id("article-scroll")
        .flex1()
        .flex()
        .flexCol()
        .gap(10)
        .p(20)
        .overflowYScroll()
        .children(content),
    );
}

export function App(props) {
  const fetchOption = props !== null && props !== undefined && typeof props.fetch === "function" ? props.fetch : undefined;
  const [query, setQuery] = useState("");
  const [mode, setMode] = useState("home");
  const [items, setItems] = useState([]);
  const [status, setStatus] = useState("Type a topic and press Enter to search Wikipedia.");
  const [busy, setBusy] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasMore, setHasMore] = useState(false);
  const [article, setArticle] = useState(null);

  const queryRef = useRef("");
  const itemsRef = useRef([]);
  const offsetRef = useRef(0);
  const hasMoreRef = useRef(false);
  const tokenRef = useRef(0);
  const loadingMoreRef = useRef(false);
  const scrollAccum = useRef(0);
  const articleTokenRef = useRef(0);

  function applyPage(first) {
    itemsRef.current = first.items;
    offsetRef.current = first.items.length;
    hasMoreRef.current = first.hasMore;
    setItems(first.items);
    setHasMore(first.hasMore);
  }

  function handleInput(value) {
    const text = String(value === undefined || value === null ? "" : value);
    setQuery(text);
    if (text.trim().length > 0) {
      return;
    }
    tokenRef.current += 1;
    queryRef.current = "";
    loadingMoreRef.current = false;
    scrollAccum.current = 0;
    itemsRef.current = [];
    offsetRef.current = 0;
    hasMoreRef.current = false;
    setItems([]);
    setHasMore(false);
    setBusy(false);
    setLoadingMore(false);
    setArticle(null);
    setMode("home");
    setStatus("Type a topic and press Enter to search Wikipedia.");
  }

  function submit(value) {
    const term = String(value === undefined || value === null ? queryRef.current : value).trim();
    if (term.length === 0) {
      return;
    }
    runSearch(term);
  }

  async function runSearch(term) {
    const token = tokenRef.current + 1;
    tokenRef.current = token;
    queryRef.current = term;
    setQuery(term);
    setMode("results");
    setArticle(null);
    setBusy(true);
    setLoadingMore(false);
    loadingMoreRef.current = false;
    scrollAccum.current = 0;
    setStatus("Searching local index…");

    let first;
    try {
      first = store.search(term, PAGE_SIZE, 0);
    } catch (error) {
      if (tokenRef.current === token) {
        setBusy(false);
        setStatus("Local index error: " + errorText(error));
      }
      return;
    }
    if (tokenRef.current !== token) {
      return;
    }
    applyPage(first);
    setStatus("Checking Wikipedia for “" + term + "”…");

    try {
      const stats = await ingestMissingFromWikipedia(term, store, {
        fetch: fetchOption,
        isCancelled: () => tokenRef.current !== token,
        onProgress: (title, current, total) => {
          if (tokenRef.current !== token) {
            return;
          }
          setStatus(
            "Indexing " + (current.ingested + current.failed) + " of " + total + " missing article(s): " + title,
          );
        },
      });
      if (tokenRef.current !== token) {
        return;
      }
      const refreshed = store.search(term, PAGE_SIZE, 0);
      applyPage(refreshed);
      const parts = [];
      if (refreshed.items.length === 0) {
        parts.push("No matches for “" + term + "”");
      } else {
        parts.push(refreshed.items.length + (refreshed.items.length === 1 ? " result" : " results"));
      }
      if (stats.ingested > 0) {
        parts.push("ingested " + stats.ingested + " from Wikipedia");
      }
      if (stats.failed > 0) {
        parts.push(stats.failed + " failed");
      }
      if (stats.searched === 0) {
        parts.push("Wikipedia returned no matches");
      }
      setStatus(parts.join(" · "));
    } catch (error) {
      if (tokenRef.current !== token) {
        return;
      }
      const suffix = itemsRef.current.length > 0 ? " · showing local results" : "";
      setStatus("Wikipedia request failed: " + errorText(error) + suffix);
    } finally {
      if (tokenRef.current === token) {
        setBusy(false);
      }
    }
  }

  function loadMore() {
    if (loadingMoreRef.current || !hasMoreRef.current) {
      return;
    }
    loadingMoreRef.current = true;
    setLoadingMore(true);
    try {
      const page = store.search(queryRef.current, PAGE_SIZE, offsetRef.current);
      if (page.items.length > 0) {
        itemsRef.current = itemsRef.current.concat(page.items);
        offsetRef.current += page.items.length;
        setItems(itemsRef.current);
      }
      hasMoreRef.current = page.hasMore;
      setHasMore(page.hasMore);
    } catch (error) {
      setStatus("Could not load more results: " + errorText(error));
    } finally {
      loadingMoreRef.current = false;
      setLoadingMore(false);
    }
  }

  function onListScroll(event) {
    const delta = Number(event.deltaY === undefined ? 0 : event.deltaY);
    if (!Number.isFinite(delta)) {
      return;
    }
    if (delta < 0) {
      scrollAccum.current += -delta;
      if (scrollAccum.current >= 24) {
        scrollAccum.current = 0;
        loadMore();
      }
    } else {
      scrollAccum.current = 0;
    }
  }

  async function openArticle(key) {
    const token = articleTokenRef.current + 1;
    articleTokenRef.current = token;
    let found;
    try {
      found = store.getArticle(key);
    } catch (error) {
      setStatus("Could not load article: " + errorText(error));
      return;
    }
    if (found === null) {
      setStatus("Article “" + key + "” is not in the local index.");
      return;
    }
    try {
      const display = await Promise.all(
        found.images.map((image) => displayImage(store, image)),
      );
      if (articleTokenRef.current !== token) {
        return;
      }
      const images = found.images.map((image, index) => ({
        ...image,
        mime: display[index].mime || image.mime,
        bytes: display[index].bytes,
      }));
      setArticle({ ...found, images: images });
      setMode("article");
    } catch (error) {
      if (articleTokenRef.current === token) {
        setStatus("Could not prepare article images: " + errorText(error));
      }
    }
  }

  if (mode === "article" && article !== null) {
    return h(ArticleView, {
      article,
      onBack: () => {
        setMode("results");
      },
    });
  }

  if (mode === "home") {
    return div()
      .flex()
      .flexCol()
      .itemsCenter()
      .justifyCenter()
      .gap(14)
      .size(WIDTH, HEIGHT)
      .bg(BG)
      .textColor(FG)
      .child(div().text2xl().bold().child("Wikipedia SearchIndex"))
      .child(h(SearchBar, { value: query, onInput: handleInput, onSubmit: submit }))
      .child(div().id("status").textSm().textColor(MUTED).w(560).textCenter().child(status));
  }

  const list =
    items.length === 0
      ? div()
          .id("empty-results")
          .flex()
          .flex1()
          .itemsCenter()
          .justifyCenter()
          .w(WIDTH)
          .child(div().textBase().textColor(MUTED).child(busy ? "Searching…" : "No matching articles yet."))
      : uniformList()
          .id("results-list")
          .w(WIDTH)
          .h(HEIGHT - 120)
          .count(items.length)
          .role("list")
          .ariaLabel("Search results")
          .renderItem((index) => h(ResultRow, { item: items[index], onOpen: openArticle }))
          .decorate(ResultScrollbar)
          .onScroll(onListScroll);

  const footer = loadingMore
    ? "Loading more results…"
    : hasMore
      ? "Scroll down to load more results"
      : items.length > 0
        ? "End of results"
        : "";

  return div()
    .flex()
    .flexCol()
    .size(WIDTH, HEIGHT)
    .bg(BG)
    .textColor(FG)
    .child(
      div()
        .flex()
        .flexCol()
        .gap(8)
        .p(20)
        .w(WIDTH)
        .child(h(SearchBar, { value: query, onInput: handleInput, onSubmit: submit }))
        .child(div().id("status").textSm().textColor(MUTED).child(status))
        .child(div().id("list-footer").textXs().textColor(MUTED).child(footer)),
    )
    .child(list);
}

export default async function main(app) {
  store.open();
  await app.openWindow({ title: "Wikipedia SearchIndex", width: WIDTH, height: HEIGHT }, App);
}
