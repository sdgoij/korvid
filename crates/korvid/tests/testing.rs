//! The headless JS test runner (`korvid::testing`): test modules, the
//! `"korvid/test"` module's `test`/`expect`/`render`/`dispatch` surface, and
//! host extensions reaching tests.

use korvid::slag::JsValue;
use korvid::testing::{TestReport, format_report, run_tests, run_tests_with_filter};
use korvid::{Bundle, FsCapability, HostBuilder};

fn bundle_with(tests: &[(&str, &str)]) -> Bundle {
    let mut bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", "export default function main(app) {}\n")
        .with_fs(FsCapability::Disabled);
    for (path, source) in tests {
        bundle = bundle.add_source(*path, *source);
    }
    bundle
}

fn run(bundle: &Bundle, host: HostBuilder) -> Result<TestReport, String> {
    run_tests(bundle, host).map_err(|error| error.to_string())
}

fn run_filtered(bundle: &Bundle, host: HostBuilder, filter: &str) -> Result<TestReport, String> {
    run_tests_with_filter(bundle, host, Some(filter)).map_err(|error| error.to_string())
}

const COMPONENT_TESTS: &str = r#"
import { div, useEffect, useState } from "korvid";
import { dispatch, expect, render, test } from "korvid/test";

function Counter() {
  const [count, setCount] = useState(0);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    setReady(true);
  }, []);
  return div()
    .id("root")
    .child("ready=" + ready)
    .child("count=" + count)
    .child(div().id("increment").child("+").onClick(() => setCount((n) => n + 1)));
}

function Greeting(props) {
  return div().id("greeting").child("hello " + props.name);
}

function Scroller() {
  const [delta, setDelta] = useState("none");
  return div()
    .id("scroll")
    .child(delta)
    .onScroll((event) => setDelta(event.deltaX + "," + event.deltaY));
}

test("renders, settles effects and dispatches clicks", () => {
  const view = render(Counter);
  expect(view.text()).toBe("ready=truecount=0+");
  const root = view.find("root");
  expect(root).not.toBeNull();
  expect(root.find("increment").text).toBe("+");
  const button = view.find("increment");
  expect(button).not.toBeNull();
  dispatch(button, "click");
  expect(view.text()).toBe("ready=truecount=1+");
  dispatch(button, "click");
  expect(view.find("root").text).toContain("count=2");
  expect(view.json().type).toBe("div");
});

test("passes props to the root component", () => {
  const view = render(Greeting, { name: "korvid" });
  expect(view.find("greeting").text).toBe("hello korvid");
  expect(view.root().id).toBe("greeting");
});

test("dispatch payloads reach handlers and missing handlers throw", () => {
  const view = render(Scroller);
  const scroll = view.find("scroll");
  expect(scroll).not.toBeNull();
  dispatch(scroll, "scroll", {
    position: { x: 0, y: 0 },
    deltaX: 3,
    deltaY: 4,
    modifiers: { alt: false, control: false, shift: false, platform: false, function: false },
  });
  expect(view.find("scroll").text).toBe("3,4");
  let message = "";
  try {
    dispatch(view.find("scroll"), "click");
  } catch (error) {
    message = String(error.message || error);
  }
  expect(message).toContain('no "click" handler');
});

test("matchers and negation work", () => {
  expect(1).not.toBe(2);
  expect({ a: [1, { b: true }] }).toEqual({ a: [1, { b: true }] });
  expect("hello").toContain("ell");
  expect("hello").toMatch(/^h/);
  expect([1, { two: 2 }]).toContain({ two: 2 });
  expect(null).toBeNull();
  expect(undefined).toBeUndefined();
  expect("x").toBeDefined();
  expect(true).toBeTruthy();
  expect(0).toBeFalsy();
  let message = "";
  try {
    expect({ a: 1 }).toEqual({ a: 2 });
  } catch (error) {
    message = String(error.message || error);
  }
  expect(message).toContain("to equal");
  expect(message).toContain("{\"a\":2}");
});
"#;

#[test]
fn renders_components_dispatches_events_and_checks_expectations() -> Result<(), String> {
    let report = run(
        &bundle_with(&[("tests/counter.test.js", COMPONENT_TESTS)]),
        HostBuilder::new(),
    )?;
    assert_eq!(report.files, 1);
    assert_eq!(report.total(), 4, "{}", format_report(&report));
    assert_eq!(report.failed(), 0, "{}", format_report(&report));
    assert_eq!(report.passed(), 4);
    Ok(())
}

const LIST_TESTS: &str = r#"
import { div, h, uniformList, useState } from "korvid";
import { dispatch, expect, render, test } from "korvid/test";

function Row(props) {
  const [clicks, setClicks] = useState(0);
  return div()
    .id("row-" + props.index)
    .child("row " + props.index + " clicks " + clicks)
    .onClick(() => setClicks((n) => n + 1));
}

