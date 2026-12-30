import { dispatch, expect, render, test } from "korvid/test";
import { store } from "../src/db.js";
import { titleKey } from "../src/markdown.js";
import { WIKI_API } from "../src/wikipedia.js";
import { App } from "../src/main.js";

function emptyWikiFetch(url) {
  if (String(url).startsWith(WIKI_API)) {
    return Promise.resolve({
      ok: true,
      status: 200,
      headers: {
        get() {
          return "application/json";
        },
      },
      json() {
        return Promise.resolve({ query: { search: [] } });
      },
      bytes() {
        return Promise.resolve(new Uint8Array(0));
      },
    });
  }
  throw new Error("unexpected url " + url);
}

async function settle() {
  for (let index = 0; index < 12; index++) {
    await Promise.resolve();
  }
}

test("the app searches the local index, lists results and opens an article", async () => {
  store.open(":memory:");
  const suffix = String(Date.now());
  const title = "Quantum Widgets " + suffix;
  const key = titleKey(title);
  store.ingestArticle({
    title: title,
    titleKey: key,
    url: "https://en.wikipedia.org/wiki/Quantum_Widgets",
    summary: "A local article about quantum widgets.",
    markdown: "# " + title + "\n\nQuantum widgets are indexed locally.",
    images: [],
  });

  const view = render(App, { fetch: emptyWikiFetch });
  expect(view.text()).toContain("Wikipedia SearchIndex");
  const field = view.find("search");
  expect(field).not.toBeNull();
  const payload = { value: "quantum widgets " + suffix, selection: { start: 0, end: 0 } };
  dispatch(field, "input", payload);
  dispatch(view.find("search"), "submit", payload);
  await settle();
  view.refresh();
  expect(view.text()).toContain("1 result");

  const rows = view.materializeList("results-list", 0, 1);
  expect(rows.length).toBe(1);
  expect(rows[0].text).toContain(title);
  dispatch(rows[0], "click");
  await settle();
  view.refresh();
  expect(view.text()).toContain("Quantum widgets are indexed locally.");
  expect(view.find("back")).not.toBeNull();
  dispatch(view.find("back"), "click");
  expect(view.text()).toContain("1 result");

  dispatch(view.find("search"), "input", { value: "", selection: { start: 0, end: 0 } });
  view.refresh();
  expect(view.text()).toContain("Type a topic and press Enter");
  expect(view.text()).not.toContain("1 result");
});