function App() {
  return div()
    .id("root")
    .child(
      uniformList()
        .id("rows")
        .h(100)
        .count(500)
        .renderItem((index) => h(Row, { index })),
    );
}

test("materializeList renders a virtualized range and dispatches into items", () => {
  const view = render(App);
  const list = view.find("rows");
  expect(list).not.toBeNull();
  expect(list.type).toBe("uniformList");
  expect(list.children).toEqual([]);
  const items = view.materializeList("rows", 10, 12);
  expect(items.length).toBe(2);
  expect(items[0].id).toBe("row-10");
  expect(items[0].text).toBe("row 10 clicks 0");
  expect(items[1].id).toBe("row-11");
  expect(items[0].find("row-10")).not.toBeNull();
  dispatch(items[0], "click");
  const again = view.materializeList("rows", 10, 11);
  expect(again[0].text).toBe("row 10 clicks 1");
});

test("materializeList defaults to all items and validates arguments", () => {
  function Small() {
    return uniformList()
      .id("small")
      .count(3)
      .renderItem((index) => div().child("item " + index));
  }
  const view = render(Small);
  const items = view.materializeList("small");
  expect(items.length).toBe(3);
  expect(items[2].text).toBe("item 2");
  let message = "";
  try {
    view.materializeList("missing");
  } catch (error) {
    message = String(error.message || error);
  }
  expect(message).toContain('is not in the rendered tree');
  message = "";
  try {
    view.materializeList("small", 2, 1);
  } catch (error) {
    message = String(error.message || error);
  }
  expect(message).toContain("start must not exceed end");
  message = "";
  try {
    view.materializeList("small", 0, 4);
  } catch (error) {
    message = String(error.message || error);
  }
  expect(message).toContain("end must not exceed count 3");
});

test("materializeList rejects non-list elements", () => {
  function Plain() {
    return div().id("plain").child("not a list");
  }
  const view = render(Plain);
  let message = "";
  try {
    view.materializeList("plain");
  } catch (error) {
    message = String(error.message || error);
  }
  expect(message).toContain("is not a uniformList");
});
"#;

#[test]
fn materializes_virtualized_list_items_in_tests() -> Result<(), String> {
    let report = run(&bundle_with(&[("tests/list.test.js", LIST_TESTS)]), HostBuilder::new())?;
    assert_eq!(report.total(), 3, "{}", format_report(&report));
    assert_eq!(report.failed(), 0, "{}", format_report(&report));
    Ok(())
}

#[test]
fn reports_failures_and_keeps_running_other_tests_and_files() -> Result<(), String> {
    let bundle = bundle_with(&[
        (
            "tests/one.test.js",
            r#"
import { expect, test } from "korvid/test";
test("passes", () => { expect(1).toBe(1); });
test("fails", () => { expect(1).toBe(2); });
"#,
        ),
        (
            "tests/two.test.mjs",
            r#"
import { expect, test } from "korvid/test";
test("throws", () => { throw new Error("boom"); });
test("also passes", () => { expect("a").not.toBe("b"); });
"#,
        ),
    ]);
    let report = run(&bundle, HostBuilder::new())?;
    assert_eq!(report.files, 2);
    assert_eq!(report.total(), 4);
    assert_eq!(report.passed(), 2);
    assert_eq!(report.failed(), 2);
    let names: Vec<&str> = report.results.iter().map(|result| result.name.as_str()).collect();
    assert_eq!(names, ["passes", "fails", "throws", "also passes"]);
    assert!(
        report.results[1].message.contains("expected 1 to be 2"),
        "{}",
        report.results[1].message
    );
    assert!(
        report.results[2].message.contains("boom"),
        "{}",
        report.results[2].message
    );
    let text = format_report(&report);
    assert!(text.contains("PASS tests/one.test.js > passes"), "{text}");
    assert!(text.contains("FAIL tests/one.test.js > fails"), "{text}");
    assert!(text.contains("FAIL tests/two.test.mjs > throws"), "{text}");
    assert!(text.contains("PASS tests/two.test.mjs > also passes"), "{text}");
    assert!(text.contains("4 tests in 2 files: 2 passed, 2 failed"), "{text}");
    Ok(())
}

#[test]
fn reports_module_load_failures_as_test_failures() -> Result<(), String> {
    let bundle = bundle_with(&[
        ("tests/syntax.test.js", "export default ;"),
        ("tests/missing.test.js", "import { x } from \"./nope.js\";\n"),
        (
            "tests/ok.test.js",
            "import { test } from \"korvid/test\";\ntest(\"still runs\", () => {});\n",
        ),
    ]);
    let report = run(&bundle, HostBuilder::new())?;
    assert_eq!(report.files, 3);
    assert_eq!(report.total(), 3);
    assert_eq!(report.passed(), 1);
    assert_eq!(report.failed(), 2);
    assert_eq!(report.results[0].file, "tests/syntax.test.js");
    assert_eq!(report.results[0].name, "(load)");
    assert!(
        report.results[0].message.contains("tests/syntax.test.js"),
        "{}",
        report.results[0].message
    );
    assert_eq!(report.results[1].name, "(load)");
    assert!(!report.results[1].message.is_empty());
    assert_eq!(report.results[2].name, "still runs");
    assert!(report.results[2].passed);
    Ok(())
}

#[test]
fn async_tests_wait_for_microtasks() -> Result<(), String> {
    let bundle = bundle_with(&[(
        "tests/async.test.js",
        r#"
import { expect, test } from "korvid/test";
test("awaits", async () => {
  await Promise.resolve();
  expect(1).toBe(1);
});
test("rejects through expect", async () => {
  await Promise.resolve();
  expect(1).toBe(2);
});
"#,
    )]);
    let report = run(&bundle, HostBuilder::new())?;
    assert_eq!(report.total(), 2, "{}", format_report(&report));
    assert_eq!(report.passed(), 1, "{}", format_report(&report));
    assert_eq!(report.failed(), 1, "{}", format_report(&report));
    assert!(report.results[0].passed);
    assert!(
        report.results[1].message.contains("expected 1 to be 2"),
        "{}",
        report.results[1].message
    );
    Ok(())
}

#[test]
fn host_globals_modules_and_hooks_reach_tests() -> Result<(), String> {
    let mut host = HostBuilder::new();
    host.register_fn("native_value", 0, |_call| Ok(JsValue::string("native")))?;
    host.register_module("native_mod", |module| {
        module.export_fn("twice", 1, |call| {
            let value = call.arg(0).and_then(|argument| argument.as_number()).unwrap_or(0.0);
            Ok(JsValue::number(value * 2.0))
        })?;
        Ok(())
    })?;
    host.on_launch(|context| {
        context
            .set_global("hook_value", JsValue::string("hook"))
            .map_err(|error| error.message.clone())
    })?;
    let bundle = bundle_with(&[(
        "tests/host.test.js",
        r#"
import { div } from "korvid";
import { expect, render, test } from "korvid/test";
import { twice } from "native_mod";

function View() {
  return div().id("v").child(native_value() + "/" + twice(21) + "/" + hook_value);
}

test("host extensions are available", () => {
  const view = render(View);
  expect(view.find("v").text).toBe("native/42/hook");
});
"#,
    )]);
    let report = run(&bundle, host)?;
    assert_eq!(report.total(), 1, "{}", format_report(&report));
    assert_eq!(report.failed(), 0, "{}", format_report(&report));
    Ok(())
}

#[test]
fn filters_select_matching_test_names_or_files_case_insensitively() -> Result<(), String> {
    let bundle = bundle_with(&[
        (
            "tests/alpha.test.js",
            r#"
import { expect, test } from "korvid/test";
test("keeps the counter", () => { expect(1).toBe(1); });
test("drops the other", () => { expect(1).toBe(2); });
"#,
        ),
        (
            "tests/beta.test.js",
            r#"
import { expect, test } from "korvid/test";
test("keeps only this", () => { expect(2).toBe(2); });
"#,
        ),
    ]);
    let report = run_filtered(&bundle, HostBuilder::new(), "KEEPS")?;
    assert_eq!(report.total(), 2, "{}", format_report(&report));
    assert_eq!(report.failed(), 0, "{}", format_report(&report));
    assert_eq!(report.files, 2, "both files contributed a match");
    assert!(report.results.iter().all(|result| result.name.contains("keeps")));

    let by_name = run_filtered(&bundle, HostBuilder::new(), "counter")?;
    assert_eq!(by_name.total(), 1, "{}", format_report(&by_name));
    assert_eq!(by_name.results[0].file, "tests/alpha.test.js");
    assert_eq!(by_name.files, 1);

    let by_file = run_filtered(&bundle, HostBuilder::new(), "beta.test")?;
    assert_eq!(by_file.total(), 1, "{}", format_report(&by_file));
    assert_eq!(by_file.results[0].name, "keeps only this");
    assert_eq!(by_file.files, 1);

    let none = run_filtered(&bundle, HostBuilder::new(), "missing")?;
    assert_eq!(none.total(), 0, "{}", format_report(&none));
    assert_eq!(none.files, 0);
    Ok(())
}

#[test]
fn a_bundle_without_test_modules_has_an_empty_report() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", "export default function main(app) {}\n")
        .with_fs(FsCapability::Disabled);
    let report = run(&bundle, HostBuilder::new())?;
    assert_eq!(report, TestReport::default());
    Ok(())
}
