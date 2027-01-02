//! Headless tests for the `"korvid/dom"` compatibility layer (ADR 030,
//! `docs/dom-layer.md` task 2): the host bridge, JS wrappers, per-realm host
//! state, the `<style>` cascade, synchronous layout readback with batched
//! passes, the paint display list, DOM event dispatch and realm teardown.

use korvid::{Bundle, Headless, RunnerError};
use serde_json::Value;

fn parse(json: &str) -> Value {
    match serde_json::from_str(json) {
        Ok(value) => value,
        Err(error) => panic!("tree is not valid JSON: {error}: {json}"),
    }
}

fn texts(tree: &Value) -> Vec<String> {
    match tree["children"].as_array() {
        Some(children) => children.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        None => Vec::new(),
    }
}

fn launch(source: &str) -> Result<Headless, RunnerError> {
    Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", source))
}

fn lines(source: &str) -> Vec<String> {
    let app = launch(source).unwrap_or_else(|error| panic!("launch failed: {error}"));
    let tree = parse(&app.render(1).unwrap_or_else(|error| panic!("render failed: {error}")));
    texts(&tree)
}

const OPT_OUT_APP: &str = r##"
import { div } from "korvid";

export default async function main(app) {
  const out = [
    "document=" + typeof document,
    "window=" + typeof globalThis.window,
    "getComputedStyle=" + typeof globalThis.getComputedStyle,
  ];
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##;

#[test]
fn importing_korvid_dom_is_the_opt_in_boundary() {
    assert_eq!(
        lines(OPT_OUT_APP),
        vec!["document=undefined", "window=undefined", "getComputedStyle=undefined"]
    );

    let installed = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [
    "document=" + typeof document,
    "window=" + typeof window,
    "getComputedStyle=" + typeof getComputedStyle,
    "doc=" + document.nodeType + ":" + document.nodeName,
    "html=" + document.documentElement.tagName + ":" + document.documentElement.nodeType,
    "htmlLocal=" + document.documentElement.localName + ":" + document.documentElement.nodeName,
    "head=" + document.head.tagName,
    "body=" + document.body.tagName,
    "htmlParent=" + document.documentElement.parentNode.nodeName,
    "htmlConnected=" + document.documentElement.isConnected,
    "classes=" + [
      typeof Node,
      typeof Element,
      typeof HTMLElement,
      typeof Text,
      typeof Comment,
      typeof Document,
      typeof DOMException,
    ].join(","),
    "alias=" + (HTMLElement === Element),
    "instanceof=" + [
      document.documentElement instanceof Element,
      document instanceof Document,
      document.body instanceof Node,
      document.createTextNode("x") instanceof Text,
      document.createComment("x") instanceof Comment,
    ].join(","),
    "defaultView=" + (document.defaultView === window),
    "windowDocument=" + (window.document === document),
    "viewport=" + window.innerWidth + "x" + window.innerHeight,
  ];
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert_eq!(
        installed,
        vec![
            "document=object",
            "window=object",
            "getComputedStyle=function",
            "doc=9:#document",
            "html=HTML:1",
            "htmlLocal=html:html",
            "head=HEAD",
            "body=BODY",
            "htmlParent=#document",
            "htmlConnected=true",
            "classes=function,function,function,function,function,function,function",
            "alias=true",
            "instanceof=true,true,true,true,true",
            "defaultView=true",
            "windowDocument=true",
            "viewport=800x600",
        ],
        "the module must install the DOM globals and the initial document tree"
    );
}

#[test]
fn tree_mutations_wrappers_and_named_errors() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const root = document.createElement("div");
  root.id = "root";
  const a = document.createElement("span");
  const b = document.createElement("strong");
  const text = document.createTextNode("hello");
  root.appendChild(a);
  a.appendChild(text);
  root.insertBefore(b, a);
  eq("childrenOrder", root.children.map((element) => element.tagName).join(","), "STRONG,SPAN");
  eq("childNodesCount", root.childNodes.length, 2);
  eq("childElementCount", root.childElementCount, 2);
  eq("firstChild", root.firstChild, b);
  eq("lastChild", root.lastChild, a);
  eq("firstElementChild", root.firstElementChild, b);
  eq("lastElementChild", root.lastElementChild, a);
  eq("parentIdentity", a.parentNode, root);
  eq("parentCached", a.parentNode === a.parentNode, true);
  eq("parentElementIdentity", a.parentElement, root);
  eq("nextSibling", b.nextSibling, a);
  eq("previousSibling", a.previousSibling, b);
  eq("nextElementSibling", b.nextElementSibling, a);
  eq("previousElementSibling", a.previousElementSibling, b);
  eq("textParent", text.parentNode, a);
  eq("rootTextContent", root.textContent, "hello");
  eq("textData", text.data, "hello");
  eq("textLength", text.length, 5);
  eq("textNodeType", text.nodeType, 3);
  eq("textNodeName", text.nodeName, "#text");
  eq("commentNodeType", document.createComment("note").nodeType, 8);
  eq("commentNodeName", document.createComment("note").nodeName, "#comment");
  eq("connectedBefore", root.isConnected, false);
  document.body.appendChild(root);
  eq("connectedAfter", root.isConnected, true);
  eq("bodyText", document.body.textContent, "hello");
  eq("containsSelf", root.contains(root), true);
  eq("containsDescendant", root.contains(text), true);
  eq("containsDocument", document.contains(root), true);
  eq("containsReverse", text.contains(root), false);
  root.appendChild(a);
  eq("movedOrder", root.children.map((element) => element.tagName).join(","), "STRONG,SPAN");
  eq("movedNoDuplicate", root.childNodes.length, 2);
  root.insertBefore(text, b);
  eq("insertBeforeFirst", root.firstChild, text);
  root.removeChild(b);
  eq("removedChildren", root.children.length, 1);
  eq("removedParentNull", b.parentNode, null);
  eq("removedNotConnected", b.isConnected, false);
  eq("removeOnDetached", b.remove(), undefined);
  const c = document.createElement("em");
  const returned = root.replaceChild(c, a);
  eq("replaceReturnsOld", returned, a);
  eq("replaceInPlace", root.children[0], c);
  eq("replacedParentNull", a.parentNode, null);
  c.remove();
  eq("removeDetaches", c.parentNode, null);
  eq("removeNotConnected", c.isConnected, false);
  root.appendChild(a);
  eq("reattachedIdentity", root.children[0], a);
  root.appendChild(document.createTextNode("x"));
  root.textContent = "only";
  eq("textContentSet", root.textContent, "only");
  eq("textContentSetCount", root.childNodes.length, 1);
  eq("textContentSetNodeType", root.firstChild.nodeType, 3);
  root.textContent = "";
  eq("textContentClearedCount", root.childNodes.length, 0);
  eq("textContentCleared", root.textContent, "");
  const dataNode = document.createTextNode("abc");
  dataNode.textContent = "xyz";
  eq("textContentOnText", dataNode.data, "xyz");
  dataNode.data = "def";
  eq("dataSetter", dataNode.data, "def");
  eq("nodeValue", dataNode.nodeValue, "def");

  const ancestor = document.createElement("div");
  const child = document.createElement("div");
  ancestor.appendChild(child);
  let hierarchyName = "none";
  try {
    child.appendChild(ancestor);
  } catch (error) {
    hierarchyName = error.name;
  }
  eq("hierarchyName", hierarchyName, "HierarchyRequestError");
  let hierarchyIsException = false;
  try {
    child.appendChild(ancestor);
  } catch (error) {
    hierarchyIsException = error instanceof DOMException && error instanceof Error;
  }
  eq("hierarchyException", hierarchyIsException, true);

  const other = document.createElement("div");
  let notFoundName = "none";
  try {
    root.removeChild(other);
  } catch (error) {
    notFoundName = error.name;
  }
  eq("notFoundName", notFoundName, "NotFoundError");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const rootElement = div();
    for (const line of out) rootElement.child(line);
    return rootElement;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "tree test failed: {out:#?}"
    );
    let names: Vec<&str> = out.iter().filter_map(|line| line.split('=').next()).collect();
    for expected in [
        "childrenOrder",
        "childNodesCount",
        "parentIdentity",
        "parentCached",
        "textContentSet",
        "textContentCleared",
        "hierarchyName",
        "hierarchyException",
        "notFoundName",
        "reattachedIdentity",
    ] {
        assert!(names.contains(&expected), "missing assertion `{expected}` in {out:?}");
    }
}

#[test]
fn attributes_classes_and_inline_style_round_trip() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const element = document.createElement("div");
  element.id = "app";
  eq("idAttribute", element.getAttribute("id"), "app");
  eq("idProperty", element.id, "app");
  eq("idMissing", document.createElement("div").id, "");
  element.className = "panel lifted";
  eq("className", element.className, "panel lifted");
  eq("classAttribute", element.getAttribute("class"), "panel lifted");
  const list = element.classList;
  eq("classListCached", element.classList === element.classList, true);
  eq("classListLength", list.length, 2);
  eq("classListContains", list.contains("panel"), true);
  list.add("active", "panel");
  eq("classListAdd", list.toString(), "panel lifted active");
  eq("classListItem", list.item(1), "lifted");
  eq("classListItemOutOfRange", list.item(9), null);
  eq("classListToggleOn", list.toggle("open"), true);
  eq("classListToggleOff", list.toggle("open"), false);
  eq("classListToggleForce", list.toggle("forced", true), true);
  eq("classListReplace", list.replace("lifted", "raised"), true);
  eq("classListReplaceMiss", list.replace("missing", "x"), false);
  list.remove("active");
  eq("classListRemove", list.toString(), "panel raised forced");
  eq("classListIterable", [...list].join("|"), "panel|raised|forced");
  let invalidToken = "none";
  try {
    list.add("bad token");
  } catch (error) {
    invalidToken = error.name;
  }
  eq("classListInvalidToken", invalidToken, "InvalidCharacterError");
  element.setAttribute("data-role", "main");
  eq("hasAttribute", element.hasAttribute("data-role"), true);
  eq("attributeNames", element.getAttributeNames().join(","), "id,class,data-role");
  eq("missingAttribute", element.getAttribute("missing"), null);
  eq("hasMissingAttribute", element.hasAttribute("missing"), false);
  element.removeAttribute("data-role");
  eq("removedAttribute", element.hasAttribute("data-role"), false);

  element.style.color = "red";
  eq("styleAttributeColor", element.getAttribute("style"), "color: red;");
  eq("stylePropertyColor", element.style.color, "red");
  element.style.setProperty("background-color", "blue");
  eq("styleGetPropertyValue", element.style.getPropertyValue("background-color"), "blue");
  eq("styleCamelRead", element.style.backgroundColor, "blue");
  eq("styleAttributeBoth", element.getAttribute("style"), "color: red; background-color: blue;");
  eq("styleRemoveProperty", element.style.removeProperty("background-color"), "blue");
  eq("styleAttributeAfterRemove", element.getAttribute("style"), "color: red;");
  eq("styleRemoveMissing", element.style.removeProperty("background-color"), "");
  element.style.cssText = "margin-top: 4px; padding-left: 8px;";
  eq("styleCssText", element.style.cssText, "margin-top: 4px; padding-left: 8px;");
  eq("styleCssTextAttribute", element.getAttribute("style"), "margin-top: 4px; padding-left: 8px;");
  element.style.marginTop = "6px";
  eq("styleCamelSetterValue", element.style.getPropertyValue("margin-top"), "6px");
  element.setAttribute("style", "not-a-real-property: 3px; color: green !important;");
  eq("styleUnknownRoundTrips", element.style.getPropertyValue("not-a-real-property"), "3px");
  eq("styleImportantRoundTrips", element.style.getPropertyValue("color"), "green");
  eq("styleImportantSerialized", element.getAttribute("style"), "not-a-real-property: 3px; color: green !important;");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "attribute/class/style test failed: {out:#?}"
    );
    assert!(out.iter().any(|line| line.starts_with("styleCssText=")));
    assert!(out.iter().any(|line| line.starts_with("classListInvalidToken=")));
}

#[test]
fn style_elements_drive_the_cascade_and_specificity() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const style = document.createElement("style");
  style.textContent = "#app { color: red; } .panel { background-color: #00ff00; padding: 4px 8px; } div { color: blue; } .tint { color: green; }";
  document.head.appendChild(style);
  const panel = document.createElement("div");
  panel.id = "app";
  panel.className = "panel";
  const tinted = document.createElement("div");
  tinted.className = "tint";
  const plain = document.createElement("div");
  document.body.appendChild(panel);
  document.body.appendChild(tinted);
  document.body.appendChild(plain);

  const computed = getComputedStyle(panel);
  eq("computedColor", computed.getPropertyValue("color"), "rgb(255, 0, 0)");
  eq("computedBackground", computed.getPropertyValue("background-color"), "rgb(0, 255, 0)");
  eq("computedPaddingTop", computed.getPropertyValue("padding-top"), "4px");
  eq("computedPaddingRight", computed.getPropertyValue("padding-right"), "8px");
  eq("computedPaddingLeft", computed.getPropertyValue("padding-left"), "8px");
  eq("computedDisplay", computed.getPropertyValue("display"), "block");
  eq("computedUnknownProperty", computed.getPropertyValue("box-shadow"), "");
  eq("computedIdSpecificity", getComputedStyle(panel).getPropertyValue("color"), "rgb(255, 0, 0)");
  eq("computedClassSpecificity", getComputedStyle(tinted).getPropertyValue("color"), "rgb(0, 128, 0)");
  eq("computedTagSpecificity", getComputedStyle(plain).getPropertyValue("color"), "rgb(0, 0, 255)");
  panel.style.color = "white";
  eq("inlineOverride", getComputedStyle(panel).getPropertyValue("color"), "rgb(255, 255, 255)");
  panel.style.removeProperty("color");
  eq("inlineRemoved", getComputedStyle(panel).getPropertyValue("color"), "rgb(255, 0, 0)");

  eq("querySelector", document.querySelector("#app"), panel);
  eq("querySelectorAll", document.querySelectorAll("div").length, 3);
  eq("matches", panel.matches("#app"), true);
  eq("matchesFalse", panel.matches(".missing"), false);
  eq("findById", document.getElementById("app"), panel);
  eq("getElementsByTagName", document.getElementsByTagName("div").length, 3);
  eq("getElementsByTagNameStar", document.getElementsByTagName("*").length > 3, true);
  let badSelector = "none";
  try {
    document.querySelector("div:hover");
  } catch (error) {
    badSelector = error.name;
  }
  eq("invalidSelector", badSelector, "SyntaxError");
  let badMatches = "none";
  try {
    panel.matches("div:hover");
  } catch (error) {
    badMatches = error.name;
  }
  eq("invalidMatchesSelector", badMatches, "SyntaxError");
  document.title = "DOM layer";
  eq("title", document.title, "DOM layer");
  const titleElement = document.head.querySelector("title");
  eq("titleElement", titleElement !== null && titleElement.tagName === "TITLE", true);

  style.textContent = "div { color: blue; } .panel { background-color: rgb(1, 2, 3); }";
  eq("rebuiltBackground", getComputedStyle(panel).getPropertyValue("background-color"), "rgb(1, 2, 3)");
  eq("rebuiltColor", getComputedStyle(panel).getPropertyValue("color"), "rgb(0, 0, 255)");
  style.remove();
  eq("removedStyleBackground", getComputedStyle(panel).getPropertyValue("background-color"), "rgba(0, 0, 0, 0)");
  eq("removedStyleColor", getComputedStyle(panel).getPropertyValue("color"), "rgb(0, 0, 0)");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "cascade test failed: {out:#?}"
    );
    assert!(out.iter().any(|line| line.starts_with("removedStyleColor=")));
}

#[test]
fn layout_reads_flush_synchronously_and_batch_to_one_pass() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const rect = (element) => {
    const box = element.getBoundingClientRect();
    return [box.x, box.y, box.width, box.height].join(",");
  };
  const layoutPasses = () => JSON.parse(globalThis.__korvid.domLayoutPasses()).passes;

  setViewport(720, 520);
  eq("viewportWidth", window.innerWidth, 720);
  eq("viewportHeight", window.innerHeight, 520);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; padding: 0; height: 100%; }",
    "#shell { display: flex; flex-direction: column; width: 100%; height: 100%; }",
    "#titlebar { height: 32px; width: 100%; background-color: #112233; }",
    "#workspace { display: flex; flex-direction: row; flex-grow: 1; width: 100%; }",
    "#sidebar { width: 200px; height: 100%; background-color: #223344; }",
    "#content { flex-grow: 1; height: 100%; background-color: #334455; }",
    "#statusbar { height: 24px; width: 100%; background-color: #445566; }",
  ].join("\n");
  document.head.appendChild(style);
  const shell = document.createElement("div");
  shell.id = "shell";
  const titlebar = document.createElement("div");
  titlebar.id = "titlebar";
  const workspace = document.createElement("div");
  workspace.id = "workspace";
  const sidebar = document.createElement("div");
  sidebar.id = "sidebar";
  const content = document.createElement("div");
  content.id = "content";
  const statusbar = document.createElement("div");
  statusbar.id = "statusbar";
  workspace.appendChild(sidebar);
  workspace.appendChild(content);
  shell.appendChild(titlebar);
  shell.appendChild(workspace);
  shell.appendChild(statusbar);
  document.body.appendChild(shell);

  const before = layoutPasses();
  eq("titlebar", rect(titlebar), "0,0,720,32");
  eq("workspace", rect(workspace), "0,32,720,464");
  eq("sidebar", rect(sidebar), "0,32,200,464");
  eq("content", rect(content), "200,32,520,464");
  eq("statusbar", rect(statusbar), "0,496,720,24");
  const afterReads = layoutPasses();
  eq("onePassForBatch", afterReads - before, 1);
  eq("secondReadSameBounds", rect(statusbar), "0,496,720,24");
  const afterSecondRead = layoutPasses();
  eq("secondReadFree", afterSecondRead - afterReads, 0);

  sidebar.style.width = "240px";
  eq("mutatedSidebar", rect(sidebar), "0,32,240,464");
  eq("mutatedContent", rect(content), "240,32,480,464");
  eq("offsetWidth", sidebar.offsetWidth, 240);
  eq("offsetHeight", sidebar.offsetHeight, 464);
  eq("offsetLeft", content.offsetLeft, 240);
  const afterMutation = layoutPasses();
  eq("mutationCostsOnePass", afterMutation - afterSecondRead, 1);
  const flushed = JSON.parse(globalThis.__korvid.domFlushLayout());
  eq("cleanFlushRan", flushed.ran, false);
  eq("cleanFlushNoPass", layoutPasses() - afterMutation, 0);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "layout test failed: {out:#?}"
    );
    for expected in [
        "onePassForBatch",
        "secondReadFree",
        "mutationCostsOnePass",
        "cleanFlushRan",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn paint_list_reads_back_fills_borders_text_and_clips() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "body { margin: 0; }",
    "#box { width: 200px; height: 100px; background-color: #112233; border-width: 4px;",
    "  border-style: solid; border-color: red; border-radius: 5px; overflow: hidden;",
    "  box-sizing: border-box; color: blue; font-size: 20px; }",
    "#inner { width: 50px; height: 40px; background-color: white; }",
  ].join("\n");
  document.head.appendChild(style);
  const box = document.createElement("div");
  box.id = "box";
  const inner = document.createElement("div");
  inner.id = "inner";
  box.appendChild(inner);
  box.appendChild(document.createTextNode("hi"));
  document.body.appendChild(box);

  const result = JSON.parse(globalThis.__korvid.domPaintList());
  eq("paintOk", result.ok, true);
  const items = result.items;
  eq("paintKinds", items.map((item) => item.kind).join(","), "fill,border,fill,text");
  const fill = items[0];
  eq("fillRect", fill.rect.join(","), "0,0,200,100");
  eq("fillColor", fill.color.join(","), "17,34,51,255");
  eq("fillRadius", fill.radius, 5);
  eq("fillClip", fill.clip, null);
  const border = items[1];
  eq("borderRect", border.rect.join(","), "0,0,200,100");
  eq("borderColor", border.color.join(","), "255,0,0,255");
  eq("borderWidths", border.widths.join(","), "4,4,4,4");
  eq("borderClip", border.clip, null);
  const innerFill = items[2];
  eq("innerRect", innerFill.rect.join(","), "4,4,50,40");
  eq("innerColor", innerFill.color.join(","), "255,255,255,255");
  eq("innerClip", innerFill.clip.join(","), "4,4,192,92");
  const textItem = items[3];
  eq("textContent", textItem.text, "hi");
  eq("textColor", textItem.color.join(","), "0,0,255,255");
  eq("textFontSize", textItem.style.fontSize, 20);
  eq("textFontWeight", textItem.style.fontWeight, 400);
  eq("textFontFamily", textItem.style.fontFamily, null);
  eq("textLineHeight", textItem.style.lineHeight, null);
  eq("textClip", textItem.clip.join(","), "4,4,192,92");
  eq("offsetWidth", box.offsetWidth, 200);
  eq("clientWidth", box.clientWidth, 192);
  eq("clientHeight", box.clientHeight, 92);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "paint test failed: {out:#?}"
    );
    for expected in [
        "paintKinds",
        "fillColor",
        "borderWidths",
        "innerClip",
        "textClip",
        "clientWidth",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn dispatch_event_runs_capture_target_and_bubble_phases() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const outer = document.createElement("div");
  outer.id = "outer";
  const target = document.createElement("div");
  target.id = "target";
  outer.appendChild(target);
  document.body.appendChild(outer);

  const log = [];
  let capturePhase = 0;
  let captureCurrent = false;
  let targetPhase = 0;
  let bubblePhase = 0;
  let bubbleCurrent = false;
  const docCapture = (event) => { log.push("doc-capture"); capturePhase = event.eventPhase; };
  const outerCapture = (event) => { log.push("outer-capture"); captureCurrent = event.currentTarget === outer; };
  const outerBubble = (event) => { log.push("outer-bubble"); bubblePhase = event.eventPhase; bubbleCurrent = event.currentTarget === outer; };
  const targetListener = (event) => { log.push("target"); targetPhase = event.eventPhase; };
  const docBubble = () => { log.push("doc-bubble"); };
  document.addEventListener("ping", docCapture, true);
  outer.addEventListener("ping", outerCapture, true);
  outer.addEventListener("ping", outerBubble);
  target.addEventListener("ping", targetListener);
  document.addEventListener("ping", docBubble);
  const event = new Event("ping", { bubbles: true, cancelable: true });
  const notCancelled = target.dispatchEvent(event);
  eq("order", log.join(","), "doc-capture,outer-capture,target,outer-bubble,doc-bubble");
  eq("notCancelled", notCancelled, true);
  eq("target", event.target, target);
  eq("currentTargetCleared", event.currentTarget, null);
  eq("phaseCleared", event.eventPhase, 0);
  eq("capturePhase", capturePhase, 1);
  eq("captureCurrent", captureCurrent, true);
  eq("targetPhase", targetPhase, 2);
  eq("bubblePhase", bubblePhase, 3);
  eq("bubbleCurrent", bubbleCurrent, true);
  eq("defaultPrevented", event.defaultPrevented, false);

  log.length = 0;
  const cancelTarget = (cancelEvent) => { log.push("target"); cancelEvent.preventDefault(); };
  target.addEventListener("c2", cancelTarget);
  const cancelEvent = new Event("c2", { bubbles: true, cancelable: true });
  eq("cancelResult", target.dispatchEvent(cancelEvent), false);
  eq("cancelPrevented", cancelEvent.defaultPrevented, true);

  log.length = 0;
  outer.addEventListener("nobubbles", () => { log.push("outer"); });
  target.addEventListener("nobubbles", () => { log.push("target"); });
  target.dispatchEvent(new Event("nobubbles", { bubbles: false }));
  eq("noBubble", log.join(","), "target");

  log.length = 0;
  target.addEventListener("once", () => { log.push("once"); }, { once: true });
  target.dispatchEvent(new Event("once"));
  target.dispatchEvent(new Event("once"));
  eq("onceFired", log.join(","), "once");

  log.length = 0;
  const removed = () => { log.push("removed"); };
  target.addEventListener("gone", removed);
  target.removeEventListener("gone", removed);
  target.dispatchEvent(new Event("gone"));
  eq("removedListener", log.join(","), "");

  log.length = 0;
  outer.addEventListener("stopper", () => { log.push("outer"); });
  target.addEventListener("stopper", (stopEvent) => { log.push("target"); stopEvent.stopPropagation(); });
  target.dispatchEvent(new Event("stopper", { bubbles: true }));
  eq("stopAtTarget", log.join(","), "target");

  log.length = 0;
  outer.addEventListener("stopcap", (stopEvent) => { log.push("outer-capture"); stopEvent.stopPropagation(); }, true);
  target.addEventListener("stopcap", () => { log.push("target"); });
  outer.addEventListener("stopcap", () => { log.push("outer-bubble"); });
  target.dispatchEvent(new Event("stopcap", { bubbles: true }));
  eq("stopInCapture", log.join(","), "outer-capture");

  log.length = 0;
  target.addEventListener("imm", (stopEvent) => { log.push("first"); stopEvent.stopImmediatePropagation(); });
  target.addEventListener("imm", () => { log.push("second"); });
  outer.addEventListener("imm", () => { log.push("outer"); });
  target.dispatchEvent(new Event("imm", { bubbles: true }));
  eq("stopImmediate", log.join(","), "first");

  let detail = null;
  target.addEventListener("detail", (custom) => { detail = custom.detail; });
  target.dispatchEvent(new CustomEvent("detail", { detail: 42, bubbles: true }));
  eq("customDetail", detail, 42);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "event test failed: {out:#?}"
    );
    for expected in [
        "order",
        "capturePhase",
        "targetPhase",
        "bubblePhase",
        "cancelPrevented",
        "noBubble",
        "onceFired",
        "stopInCapture",
        "stopImmediate",
        "customDetail",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

const FRESH_REALM_APP: &str = r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const marker = document.createElement("div");
  marker.id = "marker";
  document.body.appendChild(marker);
  const out = [
    "bodyChildren=" + document.body.children.length,
    "marker=" + (document.getElementById("marker") !== null),
    "title=" + document.title,
  ];
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##;

#[test]
fn teardown_and_a_second_realm_start_from_a_fresh_document() {
    let expected = vec!["bodyChildren=1", "marker=true", "title="];
    assert_eq!(lines(FRESH_REALM_APP), expected);
    assert_eq!(
        lines(FRESH_REALM_APP),
        expected,
        "a dropped realm must release its Dom; the next realm starts fresh"
    );
}

#[test]
fn unknown_node_handles_are_named_errors_not_panics() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const bounds = JSON.parse(globalThis.__korvid.domBounds("bogus"));
  eq("boundsOk", bounds.ok, false);
  eq("boundsName", bounds.error.name, "NotFoundError");
  eq("boundsMessageNamesHandle", bounds.error.message.includes("bogus"), true);
  const parent = JSON.parse(globalThis.__korvid.domParent("bogus"));
  eq("parentOk", parent.ok, false);
  eq("parentName", parent.error.name, "NotFoundError");
  const computed = JSON.parse(globalThis.__korvid.domComputedStyle("bogus"));
  eq("computedOk", computed.ok, false);
  eq("computedName", computed.error.name, "NotFoundError");
  const text = JSON.parse(globalThis.__korvid.domGetTextContent("bogus"));
  eq("textOk", text.ok, false);
  eq("textName", text.error.name, "NotFoundError");
  const appended = JSON.parse(globalThis.__korvid.domAppendChild("bogus", "also-bogus"));
  eq("appendOk", appended.ok, false);
  eq("appendName", appended.error.name, "NotFoundError");
  const viewport = JSON.parse(globalThis.__korvid.domDocument());
  eq("documentOk", viewport.ok, true);
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "stale handle test failed: {out:#?}"
    );
    assert!(out.iter().any(|line| line.starts_with("boundsMessageNamesHandle=")));
}

#[test]
fn element_from_point_hit_tests_the_dom_tree() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "body { margin: 0; }",
    "#root { position: relative; width: 200px; height: 100px; }",
    "#first { position: absolute; left: 0; top: 0; width: 100px; height: 100px; }",
    "#deep { width: 20px; height: 20px; }",
    "#third { position: absolute; left: 50px; top: 50px; width: 50px; height: 50px; }",
    "#second { position: absolute; left: 100px; top: 0; width: 100px; height: 100px; }",
    "#clipper { position: absolute; left: 200px; top: 0; width: 100px; height: 50px; overflow: hidden; }",
    "#tall { width: 40px; height: 200px; }",
    "#gone { display: none; position: absolute; left: 0; top: 0; width: 100px; height: 100px; }",
    "#unseen { visibility: hidden; position: absolute; left: 300px; top: 0; width: 30px; height: 30px; }",
    "#visible { visibility: visible; width: 10px; height: 10px; }",
  ].join("\n");
  document.head.appendChild(style);
  const make = (tag, id, parent) => {
    const element = document.createElement(tag);
    element.id = id;
    if (parent !== undefined) parent.appendChild(element);
    return element;
  };
  const root = make("div", "root", document.body);
  const first = make("div", "first", root);
  const deep = make("div", "deep", first);
  make("div", "third", root);
  make("div", "second", root);
  const clipper = make("div", "clipper", root);
  const tall = make("div", "tall", clipper);
  make("div", "gone", root);
  const unseen = make("div", "unseen", root);
  const visible = make("div", "visible", unseen);

  eq("deepWinsOverParent", document.elementFromPoint(10, 10), deep);
  eq("wrapperIdentity", document.elementFromPoint(10, 10), document.getElementById("deep"));
  eq("parentOutsideChild", document.elementFromPoint(30, 30), first);
  eq("lastPaintedSiblingWins", document.elementFromPoint(60, 60), document.getElementById("third"));
  eq("secondSibling", document.elementFromPoint(110, 10), document.getElementById("second"));
  eq("overflowingChildInsideClip", document.elementFromPoint(220, 20), tall);
  eq("clippedOutside", document.elementFromPoint(220, 80), document.body);
  eq("outsideEverything", document.elementFromPoint(350, 200), null);
  eq("displayNoneSkipped", document.elementFromPoint(10, 10), deep);
  eq("visibleDescendantOfHidden", document.elementFromPoint(305, 5), visible);
  eq("hiddenNodeSkipped", document.elementFromPoint(320, 20), document.body);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const view = div();
    for (const line of out) view.child(line);
    return view;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "elementFromPoint test failed: {out:#?}"
    );
    for expected in [
        "deepWinsOverParent",
        "wrapperIdentity",
        "lastPaintedSiblingWins",
        "overflowingChildInsideClip",
        "clippedOutside",
        "outsideEverything",
        "visibleDescendantOfHidden",
        "hiddenNodeSkipped",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn focus_blur_and_active_element_dispatch_focus_events() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const outer = document.createElement("div");
  outer.id = "outer";
  const field = document.createElement("div");
  field.id = "field";
  field.setAttribute("tabindex", "0");
  const other = document.createElement("div");
  other.id = "other";
  other.setAttribute("tabindex", "0");
  outer.appendChild(field);
  outer.appendChild(other);
  document.body.appendChild(outer);

  const log = [];
  document.addEventListener("focus", (event) => log.push("doc-capture-focus:" + event.target.id), true);
  document.addEventListener("blur", (event) => log.push("doc-capture-blur:" + event.target.id), true);
  field.addEventListener("focus", (event) => log.push("field-focus:" + event.bubbles + ":" + event.eventPhase));
  field.addEventListener("blur", () => log.push("field-blur"));
  other.addEventListener("focus", () => log.push("other-focus"));
  other.addEventListener("blur", () => log.push("other-blur"));

  eq("defaultIsBody", document.activeElement, document.body);
  field.focus();
  eq("fieldFocused", document.activeElement, field);
  eq("focusEvents", log.join(","), "doc-capture-focus:field,field-focus:false:2");
  log.length = 0;
  field.focus();
  eq("refocusIsQuiet", log.join(","), "");
  log.length = 0;
  other.focus();
  eq("blurBeforeFocus", log.join(","), "doc-capture-blur:field,field-blur,doc-capture-focus:other,other-focus");
  eq("otherFocused", document.activeElement, other);
  log.length = 0;
  other.blur();
  eq("blurReturnsToBody", document.activeElement, document.body);
  eq("blurEvents", log.join(","), "doc-capture-blur:other,other-blur");
  log.length = 0;
  field.blur();
  eq("inactiveBlurQuiet", log.join(","), "");
  eq("stillBody", document.activeElement, document.body);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const view = div();
    for (const line of out) view.child(line);
    return view;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "focus test failed: {out:#?}"
    );
    for expected in [
        "defaultIsBody",
        "focusEvents",
        "refocusIsQuiet",
        "blurBeforeFocus",
        "blurEvents",
        "inactiveBlurQuiet",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn host_dom_dispatch_routes_pointer_and_key_events() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const style = document.createElement("style");
  style.textContent = [
    "body { margin: 0; }",
    "#outer { width: 200px; height: 100px; }",
    "#field { width: 100px; height: 50px; }",
    "#other { position: absolute; left: 200px; top: 0; width: 100px; height: 100px; }",
  ].join("\n");
  document.head.appendChild(style);
  const outer = document.createElement("div");
  outer.id = "outer";
  const field = document.createElement("div");
  field.id = "field";
  field.setAttribute("tabindex", "0");
  const other = document.createElement("div");
  other.id = "other";
  other.setAttribute("tabindex", "0");
  outer.appendChild(field);
  document.body.appendChild(outer);
  document.body.appendChild(other);

  const send = (payload) => globalThis.__korvid_dom_dispatch(JSON.stringify(payload));
  const log = [];
  const record = (name) => () => log.push(name);
  document.addEventListener("mousedown", record("doc-capture"), true);
  outer.addEventListener("mousedown", record("outer-capture"), true);
  outer.addEventListener("mousedown", record("outer-bubble"));
  document.addEventListener("mousedown", record("doc-bubble"));
  let captured = null;
  field.addEventListener("mousedown", (event) => {
    log.push("field-target");
    captured = {
      x: event.clientX,
      y: event.clientY,
      offsetX: event.offsetX,
      offsetY: event.offsetY,
      button: event.button,
      detail: event.detail,
      shift: event.shiftKey,
      ctrl: event.ctrlKey,
      alt: event.altKey,
      meta: event.metaKey,
      target: event.target === field,
      bubbles: event.bubbles,
      cancelable: event.cancelable,
      type: event.type,
    };
  });
  field.addEventListener("focus", () => log.push("field-focus"));

  send({ kind: "mousedown", target: field._handle(), x: 50, y: 30, button: "left", clickCount: 1, modifiers: { shift: true } });
  eq("mouseOrder", log.join(","), "doc-capture,outer-capture,field-target,outer-bubble,doc-bubble,field-focus");
  eq(
    "mouseFields",
    [
      captured.x,
      captured.y,
      captured.offsetX,
      captured.offsetY,
      captured.button,
      captured.detail,
      captured.shift,
      captured.ctrl,
      captured.alt,
      captured.meta,
      captured.target,
      captured.bubbles,
      captured.cancelable,
      captured.type,
    ].join(","),
    "50,30,50,30,0,1,true,false,false,false,true,true,true,mousedown",
  );
  eq("focusAfterMousedown", document.activeElement, field);

  log.length = 0;
  const pointerLog = [];
  field.addEventListener("mouseup", (event) => pointerLog.push("mouseup:" + event.detail + ":" + event.button));
  field.addEventListener("click", (event) => pointerLog.push("click:" + event.detail + ":" + event.button));
  send({ kind: "mouseup", target: field._handle(), x: 50, y: 30, button: "left", clickCount: 2, modifiers: {} });
  eq("clickAfterMouseup", pointerLog.join(","), "mouseup:2:0,click:2:0");

  log.length = 0;
  document.addEventListener("mousemove", record("doc-capture-move"), true);
  document.addEventListener("mousemove", record("doc-bubble-move"));
  outer.addEventListener("mousemove", record("outer-move"));
  field.addEventListener("mousemove", (event) => {
    log.push("field-move");
    event.stopPropagation();
  });
  send({ kind: "mousemove", target: field._handle(), x: 10, y: 10, button: null, clickCount: 0, modifiers: {} });
  eq("stopPropagation", log.join(","), "doc-capture-move,field-move");

  log.length = 0;
  let clickPrevented = false;
  field.addEventListener("click", (event) => event.preventDefault());
  outer.addEventListener("click", (event) => {
    clickPrevented = event.defaultPrevented;
    log.push("outer-click");
  });
  send({ kind: "mouseup", target: field._handle(), x: 50, y: 30, button: "left", clickCount: 1, modifiers: {} });
  eq("clickBubbles", log.join(","), "outer-click");
  eq("preventDefaultVisible", clickPrevented, true);

  const blockFocus = (event) => event.preventDefault();
  other.addEventListener("mousedown", blockFocus);
  send({ kind: "mousedown", target: other._handle(), x: 250, y: 50, button: "left", clickCount: 1, modifiers: {} });
  eq("preventedMousedownKeepsFocus", document.activeElement, field);
  other.removeEventListener("mousedown", blockFocus);
  send({ kind: "mousedown", target: other._handle(), x: 250, y: 50, button: "left", clickCount: 1, modifiers: {} });
  eq("mousedownMovesFocusToTabindexTarget", document.activeElement, other);

  field.focus();
  log.length = 0;
  let keyInfo = null;
  document.addEventListener("keydown", record("doc-key-capture"), true);
  field.addEventListener("keydown", (event) => {
    keyInfo = [event.key, event.shiftKey, event.ctrlKey, event.bubbles, event.type].join(":");
    log.push("field-keydown");
  });
  outer.addEventListener("keydown", record("outer-key-bubble"));
  send({ kind: "keydown", target: field._handle(), key: "a", modifiers: { shift: true } });
  eq("keyOrder", log.join(","), "doc-key-capture,field-keydown,outer-key-bubble");
  eq("keyFields", keyInfo, "a:true:false:true:keydown");

  log.length = 0;
  let keyUpKey = null;
  field.addEventListener("keyup", (event) => {
    keyUpKey = event.key + ":" + event.type;
    log.push("field-keyup");
  });
  outer.addEventListener("keyup", record("outer-keyup-bubble"));
  send({ kind: "keyup", target: field._handle(), key: "a", modifiers: {} });
  eq("keyupOrder", log.join(","), "field-keyup,outer-keyup-bubble");
  eq("keyupFields", keyUpKey, "a:keyup");

  log.length = 0;
  send({ kind: "mousedown", target: null, x: 5, y: 5, button: "left", clickCount: 1, modifiers: {} });
  eq("nullTargetIgnored", log.join(","), "");

  eq("focusUnchangedByNullTarget", document.activeElement, field);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const view = div();
    for (const line of out) view.child(line);
    return view;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "host dispatch test failed: {out:#?}"
    );
    for expected in [
        "mouseOrder",
        "mouseFields",
        "focusAfterMousedown",
        "clickAfterMouseup",
        "stopPropagation",
        "preventDefaultVisible",
        "preventedMousedownKeepsFocus",
        "keyOrder",
        "keyFields",
        "keyupOrder",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn dom_view_is_a_leaf_descriptor_reexported_by_the_dom_module() {
    let app = launch(
        r##"
import { div } from "korvid";
import { domView } from "korvid/dom";

export default async function main(app) {
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () =>
    div().child(domView()).child("export=" + typeof domView),
  );
}
"##,
    )
    .unwrap_or_else(|error| panic!("launch failed: {error}"));
    let tree = parse(&app.render(1).unwrap_or_else(|error| panic!("render failed: {error}")));
    assert_eq!(tree["children"][0]["type"], "dom", "domView() descriptor: {tree}");
    assert!(tree["children"][0]["id"].as_str().is_some_and(|id| !id.is_empty()));
    assert_eq!(tree["children"][1], "export=function");
}

#[test]
fn custom_properties_resolve_and_inherit_through_the_js_api() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const style = document.createElement("style");
  style.textContent = [
    "#outer { --color: red; --pad: 4px 8px; --alias: var(--color); color: var(--alias); padding: var(--pad); }",
    "#inner { --color: green; color: var(--color); }",
    "#cased { --Foo: 1px; --foo: 2px; width: var(--Foo); height: var(--foo); }",
    "#missing { color: red; color: var(--nope); background-color: var(--nope, #010203); }",
    "#cycle { --a: var(--b); --b: var(--a); color: var(--a, blue); }",
    "#important { --color: red !important; --color: blue; color: var(--color); }",
  ].join("\n");
  document.head.appendChild(style);
  const make = (id, parent) => {
    const element = document.createElement("div");
    element.id = id;
    parent.appendChild(element);
    return element;
  };
  const outer = make("outer", document.body);
  const inner = make("inner", outer);
  const cased = make("cased", document.body);
  const missing = make("missing", document.body);
  const cycle = make("cycle", document.body);
  const important = make("important", document.body);

  eq("computedColor", getComputedStyle(outer).getPropertyValue("color"), "rgb(255, 0, 0)");
  eq("customMap", getComputedStyle(outer).getPropertyValue("--color"), "red");
  eq("customAlias", getComputedStyle(outer).getPropertyValue("--alias"), "red");
  eq("customShorthandTop", getComputedStyle(outer).getPropertyValue("padding-top"), "4px");
  eq("customShorthandRight", getComputedStyle(outer).getPropertyValue("padding-right"), "8px");
  eq("customInherit", getComputedStyle(inner).getPropertyValue("--pad"), "4px 8px");
  eq("customOverride", getComputedStyle(inner).getPropertyValue("color"), "rgb(0, 128, 0)");
  eq(
    "customCaseSensitive",
    getComputedStyle(cased).getPropertyValue("width") + "," + getComputedStyle(cased).getPropertyValue("height"),
    "1px,2px",
  );
  eq(
    "customCaseLookup",
    getComputedStyle(cased).getPropertyValue("--Foo") + "," + getComputedStyle(cased).getPropertyValue("--foo"),
    "1px,2px",
  );
  eq("customUnknown", getComputedStyle(cased).getPropertyValue("--nope"), "");
  eq("customUnset", getComputedStyle(missing).getPropertyValue("color"), "rgb(0, 0, 0)");
  eq("customFallback", getComputedStyle(missing).getPropertyValue("background-color"), "rgb(1, 2, 3)");
  eq("customCycleFallback", getComputedStyle(cycle).getPropertyValue("color"), "rgb(0, 0, 255)");
  eq("customCycleInvalid", getComputedStyle(cycle).getPropertyValue("--a"), "");
  eq("customImportant", getComputedStyle(important).getPropertyValue("color"), "rgb(255, 0, 0)");

  // Inline custom properties round-trip through the style attribute and
  // propagate to descendants after the ancestor's custom property changes.
  outer.style.setProperty("--color", "purple");
  eq("inlineCustomRoundTrip", outer.style.getPropertyValue("--color"), "purple");
  eq("inlineCustomApplied", getComputedStyle(outer).getPropertyValue("color"), "rgb(128, 0, 128)");
  const reader = document.createElement("span");
  reader.id = "reader";
  outer.appendChild(reader);
  style.textContent += "\n#reader { color: var(--color); }";
  eq("descendantReadsUpdatedCustom", getComputedStyle(reader).getPropertyValue("color"), "rgb(128, 0, 128)");
  const inlineVar = make("inlinevar", outer);
  inlineVar.style.color = "var(--color)";
  eq("inlineVarResolves", getComputedStyle(inlineVar).getPropertyValue("color"), "rgb(128, 0, 128)");
  outer.style.removeProperty("--color");
  eq("inlineCustomRemoved", outer.style.getPropertyValue("--color"), "");
  eq("descendantRevertsCustom", getComputedStyle(reader).getPropertyValue("color"), "rgb(255, 0, 0)");
  const attr = make("attr", document.body);
  attr.setAttribute("style", "--x: 12px; width: var(--x);");
  eq("styleAttributeCustom", getComputedStyle(attr).getPropertyValue("width"), "12px");
  eq("styleAttributeCustomMap", getComputedStyle(attr).getPropertyValue("--x"), "12px");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "custom property test failed: {out:#?}"
    );
    for expected in [
        "customAlias",
        "customShorthandRight",
        "customInherit",
        "customCaseLookup",
        "customFallback",
        "customCycleInvalid",
        "customImportant",
        "inlineCustomApplied",
        "descendantReadsUpdatedCustom",
        "inlineVarResolves",
        "descendantRevertsCustom",
        "styleAttributeCustomMap",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn node_list_and_html_collection_expose_item_and_iteration() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  eq("globals", typeof NodeList + "," + typeof HTMLCollection, "function,function");
  const a = document.createElement("div");
  const b = document.createElement("div");
  const text = document.createTextNode("x");
  document.body.appendChild(a);
  a.appendChild(b);
  a.appendChild(text);
  const all = document.querySelectorAll("div");
  eq("querySelectorAllNodeList", all instanceof NodeList, true);
  eq("querySelectorAllIsArray", Array.isArray(all), true);
  eq("querySelectorAllLength", all.length, 2);
  eq("querySelectorAllItem", all.item(0), a);
  eq("querySelectorAllItemOut", all.item(5), null);
  eq("querySelectorAllIterable", [...all].join(",") === [a, b].join(","), true);
  const elementAll = a.querySelectorAll("div");
  eq("elementQuerySelectorAllNodeList", elementAll instanceof NodeList, true);
  eq("elementQuerySelectorAllItem", elementAll.item(0), b);
  const children = a.children;
  eq("childrenCollection", children instanceof HTMLCollection, true);
  eq("childrenLength", children.length, 1);
  eq("childrenItem", children.item(0), b);
  eq("childrenItemOut", children.item(1), null);
  const nodes = a.childNodes;
  eq("childNodesList", nodes instanceof NodeList, true);
  eq("childNodesLength", nodes.length, 2);
  eq("childNodesItem", nodes.item(1), text);
  eq("childNodesItemOut", nodes.item(-1), null);
  const byTag = document.getElementsByTagName("div");
  eq("byTagCollection", byTag instanceof HTMLCollection, true);
  eq("byTagItem", byTag.item(1), b);
  eq("byTagStringIndex", byTag.item("0"), a);
  const documents = document.getElementsByTagName("div");
  eq("byTagIterable", [...documents].length, 2);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "NodeList test failed: {out:#?}"
    );
    for expected in [
        "globals",
        "querySelectorAllNodeList",
        "querySelectorAllItem",
        "querySelectorAllItemOut",
        "childrenCollection",
        "childrenItemOut",
        "childNodesItem",
        "byTagCollection",
        "byTagStringIndex",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn scroll_offsets_metrics_events_and_hit_testing() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  setViewport(400, 600);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#scroller { width: 100px; height: 100px; overflow: auto; }",
    "#child { width: 50px; height: 50px; }",
    "#below { width: 50px; height: 150px; }",
    "#hidden { width: 100px; height: 100px; overflow: hidden; }",
    "#hchild { width: 50px; height: 200px; }",
    "#visible { width: 100px; height: 100px; }",
    "#vchild { width: 50px; height: 200px; }",
    "#sv { width: 100px; height: 100px; overflow: auto; }",
    "#sv1 { width: 50px; height: 100px; }",
    "#sv2 { width: 50px; height: 100px; }",
  ].join("\n");
  document.head.appendChild(style);
  const make = (id, parent) => {
    const element = document.createElement("div");
    element.id = id;
    parent.appendChild(element);
    return element;
  };
  const rect = (element) => {
    const box = element.getBoundingClientRect();
    return [box.x, box.y, box.width, box.height].join(",");
  };
  const scroller = make("scroller", document.body);
  const child = make("child", scroller);
  const below = make("below", scroller);
  const hidden = make("hidden", document.body);
  const hchild = make("hchild", hidden);
  const visible = make("visible", document.body);
  make("vchild", visible);
  const sv = make("sv", document.body);
  make("sv1", sv);
  const sv2 = make("sv2", sv);

  eq("scrollWidth", scroller.scrollWidth, 100);
  eq("scrollHeight", scroller.scrollHeight, 200);
  eq("clientWidth", scroller.clientWidth, 100);
  eq("clientHeight", scroller.clientHeight, 100);
  eq("initialScrollTop", scroller.scrollTop, 0);
  eq("initialChildRect", rect(child), "0,0,50,50", );

  const log = [];
  scroller.addEventListener("scroll", (event) => log.push("scroller:" + event.bubbles + ":" + event.cancelable));
  document.addEventListener("scroll", () => log.push("doc-capture"), true);
  document.addEventListener("scroll", () => log.push("doc-bubble"));

  scroller.scrollTop = 30;
  eq("scrollTopSet", scroller.scrollTop, 30);
  eq("childRectScrolled", rect(child), "0,-30,50,50");
  eq("offsetTopUnscrolled", child.offsetTop, 0);
  eq("scrollEventFired", log.join(","), "doc-capture,scroller:false:false");
  eq("hitBeforeScroll", document.elementFromPoint(10, 10), child);

  log.length = 0;
  scroller.scrollTop = 999;
  eq("scrollTopClamped", scroller.scrollTop, 100);
  eq("clampFiredEvent", log.length === 2, true);
  log.length = 0;
  scroller.scrollTop = 999;
  eq("clampedNoOpNoEvent", log.length, 0);
  scroller.scrollLeft = 20;
  eq("scrollLeftNoOverflow", scroller.scrollLeft, 0);
  eq("scrollLeftNoEvent", log.length, 0);

  // After scrolling to the bottom the child is clipped out and the next
  // sibling is hit at the top of the scroller.
  eq("hitAfterScroll", document.elementFromPoint(10, 10), below);

  scroller.scrollTo(0, 10);
  eq("scrollToArgs", scroller.scrollTop, 10);
  scroller.scrollTo({ top: 20 });
  eq("scrollToOptions", scroller.scrollTop, 20);
  scroller.scrollBy(0, 5);
  eq("scrollByArgs", scroller.scrollTop, 25);
  scroller.scrollBy({ top: -5 });
  eq("scrollByOptions", scroller.scrollTop, 20);
  scroller.scrollTo({ left: 3 });
  eq("scrollToLeftOnlyKeepsTop", scroller.scrollTop, 20);

  let nanError = "none";
  try {
    scroller.scrollTo(NaN, 0);
  } catch (error) {
    nanError = error.name;
  }
  eq("scrollToNaN", nanError, "TypeError");
  let setterError = "none";
  try {
    scroller.scrollTop = Infinity;
  } catch (error) {
    setterError = error.name;
  }
  eq("scrollTopInfinity", setterError, "TypeError");

  // overflow: hidden scrolls programmatically (not by wheel).
  hidden.scrollTop = 40;
  eq("hiddenProgrammatic", hidden.scrollTop, 40);
  eq("hiddenScrollHeight", hidden.scrollHeight, 200);
  eq("hiddenChildScrolled", rect(hchild), "0,60,50,200");

  // overflow: visible never scrolls.
  visible.scrollTop = 30;
  eq("visibleNoScroll", visible.scrollTop, 0);
  eq("visibleScrollHeight", visible.scrollHeight, 200);

  // Minimal scrollIntoView aligns an outside element to the padding origin.
  const svLog = [];
  sv.addEventListener("scroll", () => svLog.push("sv-scroll"));
  sv2.scrollIntoView();
  eq("scrollIntoViewTop", sv.scrollTop, 100);
  eq("scrollIntoViewEvent", svLog.join(","), "sv-scroll");
  eq("scrollIntoViewRect", rect(sv2), "0,300,50,100");
  svLog.length = 0;
  sv2.scrollIntoView({ block: "start" });
  eq("scrollIntoViewNoOp", svLog.length, 0);

  await app.openWindow({ title: "DOM", width: 400, height: 600 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "scroll test failed: {out:#?}"
    );
    for expected in [
        "scrollWidth",
        "scrollHeight",
        "scrollTopClamped",
        "clampedNoOpNoEvent",
        "scrollLeftNoOverflow",
        "childRectScrolled",
        "offsetTopUnscrolled",
        "scrollEventFired",
        "hitAfterScroll",
        "scrollToOptions",
        "scrollByOptions",
        "scrollToNaN",
        "hiddenProgrammatic",
        "visibleNoScroll",
        "scrollIntoViewTop",
        "scrollIntoViewEvent",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn mutation_observer_validates_options_and_records_tree_mutations() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const typeError = (fn) => {
    try {
      fn();
      return "none";
    } catch (error) {
      return error instanceof TypeError ? "TypeError" : error.name + ":" + error.message;
    }
  };
  eq("global", typeof MutationObserver, "function");
  eq("badCallback", typeError(() => new MutationObserver(null)), "TypeError");
  const probe = document.createElement("div");
  document.body.appendChild(probe);
  eq("badTarget", typeError(() => new MutationObserver(() => {}).observe("x", { childList: true })), "TypeError");
  eq("badOptionsPrimitive", typeError(() => new MutationObserver(() => {}).observe(probe, "x")), "TypeError");
  eq("noTypes", typeError(() => new MutationObserver(() => {}).observe(probe, {})), "TypeError");
  eq("noOptions", typeError(() => new MutationObserver(() => {}).observe(probe)), "TypeError");
  eq("attributeOldValueNeedsAttributes", typeError(() => new MutationObserver(() => {}).observe(probe, { attributeOldValue: true })), "TypeError");
  eq("attributeFilterNeedsAttributes", typeError(() => new MutationObserver(() => {}).observe(probe, { attributeFilter: ["id"] })), "TypeError");
  eq("characterDataOldValueNeedsCharacterData", typeError(() => new MutationObserver(() => {}).observe(probe, { characterDataOldValue: true })), "TypeError");
  eq("attributeFilterString", typeError(() => new MutationObserver(() => {}).observe(probe, { attributes: true, attributeFilter: "id" })), "TypeError");
  eq("attributeFilterNull", typeError(() => new MutationObserver(() => {}).observe(probe, { attributes: true, attributeFilter: null })), "TypeError");
  eq("attributeFilterNumber", typeError(() => new MutationObserver(() => {}).observe(probe, { attributes: true, attributeFilter: 5 })), "TypeError");
  eq("arrayLikeFilterAccepted", typeError(() => {
    const ok = new MutationObserver(() => {});
    ok.observe(probe, { attributes: true, attributeFilter: { 0: "id", length: 1 } });
    ok.disconnect();
  }), "none");

  // appendChild / insertBefore batch: records are queued, not delivered synchronously.
  const parent = document.createElement("div");
  document.body.appendChild(parent);
  const batches = [];
  const observer = new MutationObserver(function (records, self) {
    batches.push({ records: records, selfIsObserver: self === observer, thisIsObserver: this === observer });
  });
  observer.observe(parent, { childList: true });
  const a = document.createElement("span");
  const b = document.createElement("em");
  const c = document.createElement("strong");
  parent.appendChild(a);
  parent.appendChild(b);
  parent.insertBefore(c, b);
  eq("notSynchronous", batches.length, 0);
  await Promise.resolve();
  eq("batchedIntoOneCallback", batches.length, 1);
  const batch = batches[0];
  eq("callbackArgs", batch.selfIsObserver && batch.thisIsObserver, true);
  eq("batchLength", batch.records.length, 3);
  const appendA = batch.records[0];
  eq("appendType", appendA.type, "childList");
  eq("appendTarget", appendA.target, parent);
  eq("appendAddedIsNodeList", appendA.addedNodes instanceof NodeList, true);
  eq("appendAdded", appendA.addedNodes.length === 1 && appendA.addedNodes[0] === a, true);
  eq("appendRemovedEmpty", appendA.removedNodes.length, 0);
  eq("appendSiblings", appendA.previousSibling === null && appendA.nextSibling === null, true);
  eq("appendFields", appendA.attributeName === null && appendA.attributeNamespace === null && appendA.oldValue === null, true);
  eq("appendBPrevious", batch.records[1].previousSibling, a);
  eq("appendBAdded", batch.records[1].addedNodes[0], b);
  eq("insertBeforePrevious", batch.records[2].previousSibling, a);
  eq("insertBeforeNext", batch.records[2].nextSibling, b);
  eq("insertBeforeAdded", batch.records[2].addedNodes[0], c);
  observer.disconnect();

  // removeChild: sibling pointers as they were at removal; removed wrapper stays valid.
  const removeParent = document.createElement("div");
  document.body.appendChild(removeParent);
  const r1 = document.createElement("span");
  const r2 = document.createElement("em");
  const r3 = document.createElement("strong");
  removeParent.appendChild(r1);
  removeParent.appendChild(r2);
  removeParent.appendChild(r3);
  const removeRecords = [];
  const removeObserver = new MutationObserver((records) => removeRecords.push(...records));
  removeObserver.observe(removeParent, { childList: true });
  const removeReturned = removeParent.removeChild(r2);
  await Promise.resolve();
  eq("removeReturnsSame", removeReturned, r2);
  eq("removeRecordCount", removeRecords.length, 1);
  eq("removeAddedEmpty", removeRecords[0].addedNodes.length, 0);
  eq("removeRemoved", removeRecords[0].removedNodes.length === 1 && removeRecords[0].removedNodes[0] === r2, true);
  eq("removeSiblings", removeRecords[0].previousSibling === r1 && removeRecords[0].nextSibling === r3, true);
  eq("removedWrapperDetached", r2.parentNode, null);
  removeObserver.disconnect();

  // replaceChild: one childList record with added [new] and removed [old].
  const replaceParent = document.createElement("div");
  document.body.appendChild(replaceParent);
  const old1 = document.createElement("span");
  const sibling = document.createElement("em");
  replaceParent.appendChild(old1);
  replaceParent.appendChild(sibling);
  const replaceRecords = [];
  const replaceObserver = new MutationObserver((records) => replaceRecords.push(...records));
  replaceObserver.observe(replaceParent, { childList: true });
  const replacement = document.createElement("strong");
  replaceParent.replaceChild(replacement, old1);
  await Promise.resolve();
  eq("replaceSingleRecord", replaceRecords.length, 1);
  eq("replaceAdded", replaceRecords[0].addedNodes.length === 1 && replaceRecords[0].addedNodes[0] === replacement, true);
  eq("replaceRemoved", replaceRecords[0].removedNodes.length === 1 && replaceRecords[0].removedNodes[0] === old1, true);
  eq("replaceSiblings", replaceRecords[0].previousSibling === null && replaceRecords[0].nextSibling === sibling, true);
  replaceObserver.disconnect();

  // Node.remove() records on the parent.
  const removeSelfParent = document.createElement("div");
  document.body.appendChild(removeSelfParent);
  const kept = document.createElement("span");
  const gone = document.createElement("em");
  removeSelfParent.appendChild(kept);
  removeSelfParent.appendChild(gone);
  const selfRecords = [];
  const selfObserver = new MutationObserver((records) => selfRecords.push(...records));
  selfObserver.observe(removeSelfParent, { childList: true });
  gone.remove();
  await Promise.resolve();
  eq("removeSelfRecord", selfRecords.length, 1);
  eq("removeSelfTarget", selfRecords[0].target, removeSelfParent);
  eq("removeSelfRemoved", selfRecords[0].removedNodes[0], gone);
  eq("removeSelfSibling", selfRecords[0].previousSibling, kept);
  selfObserver.disconnect();

  // Element.textContent replaces children: removed old children, added the new text node.
  const textParent = document.createElement("div");
  document.body.appendChild(textParent);
  const t1 = document.createElement("span");
  const t2 = document.createElement("em");
  textParent.appendChild(t1);
  textParent.appendChild(t2);
  const textRecords = [];
  const textObserver = new MutationObserver((records) => textRecords.push(...records));
  textObserver.observe(textParent, { childList: true });
  textParent.textContent = "hello";
  await Promise.resolve();
  eq("textContentSetRecords", textRecords.length, 1);
  eq("textContentSetRemoved", textRecords[0].removedNodes.length === 2 && textRecords[0].removedNodes[0] === t1 && textRecords[0].removedNodes[1] === t2, true);
  const addedText = textRecords[0].addedNodes.length === 1 ? textRecords[0].addedNodes[0] : null;
  eq("textContentSetAdded", addedText !== null && addedText.nodeType === 3 && addedText.data === "hello", true);
  eq("textContentSetAddedIdentity", addedText, textParent.firstChild);
  eq("textContentSetSiblings", textRecords[0].previousSibling === null && textRecords[0].nextSibling === null, true);
  textRecords.length = 0;
  textParent.textContent = "";
  await Promise.resolve();
  eq("textContentClearRecords", textRecords.length, 1);
  eq("textContentClearRemoved", textRecords[0].removedNodes[0] === addedText, true);
  eq("textContentClearAddedEmpty", textRecords[0].addedNodes.length, 0);
  textObserver.disconnect();

  // A detached subtree is recorded for an observer on the subtree itself.
  const detached = document.createElement("div");
  const detachedChild = document.createElement("span");
  detached.appendChild(detachedChild);
  const detachedRecords = [];
  const detachedObserver = new MutationObserver((records) => detachedRecords.push(...records));
  detachedObserver.observe(detachedChild, { attributes: true, childList: true });
  detachedChild.setAttribute("data-a", "1");
  await Promise.resolve();
  eq("detachedRecorded", detachedRecords.length === 1 && detachedRecords[0].attributeName === "data-a", true);
  detachedObserver.disconnect();

  // subtree: an observation on an ancestor only matches descendants with subtree: true.
  const ancestor = document.createElement("div");
  const descendant = document.createElement("div");
  ancestor.appendChild(descendant);
  document.body.appendChild(ancestor);
  const subtreeRecords = [];
  const subtreeObserver = new MutationObserver((records) => subtreeRecords.push(...records));
  subtreeObserver.observe(ancestor, { childList: true, subtree: true });
  const flatRecords = [];
  const flatObserver = new MutationObserver((records) => flatRecords.push(...records));
  flatObserver.observe(ancestor, { childList: true });
  const nested = document.createElement("span");
  descendant.appendChild(nested);
  await Promise.resolve();
  eq("subtreeMatchesDescendant", subtreeRecords.length === 1 && subtreeRecords[0].target === descendant, true);
  eq("flatDoesNotMatchDescendant", flatRecords.length, 0);
  subtreeObserver.disconnect();
  flatObserver.disconnect();

  // No matching observer queues nothing; the document node rejects textContent.
  const unmatched = document.createElement("div");
  document.body.appendChild(unmatched);
  let unmatchedCalls = 0;
  const unmatchedObserver = new MutationObserver(() => { unmatchedCalls += 1; });
  unmatchedObserver.observe(probe, { childList: true });
  unmatched.appendChild(document.createElement("b"));
  await Promise.resolve();
  eq("unmatchedQueuesNothing", unmatchedCalls, 0);
  unmatchedObserver.disconnect();
  const docObserver = new MutationObserver(() => {});
  docObserver.observe(document, { childList: true });
  let docTextError = "none";
  try {
    document.textContent = "nope";
  } catch (error) {
    docTextError = error.name;
  }
  eq("documentTextContentError", docTextError, "NotSupportedError");
  eq("documentTextContentNoRecord", docObserver.takeRecords().length, 0);
  docObserver.disconnect();

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "mutation tree test failed: {out:#?}"
    );
    for expected in [
        "global",
        "badTarget",
        "noTypes",
        "attributeOldValueNeedsAttributes",
        "attributeFilterString",
        "arrayLikeFilterAccepted",
        "notSynchronous",
        "batchedIntoOneCallback",
        "appendAddedIsNodeList",
        "insertBeforeNext",
        "removeSiblings",
        "replaceSingleRecord",
        "removeSelfRemoved",
        "textContentSetRemoved",
        "textContentSetAddedIdentity",
        "detachedRecorded",
        "subtreeMatchesDescendant",
        "flatDoesNotMatchDescendant",
        "unmatchedQueuesNothing",
        "documentTextContentError",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn mutation_observer_records_attributes_character_data_and_style() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const parent = document.createElement("div");
  document.body.appendChild(parent);

  // attributeOldValue is supplied only to observers that requested it;
  // attributeFilter matches HTML-lowercased attribute names.
  const attrLog = [];
  const oldObserver = new MutationObserver((records) => {
    attrLog.push("old:" + records.map((record) => record.attributeName + "=" + record.oldValue).join("|"));
  });
  const plainObserver = new MutationObserver((records) => {
    attrLog.push("plain:" + records.map((record) => record.attributeName + ":" + record.oldValue).join("|"));
  });
  oldObserver.observe(parent, { attributes: true, attributeOldValue: true, attributeFilter: ["data-keep", "DATA-UPPER"] });
  plainObserver.observe(parent, { attributes: true });
  parent.setAttribute("data-keep", "v1");
  parent.setAttribute("data-keep", "v2");
  parent.setAttribute("data-skip", "s");
  parent.setAttribute("DATA-UPPER", "U");
  parent.removeAttribute("data-keep");
  await Promise.resolve();
  eq("oldValues", attrLog[0], "old:data-keep=null|data-keep=v1|data-upper=null|data-keep=v2");
  eq("plainOldNull", attrLog[1], "plain:data-keep:null|data-keep:null|data-skip:null|data-upper:null|data-keep:null");
  oldObserver.disconnect();
  plainObserver.disconnect();

  // className / id / classList / style mutations all record the attribute write.
  const element = document.createElement("div");
  document.body.appendChild(element);
  const attrRecords = [];
  const attrObserver = new MutationObserver((records) => {
    for (const record of records) {
      attrRecords.push(record.attributeName + "=" + record.oldValue);
    }
  });
  attrObserver.observe(element, { attributes: true, attributeOldValue: true });
  element.id = "first";
  element.className = "a b";
  element.classList.add("c");
  element.classList.remove("a");
  element.classList.toggle("d");
  element.classList.toggle("d");
  element.classList.replace("b", "e");
  element.style.color = "red";
  element.style.setProperty("background-color", "blue");
  element.style.removeProperty("background-color");
  element.style.cssText = "margin-top: 4px;";
  element.removeAttribute("style");
  await Promise.resolve();
  const names = attrRecords.map((entry) => entry.split("=")[0]).join(",");
  eq(
    "attributeNames",
    names,
    "id,class,class,class,class,class,class,style,style,style,style,style",
  );
  eq("firstOldNull", attrRecords[0], "id=null");
  eq("classNameOld", attrRecords[1], "class=null");
  eq("classListAddOld", attrRecords[2], "class=a b");
  eq("classListReplaceOld", attrRecords[6], "class=b c");
  eq("styleColorOld", attrRecords[7], "style=null");
  eq("styleRemoveOld", attrRecords[11], "style=margin-top: 4px;");
  attrObserver.disconnect();

  // Text.data / textContent / nodeValue are characterData records with oldValue.
  const text = document.createTextNode("abc");
  const textParent = document.createElement("div");
  textParent.appendChild(text);
  document.body.appendChild(textParent);
  const charRecords = [];
  const charObserver = new MutationObserver((records) => {
    for (const record of records) {
      charRecords.push(record.type + ":" + record.target.nodeName + ":" + record.oldValue + ":" + record.addedNodes.length + ":" + record.attributeName);
    }
  });
  charObserver.observe(text, { characterData: true, characterDataOldValue: true });
  text.data = "def";
  text.textContent = "ghi";
  text.nodeValue = "jkl";
  await Promise.resolve();
  eq(
    "characterDataRecords",
    charRecords.join("|"),
    "characterData:#text:abc:0:null|characterData:#text:def:0:null|characterData:#text:ghi:0:null",
  );
  charObserver.disconnect();

  // characterData without old-value request reports null; subtree matches descendants.
  const noOldRecords = [];
  const noOldObserver = new MutationObserver((records) => noOldRecords.push(...records));
  noOldObserver.observe(textParent, { characterData: true, subtree: true });
  const comment = document.createComment("note");
  textParent.appendChild(comment);
  text.data = "mno";
  comment.data = "changed";
  await Promise.resolve();
  eq("subtreeCharacterDataCount", noOldRecords.length, 2);
  eq("subtreeCharacterDataTarget", noOldRecords[0].target, text);
  eq("subtreeCharacterDataOldNull", noOldRecords[0].oldValue, null);
  eq("commentCharacterData", noOldRecords[1].target, comment);
  noOldObserver.disconnect();

  // A mutation on a node with no matching observer queues nothing.
  let calls = 0;
  const otherObserver = new MutationObserver(() => { calls += 1; });
  otherObserver.observe(parent, { childList: true });
  parent.setAttribute("data-x", "1");
  await Promise.resolve();
  eq("unmatchedAttributeQuiet", calls, 0);
  otherObserver.disconnect();

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "mutation attribute test failed: {out:#?}"
    );
    for expected in [
        "oldValues",
        "plainOldNull",
        "attributeNames",
        "classListAddOld",
        "styleRemoveOld",
        "characterDataRecords",
        "subtreeCharacterDataCount",
        "commentCharacterData",
        "unmatchedAttributeQuiet",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn mutation_observer_delivery_take_records_disconnect_and_callback_errors() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const parent = document.createElement("div");
  document.body.appendChild(parent);
  const calls = [];
  const observerA = new MutationObserver(function (records, self) {
    calls.push("A:" + records.length + ":" + (self === observerA) + ":" + (this === observerA));
  });
  const observerB = new MutationObserver((records, self) => {
    calls.push("B:" + records.length + ":" + (self === observerB));
  });
  observerA.observe(parent, { attributes: true });
  observerB.observe(parent, { attributes: true });
  parent.setAttribute("data-x", "1");
  parent.setAttribute("data-y", "2");
  await Promise.resolve();
  eq("registrationOrder", calls.join(","), "A:2:true:true,B:2:true");

  // takeRecords empties the queue; those records are never delivered.
  calls.length = 0;
  parent.setAttribute("data-t", "3");
  const taken = observerA.takeRecords();
  eq("takeCount", taken.length, 1);
  eq("takeRecord", taken[0].attributeName === "data-t" && taken[0].type === "attributes", true);
  await Promise.resolve();
  eq("takeSuppressesCallback", calls.join(","), "B:1:true");

  // disconnect clears observations and pending records.
  calls.length = 0;
  parent.setAttribute("data-d", "4");
  observerA.disconnect();
  observerB.disconnect();
  eq("disconnectDropsPending", observerA.takeRecords().length, 0);
  await Promise.resolve();
  eq("disconnectQuiet", calls.join(","), "");
  parent.setAttribute("data-q", "5");
  await Promise.resolve();
  eq("disconnectStopsObserving", calls.join(","), "");

  // observing again after disconnect re-registers.
  observerA.observe(parent, { attributes: true });
  parent.setAttribute("data-r", "6");
  await Promise.resolve();
  eq("reobserveAfterDisconnect", calls.join(","), "A:1:true:true");
  observerA.disconnect();

  // An exception in one callback is logged and does not stop the others or
  // leave records queued.
  const errors = [];
  const savedError = console.error;
  console.error = (value) => errors.push(String(value && value.message ? value.message : value));
  const errorCalls = [];
  const bad = new MutationObserver(() => {
    errorCalls.push("bad");
    throw new Error("mutation-boom");
  });
  const good = new MutationObserver(() => {
    errorCalls.push("good");
  });
  bad.observe(parent, { attributes: true });
  good.observe(parent, { attributes: true });
  parent.setAttribute("data-e", "1");
  await Promise.resolve();
  eq("errorOrder", errorCalls.join(","), "bad,good");
  eq("errorLogged", errors.length === 1 && errors[0].includes("mutation-boom"), true);
  bad.takeRecords();
  good.takeRecords();
  parent.setAttribute("data-e", "2");
  await Promise.resolve();
  eq("errorRecordsCleared", errorCalls.join(","), "bad,good,bad,good");
  console.error = savedError;
  bad.disconnect();
  good.disconnect();

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "mutation delivery test failed: {out:#?}"
    );
    for expected in [
        "registrationOrder",
        "takeCount",
        "takeSuppressesCallback",
        "disconnectDropsPending",
        "disconnectQuiet",
        "reobserveAfterDisconnect",
        "errorOrder",
        "errorLogged",
        "errorRecordsCleared",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn resize_observer_reports_initial_and_changed_sizes_headless() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  eq("global", typeof ResizeObserver, "function");
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#box { width: 100px; height: 50px; padding: 4px 8px; border-width: 2px; border-style: solid; }",
    "#hidden { display: none; width: 30px; height: 20px; }",
  ].join("\n");
  document.head.appendChild(style);
  const box = document.createElement("div");
  box.id = "box";
  document.body.appendChild(box);
  const hidden = document.createElement("div");
  hidden.id = "hidden";
  document.body.appendChild(hidden);

  const log = [];
  const observer = new ResizeObserver(function (entries, self) {
    for (const entry of entries) {
      log.push({
        id: entry.target.id,
        rect: [entry.contentRect.x, entry.contentRect.y, entry.contentRect.width, entry.contentRect.height],
        edges: [entry.contentRect.top, entry.contentRect.right, entry.contentRect.bottom, entry.contentRect.left],
        border: [entry.borderBoxSize[0].inlineSize, entry.borderBoxSize[0].blockSize],
        content: [entry.contentBoxSize[0].inlineSize, entry.contentBoxSize[0].blockSize],
        sizeArray: Array.isArray(entry.borderBoxSize) && entry.borderBoxSize.length === 1,
        isSelf: self === observer && this === observer,
      });
    }
  });
  observer.observe(box);
  eq("notSynchronous", log.length, 0);
  await Promise.resolve();
  eq("initialCount", log.length, 1);
  eq("initialId", log[0].id, "box");
  eq("initialRect", log[0].rect.join(","), "10,6,100,50");
  eq("initialEdges", log[0].edges.join(","), "6,110,56,10");
  eq("initialBorder", log[0].border.join(","), "120,62");
  eq("initialContent", log[0].content.join(","), "100,50");
  eq("initialShape", log[0].sizeArray && log[0].isSelf, true);

  await Promise.resolve();
  eq("unchangedNoCallback", log.length, 1);
  box.getBoundingClientRect();
  await Promise.resolve();
  eq("unchangedReadNoCallback", log.length, 1);

  // A style change resizes without a read: the mutation schedules the drain.
  box.style.width = "140px";
  await Promise.resolve();
  eq("resizedCount", log.length, 2);
  eq("resizedContentWidth", log[1].content[0], 140);
  eq("resizedBorderWidth", log[1].border[0], 160);

  // A layout read after a mutation flushes and the microtask drain delivers.
  box.style.height = "80px";
  box.getBoundingClientRect();
  await Promise.resolve();
  eq("readFlushedCount", log.length, 3);
  eq("readFlushedHeight", log[2].content[1], 80);

  // display: none reports 0x0 first, then the real size when shown.
  const hiddenLog = [];
  const hiddenObserver = new ResizeObserver((entries) => {
    for (const entry of entries) {
      hiddenLog.push(
        [entry.contentRect.width, entry.contentRect.height, entry.borderBoxSize[0].inlineSize, entry.borderBoxSize[0].blockSize].join(","),
      );
    }
  });
  hiddenObserver.observe(hidden);
  await Promise.resolve();
  eq("hiddenInitial", hiddenLog.join("|"), "0,0,0,0");
  hidden.style.display = "block";
  await Promise.resolve();
  eq("hiddenShown", hiddenLog.join("|"), "0,0,0,0|30,20,30,20");
  hiddenObserver.disconnect();

  // unobserve stops delivery; observing again reports a fresh initial entry;
  // disconnect drops pending host entries.
  observer.unobserve(box);
  log.length = 0;
  box.style.width = "200px";
  await Promise.resolve();
  eq("unobservedQuiet", log.length, 0);
  observer.observe(box);
  await Promise.resolve();
  eq("reobservedInitial", log.length, 1);
  log.length = 0;
  box.style.width = "220px";
  observer.disconnect();
  await Promise.resolve();
  eq("disconnectDropsPending", log.length, 0);
  box.style.width = "240px";
  await Promise.resolve();
  eq("disconnectedQuiet", log.length, 0);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "resize initial test failed: {out:#?}"
    );
    for expected in [
        "global",
        "notSynchronous",
        "initialRect",
        "initialEdges",
        "initialBorder",
        "initialShape",
        "unchangedNoCallback",
        "unchangedReadNoCallback",
        "resizedCount",
        "resizedBorderWidth",
        "readFlushedHeight",
        "hiddenInitial",
        "hiddenShown",
        "unobservedQuiet",
        "reobservedInitial",
        "disconnectDropsPending",
        "disconnectedQuiet",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn resize_observer_boxes_grouping_validation_and_callback_errors() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const typeError = (fn) => {
    try {
      fn();
      return "none";
    } catch (error) {
      return error instanceof TypeError ? "TypeError" : error.name + ":" + error.message;
    }
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#a { width: 100px; height: 40px; padding-left: 8px; border-left-width: 2px; border-left-style: solid; }",
    "#b { width: 50px; height: 50px; }",
  ].join("\n");
  document.head.appendChild(style);
  const a = document.createElement("div");
  a.id = "a";
  document.body.appendChild(a);
  const b = document.createElement("div");
  b.id = "b";
  document.body.appendChild(b);

  eq("badCallback", typeError(() => new ResizeObserver(null)), "TypeError");
  eq("badTargetNull", typeError(() => new ResizeObserver(() => {}).observe(null)), "TypeError");
  eq("badTargetText", typeError(() => new ResizeObserver(() => {}).observe(document.createTextNode("x"))), "TypeError");
  eq("badOptionsPrimitive", typeError(() => new ResizeObserver(() => {}).observe(a, "content-box")), "TypeError");
  eq("unsupportedBox", typeError(() => new ResizeObserver(() => {}).observe(a, { box: "margin-box" })), "TypeError");
  eq("borderBoxAccepted", typeError(() => {
    const ok = new ResizeObserver(() => {});
    ok.observe(a, { box: "border-box" });
    ok.disconnect();
  }), "none");

  const contentLog = [];
  const borderLog = [];
  const describe = (entries) =>
    entries.map((entry) =>
      entry.target.id +
      ":" +
      [entry.contentBoxSize[0].inlineSize, entry.contentBoxSize[0].blockSize].join(",") +
      ":" +
      [entry.borderBoxSize[0].inlineSize, entry.borderBoxSize[0].blockSize].join(","),
    ).join("|");
  const contentObserver = new ResizeObserver((entries) => contentLog.push(describe(entries)));
  const borderObserver = new ResizeObserver((entries) => borderLog.push(describe(entries)));
  contentObserver.observe(a);
  borderObserver.observe(a, { box: "border-box" });
  await Promise.resolve();
  eq("initialContentObserver", contentLog[0], "a:100,40:110,40");
  eq("initialBorderObserver", borderLog[0], "a:100,40:110,40");
  contentLog.length = 0;
  borderLog.length = 0;
  a.style.paddingLeft = "10px";
  await Promise.resolve();
  eq("paddingNoContentChange", contentLog.length, 0);
  eq("paddingBorderChange", borderLog.join("|"), "a:100,40:112,40");
  contentLog.length = 0;
  borderLog.length = 0;
  a.style.width = "90px";
  await Promise.resolve();
  eq("widthBothChange", contentLog.join("|") + ";" + borderLog.join("|"), "a:90,40:102,40;a:90,40:102,40");
  contentLog.length = 0;
  borderLog.length = 0;
  // Re-observing the same target replaces options and reports a fresh initial entry.
  borderObserver.observe(a, { box: "content-box" });
  await Promise.resolve();
  eq("reobserveReplaces", borderLog.join("|"), "a:90,40:102,40");
  borderLog.length = 0;
  a.style.paddingLeft = "20px";
  await Promise.resolve();
  eq("reobserveContentBoxIgnoresPadding", borderLog.length, 0);
  contentObserver.disconnect();
  borderObserver.disconnect();

  // Several targets and observers are grouped into one callback per observer.
  const groupLog = [];
  const observer1 = new ResizeObserver((entries, self) => {
    groupLog.push("o1:" + self._isTag + ":" + entries.map((entry) => entry.target.id).sort().join("+"));
  });
  const observer2 = new ResizeObserver((entries) => {
    groupLog.push("o2:" + entries.map((entry) => entry.target.id).sort().join("+"));
  });
  observer1._isTag = 1;
  observer1.observe(a);
  observer1.observe(b);
  observer2.observe(b);
  await Promise.resolve();
  groupLog.length = 0;
  a.style.width = "120px";
  b.style.width = "70px";
  await Promise.resolve();
  eq("groupedCallbacks", groupLog.join("|"), "o1:1:a+b|o2:b");
  observer1.disconnect();
  observer2.disconnect();

  // A callback exception is logged and does not stop the next observer.
  const c = document.createElement("div");
  c.id = "c";
  document.body.appendChild(c);
  const errorCalls = [];
  const errors = [];
  const savedError = console.error;
  console.error = (value) => errors.push(String(value && value.message ? value.message : value));
  const thrower = new ResizeObserver(() => {
    errorCalls.push("thrower");
    throw new Error("resize-boom");
  });
  const healthy = new ResizeObserver(() => {
    errorCalls.push("healthy");
  });
  thrower.observe(c);
  healthy.observe(c);
  await Promise.resolve();
  eq("resizeErrorOrder", errorCalls.join(","), "thrower,healthy");
  eq("resizeErrorLogged", errors.length === 1 && errors[0].includes("resize-boom"), true);
  console.error = savedError;
  thrower.disconnect();
  healthy.disconnect();

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "resize box test failed: {out:#?}"
    );
    for expected in [
        "badCallback",
        "unsupportedBox",
        "borderBoxAccepted",
        "initialContentObserver",
        "initialBorderObserver",
        "paddingNoContentChange",
        "paddingBorderChange",
        "widthBothChange",
        "reobserveReplaces",
        "reobserveContentBoxIgnoresPadding",
        "groupedCallbacks",
        "resizeErrorOrder",
        "resizeErrorLogged",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn resize_observer_feedback_chain_converges_and_caps() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#f { width: 100px; height: 20px; }",
  ].join("\n");
  document.head.appendChild(style);
  const f = document.createElement("div");
  f.id = "f";
  document.body.appendChild(f);
  const stableLog = [];
  const stableObserver = new ResizeObserver((entries) => {
    const width = entries[0].contentRect.width;
    stableLog.push(width);
    if (width < 140) {
      f.style.width = "140px";
    }
  });
  stableObserver.observe(f);
  for (let index = 0; index < 8; index++) {
    await Promise.resolve();
  }
  eq("feedbackConverges", stableLog.join(","), "100,140");
  for (let index = 0; index < 4; index++) {
    await Promise.resolve();
  }
  eq("feedbackStable", stableLog.join(","), "100,140");
  stableObserver.disconnect();

  // A callback that always grows the observed element is cut off after the
  // per-chain microtask cap (instead of spinning the job queue forever).
  const warnings = [];
  const savedWarn = console.warn;
  const savedError = console.error;
  console.warn = (value) => warnings.push(String(value));
  console.error = (value) => warnings.push(String(value));
  const g = document.createElement("div");
  g.id = "g";
  document.body.appendChild(g);
  let growing = 0;
  const grower = new ResizeObserver(() => {
    growing += 1;
    g.style.width = 100 + growing * 10 + "px";
  });
  grower.observe(g);
  for (let index = 0; index < 120; index++) {
    await Promise.resolve();
  }
  console.warn = savedWarn;
  console.error = savedError;
  eq("capStops", growing > 10 && growing < 120, true);
  eq("capWarns", warnings.some((line) => line.includes("stopped after")), true);
  grower.disconnect();

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "resize feedback test failed: {out:#?}"
    );
    for expected in ["feedbackConverges", "feedbackStable", "capStops", "capWarns"] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn transforms_round_trip_through_computed_style_bounds_paint_and_hit_testing() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const rect = (element) => {
    const box = element.getBoundingClientRect();
    return [box.x, box.y, box.width, box.height].join(",");
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#parent { width: 100px; height: 100px; background-color: red; --dx: 50px;",
    "  transform: translate(var(--dx), 0px) scale(0.5); transform-origin: 0 0; }",
    "#child { width: 40px; height: 40px; background-color: blue; font-size: 10px; }",
    "#unsupported { transform: rotate(45deg); }",
  ].join("\n");
  document.head.appendChild(style);
  const parent = document.createElement("div");
  parent.id = "parent";
  const child = document.createElement("div");
  child.id = "child";
  child.textContent = "hi";
  parent.appendChild(child);
  document.body.appendChild(parent);
  const unsupported = document.createElement("div");
  unsupported.id = "unsupported";
  document.body.appendChild(unsupported);

  const computed = getComputedStyle(parent);
  eq("transformComputed", computed.getPropertyValue("transform"), "translate(50px, 0px) scale(0.5)");
  eq("originComputed", computed.getPropertyValue("transform-origin"), "0px 0px");
  eq("zIndexAuto", computed.getPropertyValue("z-index"), "auto");
  eq("childTransform", getComputedStyle(child).getPropertyValue("transform"), "none");
  eq("unsupportedTransform", getComputedStyle(unsupported).getPropertyValue("transform"), "none");
  eq("parentRect", rect(parent), "50,0,50,50");
  eq("parentOffsetWidth", parent.offsetWidth, 100);
  eq("parentOffsetHeight", parent.offsetHeight, 100);
  eq("childRect", rect(child), "50,0,20,20");
  eq("childOffsetWidth", child.offsetWidth, 40);
  eq("childClientWidth", child.clientWidth, 40);
  eq("hitChild", document.elementFromPoint(60, 10), child);
  eq("hitParent", document.elementFromPoint(95, 45), parent);
  eq("vacatedHit", document.elementFromPoint(10, 10), document.body);

  const paint = JSON.parse(globalThis.__korvid.domPaintList());
  eq("paintOk", paint.ok, true);
  const fills = paint.items.filter((item) => item.kind === "fill");
  eq("paintFillCount", fills.length, 2);
  eq("parentPaintRect", fills[0].rect.join(","), "50,0,50,50");
  eq("childPaintRect", fills[1].rect.join(","), "50,0,20,20");
  const text = paint.items.find((item) => item.kind === "text");
  eq("textPaintFontSize", text.style.fontSize, 5);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "transform test failed: {out:#?}"
    );
    for expected in [
        "transformComputed",
        "originComputed",
        "parentRect",
        "parentOffsetWidth",
        "childRect",
        "vacatedHit",
        "childPaintRect",
        "textPaintFontSize",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn z_index_orders_the_paint_list_and_hit_testing_through_the_js_api() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const fillColors = () => {
    const paint = JSON.parse(globalThis.__korvid.domPaintList());
    return paint.items
      .filter((item) => item.kind === "fill")
      .map((item) => item.color.slice(0, 3).join(","))
      .join(";");
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#wrapper { position: relative; width: 100px; height: 100px; }",
    "#neg { position: absolute; left: 0; top: 0; z-index: -1; width: 200px; height: 200px; background-color: red; }",
    "#flow { width: 50px; height: 50px; background-color: blue; }",
    "#pos { position: absolute; left: 0; top: 0; z-index: 2; width: 100px; height: 100px; background-color: green; }",
    "#static-a { width: 10px; height: 10px; background-color: black; z-index: 9; }",
    "#static-b { width: 10px; height: 10px; margin-top: -10px; background-color: white; z-index: 1; }",
  ].join("\n");
  document.head.appendChild(style);
  const make = (id, parent) => {
    const element = document.createElement("div");
    element.id = id;
    parent.appendChild(element);
    return element;
  };
  const wrapper = make("wrapper", document.body);
  const neg = make("neg", wrapper);
  const flow = make("flow", wrapper);
  make("static-a", document.body);
  make("static-b", document.body);

  eq("paintBeforePos", fillColors(), "255,0,0;0,0,255;0,0,0;255,255,255");
  eq("hitFlowOverNeg", document.elementFromPoint(25, 25), flow);
  eq("hitNegAlone", document.elementFromPoint(150, 150), neg);
  eq("staticZComputed", getComputedStyle(document.getElementById("static-a")).getPropertyValue("z-index"), "9");

  const pos = make("pos", wrapper);
  eq("paintWithPos", fillColors(), "255,0,0;0,0,255;0,0,0;255,255,255;0,128,0");
  eq("hitPosOverFlow", document.elementFromPoint(25, 25), pos);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "z-index test failed: {out:#?}"
    );
    for expected in [
        "paintBeforePos",
        "hitFlowOverNeg",
        "hitNegAlone",
        "staticZComputed",
        "paintWithPos",
        "hitPosOverFlow",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn canvas_2d_context_records_display_list_and_paint_item() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const canvasItem = () => {
    const paint = JSON.parse(globalThis.__korvid.domPaintList());
    return paint.items.find((item) => item.kind === "canvas") ?? null;
  };
  const ops = () => {
    const item = canvasItem();
    return item === null ? [] : item.ops;
  };
  const last = () => {
    const list = ops();
    return list.length === 0 ? {} : list[list.length - 1];
  };
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = "html, body { margin: 0; }";
  document.head.appendChild(style);
  const canvas = document.createElement("canvas");
  document.body.appendChild(canvas);

  eq("defaultWidth", canvas.width, 300);
  eq("defaultHeight", canvas.height, 150);
  eq("defaultBox", canvas.offsetWidth + "x" + canvas.offsetHeight, "300x150");
  eq("emptyOps", ops().length, 0);
  eq("defaultItemRect", canvasItem().rect.join(","), "0,0,300,150");
  eq("defaultItemClip", canvasItem().clip.join(","), "0,0,300,150");
  eq("defaultItemBitmap", canvasItem().bitmap.join(","), "300,150");

  canvas.width = 160;
  canvas.height = 80;
  eq("attributeWidth", canvas.getAttribute("width"), "160");
  eq("attributeHeight", canvas.getAttribute("height"), "80");
  eq("layoutWidth", canvas.offsetWidth, 160);
  eq("layoutHeight", canvas.offsetHeight, 80);
  eq("bitmap", canvasItem().bitmap.join(","), "160,80");
  canvas.width = -5;
  eq("negativeWidth", canvas.width, 0);
  canvas.width = 160;
  canvas.height = 80;

  const ctx = canvas.getContext("2d");
  eq("contextIdentity", canvas.getContext("2d") === ctx, true);
  eq("contextType", typeof ctx, "object");
  eq("otherContextId", canvas.getContext("webgl"), null);
  eq("otherCanvasContext", document.createElement("canvas").getContext("2d") === ctx, false);
  eq("nonCanvasContext", document.createElement("div").getContext("2d"), null);
  const plain = document.createElement("div");
  plain.width = 5;
  plain.height = 7.9;
  eq("nonCanvasWidth", plain.width, 5);
  eq("nonCanvasHeight", plain.height, 7);
  eq("nonCanvasAttribute", plain.getAttribute("width"), "5");

  ctx.fillStyle = "#ff0000";
  eq("fillStyleHex", ctx.fillStyle, "#ff0000");
  ctx.fillRect(0, 0, 10, 20);
  eq("hexOpCount", ops().length, 1);
  eq("hexRect", last().rect.join(","), "0,0,10,20");
  eq("hexColor", last().color.join(","), "255,0,0,255");

  ctx.fillStyle = "rgb(0, 128, 255)";
  ctx.globalAlpha = 0.5;
  ctx.fillRect(10, 0, 5, 5);
  eq("alphaColor", last().color.join(","), "0,128,255,128");
  eq("alphaGetter", ctx.globalAlpha, 0.5);
  ctx.globalAlpha = 2;
  eq("alphaClampHigh", ctx.globalAlpha, 1);
  ctx.fillStyle = "blue";
  ctx.fillRect(20, 0, 5, 5);
  eq("namedColor", last().color.join(","), "0,0,255,255");

  ctx.save();
  ctx.fillStyle = "#00ff00";
  ctx.translate(10, 20);
  ctx.scale(2, 3);
  ctx.fillRect(1, 2, 4, 5);
  eq("transformedRect", last().rect.join(","), "12,26,8,15");
  eq("transformedColor", last().color.join(","), "0,255,0,255");
  ctx.restore();
  eq("restoredStyle", ctx.fillStyle, "blue");
  ctx.fillRect(0, 0, 1, 1);
  eq("restoredTransform", last().rect.join(","), "0,0,1,1");
  eq("restoredColor", last().color.join(","), "0,0,255,255");
  ctx.restore();

  ctx.strokeStyle = "#0000ff";
  ctx.lineWidth = 2;
  ctx.strokeRect(30, 10, 20, 10);
  eq("strokeOp", last().op, "strokeRect");
  eq("strokeRectValue", last().rect.join(","), "30,10,20,10");
  eq("strokeWidth", last().lineWidth, 2);
  eq("strokeColor", last().color.join(","), "0,0,255,255");

  const beforeEmpty = ops().length;
  ctx.beginPath();
  ctx.fill();
  ctx.stroke();
  eq("emptyPathNoop", ops().length, beforeEmpty);
  ctx.beginPath();
  ctx.moveTo(0, 0);
  ctx.lineTo(10, 0);
  ctx.lineTo(10, 10);
  ctx.closePath();
  ctx.fillStyle = "#ffffff";
  ctx.fill();
  eq("fillPathOp", last().op, "fillPath");
  eq("fillPathCommands", JSON.stringify(last().path), JSON.stringify([["M", 0, 0], ["L", 10, 0], ["L", 10, 10], ["Z"]]));
  eq("fillPathColor", last().color.join(","), "255,255,255,255");
  ctx.stroke();
  eq("strokePathOp", last().op, "strokePath");
  eq("strokePathWidth", last().lineWidth, 2);
  eq("strokePathColor", last().color.join(","), "0,0,255,255");
  ctx.beginPath();
  ctx.rect(5, 5, 10, 20);
  ctx.fill();
  eq("rectPathCommands", JSON.stringify(last().path), JSON.stringify([["M", 5, 5], ["L", 15, 5], ["L", 15, 25], ["L", 5, 25], ["Z"]]));

  ctx.font = "bold 16px monospace";
  ctx.fillStyle = "#ff0000";
  eq("fontGetter", ctx.font, "bold 16px monospace");
  eq("measureWidth", ctx.measureText("hello").width, 40);
  ctx.fillText("hello", 10, 30);
  eq("textOp", last().op, "fillText");
  eq("textX", last().x, 10);
  eq("textY", last().y, 30);
  eq("textContent", last().text, "hello");
  eq("textColor", last().color.join(","), "255,0,0,255");
  eq("textFontSize", last().style.fontSize, 16);
  eq("textFontWeight", last().style.fontWeight, 700);
  eq("textFontFamily", last().style.fontFamily, "monospace");
  eq("textAlignLeft", last().align, "left");
  eq("textBaselineDefault", last().baseline, "alphabetic");
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillText("hi", 80, 40, 12);
  eq("textAlignCenter", last().align, "center");
  eq("textBaselineMiddle", last().baseline, "middle");
  eq("textXCenter", last().x, 80);

  ctx.fillStyle = "not-a-colour";
  ctx.strokeStyle = 42;
  ctx.lineWidth = -1;
  ctx.globalAlpha = "x";
  ctx.font = "12";
  ctx.textAlign = "justify";
  ctx.textBaseline = "bottom";
  eq("invalidFillStyle", ctx.fillStyle, "#ff0000");
  eq("invalidLineWidth", ctx.lineWidth, 2);
  eq("invalidGlobalAlpha", ctx.globalAlpha, 1);
  eq("invalidFont", ctx.font, "bold 16px monospace");
  eq("invalidTextAlign", ctx.textAlign, "center");
  eq("invalidTextBaseline", ctx.textBaseline, "middle");
  eq("invalidStrokeStyle", ctx.strokeStyle, "#0000ff");

  // A bitmap resize (same size included) clears the recorded ops.
  canvas.width = 160;
  eq("resizeClearsOps", ops().length, 0);
  ctx.fillRect(0, 0, 20, 20);
  ctx.fillRect(100, 0, 20, 20);
  ctx.fillRect(40, 40, 10, 10);
  eq("partialBefore", ops().length, 3);
  ctx.clearRect(0, 0, 30, 30);
  eq("partialDropped", ops().length, 2);
  eq("partialKeepsOrder", ops()[0].rect.join(",") + ";" + ops()[1].rect.join(","), "100,0,20,20;40,40,10,10");
  ctx.clearRect(0, 0, 160, 80);
  eq("fullClearDropsAll", ops().length, 0);
  ctx.fillStyle = "#00ff00";
  ctx.fillRect(4, 4, 8, 8);
  eq("drawnAfterClear", ops().length, 1);
  eq("paintOps", canvasItem().ops.length, 1);
  eq("paintOpKind", canvasItem().ops[0].op, "fillRect");
  eq("paintItemRect", canvasItem().rect.join(","), "0,0,160,80");
  eq("paintItemClip", canvasItem().clip.join(","), "0,0,160,80");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "canvas test failed: {out:#?}"
    );
    for expected in [
        "contextIdentity",
        "hexRect",
        "alphaColor",
        "transformedRect",
        "restoredTransform",
        "strokeRectValue",
        "fillPathCommands",
        "rectPathCommands",
        "measureWidth",
        "textFontWeight",
        "textAlignCenter",
        "invalidFillStyle",
        "resizeClearsOps",
        "partialKeepsOrder",
        "fullClearDropsAll",
        "paintItemClip",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn canvas_ops_are_validated_and_disconnected_canvases_forget_them() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const canvasItem = () => {
    const paint = JSON.parse(globalThis.__korvid.domPaintList());
    return paint.items.find((item) => item.kind === "canvas") ?? null;
  };
  const canvas = document.createElement("canvas");
  document.body.appendChild(canvas);
  const ctx = canvas.getContext("2d");
  ctx.fillRect(0, 0, 5, 5);
  eq("opsRecorded", canvasItem().ops.length, 1);
  const handle = canvas._handle();

  const badColor = JSON.parse(globalThis.__korvid.domCanvasOp(handle, JSON.stringify({ op: "fillRect", rect: [0, 0, 1, 1], color: "not-a-colour" })));
  eq("badColorOk", badColor.ok, false);
  eq("badColorName", badColor.error.name, "TypeError");
  eq("badColorMessage", badColor.error.message.includes("not a supported colour"), true);
  const badRect = JSON.parse(globalThis.__korvid.domCanvasOp(handle, JSON.stringify({ op: "fillRect", rect: [0, 0, -1, 1], color: "#f00" })));
  eq("badRectOk", badRect.ok, false);
  eq("badRectName", badRect.error.name, "TypeError");
  const badWidth = JSON.parse(globalThis.__korvid.domCanvasOp(handle, JSON.stringify({ op: "strokeRect", rect: [0, 0, 1, 1], color: "#f00", lineWidth: 0 })));
  eq("badWidthOk", badWidth.ok, false);
  const badOp = JSON.parse(globalThis.__korvid.domCanvasOp(handle, JSON.stringify({ op: "drawImage" })));
  eq("badOpOk", badOp.ok, false);
  eq("badOpName", badOp.error.name, "NotSupportedError");
  const badJson = JSON.parse(globalThis.__korvid.domCanvasOp(handle, "{"));
  eq("badJsonOk", badJson.ok, false);
  eq("badJsonName", badJson.error.name, "SyntaxError");
  const notCanvas = JSON.parse(globalThis.__korvid.domCanvasOp(document.body._handle(), JSON.stringify({ op: "fillRect", rect: [0, 0, 1, 1], color: "#f00" })));
  eq("notCanvasOk", notCanvas.ok, false);
  eq("notCanvasName", notCanvas.error.name, "NotSupportedError");
  const unknown = JSON.parse(globalThis.__korvid.domCanvasOp("bogus", JSON.stringify({ op: "fillRect", rect: [0, 0, 1, 1], color: "#f00" })));
  eq("unknownOk", unknown.ok, false);
  eq("unknownName", unknown.error.name, "NotFoundError");
  eq("opsUnchangedByErrors", canvasItem().ops.length, 1);

  // A disconnected canvas forgets its display list and paints nothing.
  canvas.remove();
  eq("removedFromPaint", canvasItem(), null);
  document.body.appendChild(canvas);
  eq("reattachedOpsCleared", canvasItem().ops.length, 0);

  // The bridge reset clears the list too.
  ctx.fillRect(0, 0, 2, 2);
  eq("redrawn", canvasItem().ops.length, 1);
  const reset = JSON.parse(globalThis.__korvid.domCanvasReset(canvas._handle()));
  eq("resetOk", reset.ok, true);
  eq("resetClears", canvasItem().ops.length, 0);
  const measure = JSON.parse(globalThis.__korvid.domCanvasMeasureText(canvas._handle(), "abc", JSON.stringify({ fontSize: 20, fontWeight: 400, fontFamily: null })));
  eq("measureOk", measure.ok, true);
  eq("measureWidth", measure.width, 30);
  const colour = JSON.parse(globalThis.__korvid.domCanvasColor(canvas._handle(), "#0080ff"));
  eq("colorOk", colour.ok, true);
  eq("colorChannels", colour.color.join(","), "0,128,255,1");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "canvas bridge test failed: {out:#?}"
    );
    for expected in [
        "badColorName",
        "badRectOk",
        "badWidthOk",
        "badOpName",
        "badJsonName",
        "notCanvasName",
        "unknownName",
        "removedFromPaint",
        "reattachedOpsCleared",
        "resetClears",
        "measureWidth",
        "colorChannels",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn content_editable_and_textarea_properties_round_trip() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const host = document.createElement("div");
  host.id = "host";
  const child = document.createElement("span");
  host.appendChild(child);
  eq("attrAbsent", host.contentEditable, "inherit");
  eq("isFalseByDefault", host.isContentEditable, false);
  host.contentEditable = "true";
  eq("attrTrue", host.contentEditable, "true");
  eq("getAttrTrue", host.getAttribute("contenteditable"), "true");
  eq("isHost", host.isContentEditable, true);
  eq("childInherits", child.isContentEditable, true);
  host.setAttribute("contenteditable", "");
  eq("attrEmptyReadsTrue", host.contentEditable, "true");
  host.contentEditable = "";
  eq("setEmptyWritesTrue", host.getAttribute("contenteditable"), "true");
  host.setAttribute("contenteditable", "plaintext-only");
  eq("attrPlain", host.contentEditable, "plaintext-only");
  host.setAttribute("contenteditable", "false");
  eq("attrFalse", host.contentEditable, "false");
  eq("falseOverride", host.isContentEditable, false);
  eq("childFalseWhenHostFalse", child.isContentEditable, false);
  host.setAttribute("contenteditable", "true");
  const island = document.createElement("div");
  island.setAttribute("contenteditable", "false");
  const islandChild = document.createElement("em");
  island.appendChild(islandChild);
  host.appendChild(island);
  eq("islandIsFalse", island.isContentEditable, false);
  eq("islandChildIsFalse", islandChild.isContentEditable, false);
  eq("hostStillTrue", host.isContentEditable, true);
  host.contentEditable = "inherit";
  eq("inheritRemovesAttribute", host.hasAttribute("contenteditable"), false);
  eq("inheritReads", host.contentEditable, "inherit");
  const unknown = document.createElement("div");
  unknown.setAttribute("contenteditable", "bogus");
  eq("unknownReadsInherit", unknown.contentEditable, "inherit");

  const textarea = document.createElement("textarea");
  eq("valueEmpty", textarea.value, "");
  eq("defaultEmpty", textarea.defaultValue, "");
  textarea.value = "hello";
  eq("valueSet", textarea.value, "hello");
  eq("textNode", textarea.childNodes.length + ":" + textarea.firstChild.nodeType, "1:3");
  eq("defaultMirrors", textarea.defaultValue, "hello");
  eq("valueEqualsDefault", textarea.value === textarea.defaultValue, true);
  textarea.value = "";
  eq("valueCleared", textarea.value, "");
  eq("childrenCleared", textarea.childNodes.length, 0);
  textarea.defaultValue = "a😀b";
  eq("defaultSet", textarea.defaultValue, "a\u{1F600}b");
  eq("utf16Length", textarea.value.length, 4);
  eq(
    "unfocusedSelection",
    textarea.selectionStart + ":" + textarea.selectionEnd + ":" + textarea.selectionDirection,
    "0:0:none",
  );
  document.body.appendChild(textarea);
  textarea.focus();
  eq("activeTextarea", document.activeElement === textarea, true);
  eq("caretAtEnd", textarea.selectionStart + ":" + textarea.selectionEnd, "4:4");
  eq("directionForward", textarea.selectionDirection, "forward");
  textarea.selectionStart = 1;
  eq("startSetKeepsEnd", textarea.selectionStart + ":" + textarea.selectionEnd, "1:4");
  textarea.selectionEnd = 3;
  eq("endSet", textarea.selectionStart + ":" + textarea.selectionEnd, "1:3");
  textarea.selectionDirection = "backward";
  eq("directionBackward", textarea.selectionDirection, "backward");
  textarea.selectionStart = 99;
  eq("startClamped", textarea.selectionStart + ":" + textarea.selectionEnd, "4:4");
  eq("directionResetForward", textarea.selectionDirection, "forward");
  textarea.value = "xy";
  eq("valueSetResetsCaret", textarea.selectionStart + ":" + textarea.selectionEnd, "2:2");
  const other = document.createElement("div");
  other.setAttribute("tabindex", "0");
  document.body.appendChild(other);
  other.focus();
  eq("blurredSelection", textarea.selectionStart + ":" + textarea.selectionEnd + ":" + textarea.selectionDirection, "0:0:none");
  eq("otherActive", document.activeElement === other, true);

  const editor = document.createElement("div");
  editor.contentEditable = "true";
  editor.textContent = "abc";
  document.body.appendChild(editor);
  editor.focus();
  eq("ceCaretAtEnd", editor.selectionStart + ":" + editor.selectionEnd, "3:3");
  editor.selectionStart = 0;
  editor.selectionEnd = 2;
  eq("ceRange", editor.selectionStart + ":" + editor.selectionEnd, "0:2");
  editor.blur();
  eq("ceBlurred", editor.selectionStart + ":" + editor.selectionEnd + ":" + editor.selectionDirection, "0:0:none");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const view = div();
    for (const line of out) view.child(line);
    return view;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "text editing API test failed: {out:#?}"
    );
    for expected in [
        "attrAbsent",
        "attrTrue",
        "attrEmptyReadsTrue",
        "setEmptyWritesTrue",
        "attrPlain",
        "falseOverride",
        "childFalseWhenHostFalse",
        "islandChildIsFalse",
        "inheritRemovesAttribute",
        "valueSet",
        "valueEqualsDefault",
        "childrenCleared",
        "caretAtEnd",
        "endSet",
        "directionBackward",
        "startClamped",
        "valueSetResetsCaret",
        "blurredSelection",
        "ceRange",
        "ceBlurred",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn textarea_has_browser_like_defaults_wraps_its_text_and_accepts_input_listeners() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const textarea = document.createElement("textarea");
  textarea.value = "a".repeat(40);
  document.body.appendChild(textarea);
  const style = getComputedStyle(textarea);
  eq("display", style.display, "block");
  eq("whiteSpace", style.whiteSpace, "pre-wrap");
  eq("fontFamily", style.fontFamily, "monospace");
  eq("width", style.width, "300px");
  eq("height", style.height, "48px");
  eq("padding", style.paddingTop + ":" + style.paddingLeft, "2px:2px");
  eq("borderWidth", style.borderTopWidth + ":" + style.borderLeftWidth, "1px:1px");
  eq("borderStyle", style.borderTopStyle, "solid");
  eq("borderColor", style.borderTopColor, "rgb(136, 136, 136)");
  const rect = textarea.getBoundingClientRect();
  eq("rectX", rect.x, 8);
  eq("rectY", rect.y, 8);
  eq("rectWidth", rect.width, 306);
  eq("rectHeight", rect.height, 54);
  const paint = JSON.parse(globalThis.__korvid.domPaintList());
  const textItem = paint.items.find((item) => item.kind === "text");
  eq("textItemPresent", textItem !== undefined, true);
  if (textItem !== undefined) {
    eq("textPreservesWhitespace", textItem.preserveWhitespace, true);
    eq("textOrigin", textItem.rect[0] + ":" + textItem.rect[1], "11:11");
    eq("textWidth", textItem.rect[2], 300);
    eq("textWrappedToTwoLines", textItem.rect[3] > 19.2, true);
  }
  const wrapped = document.createElement("div");
  wrapped.setAttribute("contenteditable", "true");
  wrapped.textContent = "a\nb";
  document.body.appendChild(wrapped);
  const wrappedStyle = getComputedStyle(wrapped);
  eq("editingHostWhiteSpace", wrappedStyle.whiteSpace, "pre-wrap");
  const events = [];
  textarea.addEventListener("beforeinput", (event) => events.push("beforeinput:" + event.inputType + ":" + event.data));
  textarea.addEventListener("input", (event) =>
    events.push("input:" + event.inputType + ":" + event.data + ":" + event.isComposing),
  );
  const synthetic = new Event("beforeinput", { bubbles: true, cancelable: true });
  synthetic.inputType = "insertText";
  synthetic.data = "x";
  textarea.dispatchEvent(synthetic);
  const inputEvent = new Event("input", { bubbles: false, cancelable: false });
  inputEvent.inputType = "insertText";
  inputEvent.data = "x";
  inputEvent.isComposing = false;
  textarea.dispatchEvent(inputEvent);
  eq("listeners", events.join("|"), "beforeinput:insertText:x|input:insertText:x:false");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const view = div();
    for (const line of out) view.child(line);
    return view;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "textarea defaults test failed: {out:#?}"
    );
    for expected in [
        "display",
        "whiteSpace",
        "fontFamily",
        "width",
        "height",
        "borderColor",
        "rectWidth",
        "rectHeight",
        "textItemPresent",
        "textPreservesWhitespace",
        "textOrigin",
        "textWrappedToTwoLines",
        "editingHostWhiteSpace",
        "listeners",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn dom_resize_observer_chains_the_prelude_observer_for_descriptor_targets() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  // A descriptor/React ref target: the prelude's ResizeObserver accepts any
  // object with getBoundingClientRect() or an `{ windowId, elementId }` pair.
  const box = { width: 10, height: 20 };
  const ref = {
    getBoundingClientRect() {
      return { x: 1, y: 2, width: box.width, height: box.height };
    },
  };
  const calls = [];
  const observer = new ResizeObserver(function (entries, self) {
    for (const entry of entries) {
      calls.push({
        self: self === observer && this === observer,
        target: entry.target === ref ? "ref" : "other",
        size: [entry.contentRect.width, entry.contentRect.height],
        border: [entry.borderBoxSize[0].inlineSize, entry.borderBoxSize[0].blockSize],
      });
    }
  });
  observer.observe(ref);
  eq("notSynchronous", calls.length, 0);
  globalThis.__korvid_animation_frame(16);
  eq("initialCount", calls.length, 1);
  eq("initialTarget", calls[0] && calls[0].target, "ref");
  eq("initialSelf", calls[0] && calls[0].self, true);
  eq("initialSize", calls[0] && calls[0].size.join(","), "10,20");
  eq("initialBorder", calls[0] && calls[0].border.join(","), "10,20");
  globalThis.__korvid_animation_frame(32);
  eq("unchangedQuiet", calls.length, 1);
  box.width = 30;
  globalThis.__korvid_animation_frame(48);
  eq("changedCount", calls.length, 2);
  eq("changedSize", calls[1] && calls[1].size.join(","), "30,20");
  observer.unobserve(ref);
  box.height = 40;
  globalThis.__korvid_animation_frame(64);
  eq("unobservedQuiet", calls.length, 2);
  observer.observe(ref);
  globalThis.__korvid_animation_frame(80);
  eq("reobserved", calls.length, 3);
  observer.disconnect();
  box.width = 50;
  globalThis.__korvid_animation_frame(96);
  eq("disconnectedQuiet", calls.length, 3);

  // `{ windowId, elementId }` targets are accepted too (host bounds are null
  // headless, so the entry reports zeros).
  const boundsCalls = [];
  const boundsObserver = new ResizeObserver((entries, self) => {
    boundsCalls.push(entries.length + ":" + (self === boundsObserver));
  });
  let boundsError = "none";
  try {
    boundsObserver.observe({ windowId: 1, elementId: "box" });
    globalThis.__korvid_animation_frame(112);
  } catch (error) {
    boundsError = String(error);
  }
  eq("boundsTargetError", boundsError, "none");
  eq("boundsTargetDelivered", boundsCalls.join("|"), "1:true");
  boundsObserver.disconnect();

  // DOM elements still use the host-backed DOM path, and DOM nodes that are
  // neither elements nor descriptor targets are still rejected.
  const element = document.createElement("div");
  element.id = "dom-box";
  element.style.width = "100px";
  element.style.height = "40px";
  document.body.appendChild(element);
  const domLog = [];
  const domObserver = new ResizeObserver((entries) => {
    for (const entry of entries) {
      domLog.push(entry.target.id + ":" + entry.contentBoxSize[0].inlineSize + "x" + entry.contentBoxSize[0].blockSize);
    }
  });
  domObserver.observe(element);
  await Promise.resolve();
  eq("domElement", domLog.join("|"), "dom-box:100x40");
  domObserver.disconnect();
  let textError = "none";
  try {
    new ResizeObserver(() => {}).observe(document.createTextNode("x"));
  } catch (error) {
    textError = error instanceof TypeError ? "TypeError" : String(error);
  }
  eq("textNodeRejected", textError, "TypeError");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const view = div();
    for (const line of out) view.child(line);
    return view;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "resize observer chaining test failed: {out:#?}"
    );
    for expected in [
        "notSynchronous",
        "initialCount",
        "initialTarget",
        "initialSelf",
        "initialSize",
        "initialBorder",
        "unchangedQuiet",
        "changedCount",
        "changedSize",
        "unobservedQuiet",
        "reobserved",
        "disconnectedQuiet",
        "boundsTargetError",
        "boundsTargetDelivered",
        "domElement",
        "textNodeRejected",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn window_delegates_realm_globals_and_keeps_its_window_members() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const delegates = [
    "requestAnimationFrame",
    "cancelAnimationFrame",
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "queueMicrotask",
    "matchMedia",
    "navigator",
    "performance",
    "crypto",
    "ResizeObserver",
    "MutationObserver",
    "Node",
    "Element",
    "HTMLElement",
    "Text",
    "Comment",
    "Document",
    "DocumentFragment",
    "DOMException",
    "DOMRect",
    "NodeList",
    "HTMLCollection",
    "Event",
    "CustomEvent",
    "EventTarget",
  ];
  eq("delegatesMatchGlobals", delegates.filter((name) => window[name] !== globalThis[name]).join(","), "");
  eq("delegatesAreGlobalValues", window.Element === globalThis.Element && window.Document === globalThis.Document && window.Event === globalThis.Event, true);
  eq("navigatorIdentity", window.navigator === globalThis.navigator, true);
  eq("constructorsPresent", ["Node", "Element", "HTMLElement", "Text", "Comment", "Document", "DocumentFragment", "DOMException", "NodeList", "HTMLCollection", "Event", "CustomEvent", "EventTarget"].filter((name) => typeof window[name] !== "function").join(","), "");
  eq("timersPresent", ["requestAnimationFrame", "cancelAnimationFrame", "setTimeout", "clearTimeout", "setInterval", "clearInterval", "queueMicrotask"].filter((name) => typeof window[name] !== "function").join(","), "");
  eq("observersPresent", typeof window.ResizeObserver === "function" && typeof window.MutationObserver === "function", true);
  eq("matchMediaPresent", typeof window.matchMedia === "function" && window.matchMedia === globalThis.matchMedia, true);
  eq("globalsPresent", typeof window.performance === "object" && typeof window.crypto === "object", true);
  eq("domRectAbsent", window.DOMRect, undefined);
  eq("selfReferences", window.window === window && window.self === window && window.parent === window && window.top === window && window.frames === window, true);
  eq("devicePixelRatio", window.devicePixelRatio, 1);
  eq("windowDocument", window.document === document, true);
  eq("windowSpecific", typeof window.getComputedStyle === "function" && typeof window.innerWidth === "number" && typeof window.innerHeight === "number" && typeof window.addEventListener === "function" && typeof window.removeEventListener === "function" && typeof window.dispatchEvent === "function", true);
  eq("absentGlobalsUndefined", ["getSelection", "IntersectionObserver", "localStorage", "sessionStorage", "open", "postMessage", "location", "screen", "history", "visualViewport"].filter((name) => window[name] !== undefined).join(","), "");
  let heard = 0;
  const listener = () => { heard += 1; };
  window.addEventListener("probe", listener);
  window.dispatchEvent(new Event("probe"));
  window.removeEventListener("probe", listener);
  window.dispatchEvent(new Event("probe"));
  eq("windowEventTarget", heard, 1);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "window delegation test failed: {out:#?}"
    );
    for expected in [
        "delegatesMatchGlobals",
        "delegatesAreGlobalValues",
        "navigatorIdentity",
        "constructorsPresent",
        "timersPresent",
        "observersPresent",
        "matchMediaPresent",
        "globalsPresent",
        "domRectAbsent",
        "selfReferences",
        "devicePixelRatio",
        "windowDocument",
        "windowSpecific",
        "absentGlobalsUndefined",
        "windowEventTarget",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn owner_document_is_the_document_wrapper_for_every_other_node() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const element = document.createElement("div");
  const text = document.createTextNode("x");
  const comment = document.createComment("y");
  const fragment = document.createDocumentFragment();
  eq("documentNull", document.ownerDocument, null);
  eq("body", document.body.ownerDocument === document, true);
  eq("documentElement", document.documentElement.ownerDocument === document, true);
  eq("head", document.head.ownerDocument === document, true);
  eq("element", element.ownerDocument === document, true);
  eq("text", text.ownerDocument === document, true);
  eq("comment", comment.ownerDocument === document, true);
  eq("fragment", fragment.ownerDocument === document, true);
  eq("detachedAfterAttach", element.ownerDocument === document, true);
  document.body.appendChild(element);
  eq("connected", element.ownerDocument === document, true);
  element.remove();
  eq("stillDocument", element.ownerDocument === document, true);
  eq("proto", "ownerDocument" in Node.prototype, true);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "ownerDocument test failed: {out:#?}"
    );
}

#[test]
fn document_fragment_insertion_text_content_query_and_observers() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const nameOf = (error) => (error && error.name) || String(error);
  const fragment = document.createDocumentFragment();
  eq("instance", fragment instanceof DocumentFragment && fragment instanceof Node, true);
  eq("type", fragment.nodeType, 11);
  eq("name", fragment.nodeName, "#document-fragment");
  eq("owner", fragment.ownerDocument === document, true);
  eq("parentNull", fragment.parentNode, null);
  eq("notConnected", fragment.isConnected, false);
  const a = document.createElement("span");
  a.id = "a";
  const text = document.createTextNode("hello");
  const comment = document.createComment("note");
  const returned = fragment.appendChild(a);
  eq("appendReturnsChild", returned, a);
  fragment.appendChild(text);
  fragment.appendChild(comment);
  eq("childrenOfFragment", fragment.childNodes.length, 3);
  eq("firstLast", fragment.firstChild === a && fragment.lastChild === comment && fragment.firstElementChild === a, true);
  eq("childParentIsFragment", a.parentNode === fragment && text.parentNode === fragment, true);
  eq("fragmentText", fragment.textContent, "hello");
  eq("querySelector", fragment.querySelector("span") === a, true);
  eq("querySelectorAll", fragment.querySelectorAll("span").length, 1);
  eq("querySelectorAllMatches", fragment.querySelectorAll("*").length, 1);
  eq("getElementById", fragment.getElementById("a") === a, true);
  eq("getElementByIdMissing", fragment.getElementById("missing"), null);

  const parent = document.createElement("div");
  document.body.appendChild(parent);
  const existing = document.createElement("em");
  parent.appendChild(existing);
  parent.appendChild(fragment);
  eq("insertedOrder", Array.from(parent.childNodes).map((node) => node.nodeName).join(","), "em,span,#text,#comment");
  eq("fragmentEmptied", fragment.childNodes.length, 0);
  eq("fragmentStillDetached", fragment.parentNode, null);
  eq("childrenParent", a.parentNode === parent && text.parentNode === parent && comment.parentNode === parent, true);
  eq("connectedChildren", a.isConnected && text.isConnected, true);
  eq("fragmentNotConnected", fragment.isConnected, false);
  eq("siblings", parent.firstChild === existing && existing.nextSibling === a && a.nextSibling === text, true);

  const before = document.createElement("div");
  const reference = document.createElement("i");
  before.appendChild(reference);
  const ins = document.createDocumentFragment();
  const one = document.createElement("b");
  const two = document.createElement("u");
  ins.appendChild(one);
  ins.appendChild(two);
  const insReturn = before.insertBefore(ins, reference);
  eq("insertBeforeReturnsFragment", insReturn, ins);
  eq("insertBeforeOrder", Array.from(before.children).map((node) => node.nodeName).join(","), "b,u,i");
  eq("insertBeforeEmptied", ins.childNodes.length, 0);

  const outer = document.createDocumentFragment();
  const inner = document.createDocumentFragment();
  const nested = document.createElement("p");
  inner.appendChild(nested);
  outer.appendChild(inner);
  eq("fragmentIntoFragment", outer.childNodes.length === 1 && outer.firstChild === nested && inner.childNodes.length === 0, true);
  eq("outerParentLink", nested.parentNode === outer, true);

  const nestedParent = document.createElement("div");
  const nestedChild = document.createElement("div");
  const nestedLeaf = document.createElement("span");
  nestedParent.appendChild(nestedChild);
  nestedChild.appendChild(nestedLeaf);
  const own = document.createDocumentFragment();
  own.appendChild(nestedParent);
  let selfError = "none";
  try {
    own.appendChild(own);
  } catch (error) {
    selfError = nameOf(error);
  }
  eq("fragmentIntoSelf", selfError, "HierarchyRequestError");
  let descendantError = "none";
  try {
    nestedLeaf.appendChild(own);
  } catch (error) {
    descendantError = nameOf(error);
  }
  eq("fragmentIntoDescendant", descendantError, "HierarchyRequestError");
  let insertDescendantError = "none";
  try {
    nestedLeaf.insertBefore(own, null);
  } catch (error) {
    insertDescendantError = nameOf(error);
  }
  eq("insertFragmentIntoDescendant", insertDescendantError, "HierarchyRequestError");
  eq("fragmentIntactAfterFailure", own.childNodes.length === 1 && own.firstChild === nestedParent, true);

  const replaceParent = document.createElement("div");
  const old = document.createElement("em");
  replaceParent.appendChild(old);
  const replacement = document.createDocumentFragment();
  const r1 = document.createElement("b");
  const r2 = document.createElement("b");
  replacement.appendChild(r1);
  replacement.appendChild(r2);
  const replaced = replaceParent.replaceChild(replacement, old);
  eq("replaceReturnsOld", replaced, old);
  eq("replaceOrder", Array.from(replaceParent.children).map((node) => node.nodeName).join(","), "b,b");
  eq("replaceOldDetached", old.parentNode, null);
  eq("replacementEmptied", replacement.childNodes.length, 0);

  const tc = document.createDocumentFragment();
  tc.appendChild(document.createElement("span"));
  tc.appendChild(document.createTextNode("one"));
  tc.appendChild(document.createComment("skip"));
  tc.appendChild(document.createTextNode("two"));
  eq("fragmentTextConcat", tc.textContent, "onetwo");
  tc.textContent = "solo";
  eq("fragmentTextSet", tc.textContent, "solo");
  eq("fragmentTextSetOneNode", tc.childNodes.length === 1 && tc.firstChild.nodeType === 3, true);
  tc.textContent = "";
  eq("fragmentTextClear", tc.childNodes.length, 0);
  eq("fragmentTextClearValue", tc.textContent, "");

  const obsParent = document.createElement("div");
  document.body.appendChild(obsParent);
  const anchor = document.createElement("div");
  obsParent.appendChild(anchor);
  const records = [];
  const parentObserver = new MutationObserver((batch) => records.push(...batch));
  parentObserver.observe(obsParent, { childList: true });
  const moving = document.createDocumentFragment();
  const m1 = document.createElement("span");
  const m2 = document.createElement("em");
  moving.appendChild(m1);
  moving.appendChild(m2);
  obsParent.appendChild(moving);
  await Promise.resolve();
  eq("fragmentOneRecord", records.length, 1);
  eq("fragmentRecordTarget", records[0].target === obsParent, true);
  eq("fragmentRecordAdded", records[0].addedNodes.length === 2 && records[0].addedNodes[0] === m1 && records[0].addedNodes[1] === m2, true);
  eq("fragmentRecordSiblings", records[0].previousSibling === anchor && records[0].nextSibling === null, true);
  eq("fragmentRecordRemovedEmpty", records[0].removedNodes.length, 0);
  eq("fragmentNotInAdded", Array.from(records[0].addedNodes).includes(moving), false);
  eq("fragmentEmptiedAfterRecord", moving.childNodes.length, 0);
  const empty = document.createDocumentFragment();
  obsParent.appendChild(empty);
  await Promise.resolve();
  eq("emptyFragmentRecord", records.length === 2 && records[1].addedNodes.length === 0, true);
  parentObserver.disconnect();

  const inside = [];
  const fragObserver = new MutationObserver((batch) => inside.push(...batch));
  const observed = document.createDocumentFragment();
  fragObserver.observe(observed, { childList: true, subtree: true });
  const insideChild = document.createElement("span");
  observed.appendChild(insideChild);
  const insideText = document.createTextNode("x");
  insideChild.appendChild(insideText);
  insideText.data = "y";
  await Promise.resolve();
  eq("insideRecordCount", inside.length, 2);
  eq("insideRecordTargets", inside[0].target === observed && inside[0].addedNodes[0] === insideChild, true);
  eq("insideSubtreeRecord", inside[1].target === insideChild && inside[1].addedNodes[0] === insideText, true);
  fragObserver.disconnect();

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "document fragment test failed: {out:#?}"
    );
    for expected in [
        "instance",
        "insertedOrder",
        "fragmentEmptied",
        "insertBeforeOrder",
        "fragmentIntoFragment",
        "fragmentIntoSelf",
        "insertFragmentIntoDescendant",
        "replaceOrder",
        "fragmentTextConcat",
        "fragmentTextSet",
        "fragmentOneRecord",
        "fragmentRecordAdded",
        "emptyFragmentRecord",
        "insideRecordCount",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn create_element_ns_namespace_uri_and_create_event() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const nameOf = (error) => (error && error.name) || String(error);
  const html = document.createElement("div");
  eq("htmlNamespace", html.namespaceURI, "http://www.w3.org/1999/xhtml");
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "SVGCircle");
  eq("svgNamespace", svg.namespaceURI, "http://www.w3.org/2000/svg");
  eq("svgLowercased", svg.localName + ":" + svg.tagName + ":" + svg.nodeName, "svgcircle:SVGCIRCLE:svgcircle");
  eq("svgInstance", svg instanceof Element && svg instanceof Node, true);
  const plain = document.createElementNS(null, "x-foo");
  eq("nullNamespace", plain.namespaceURI, null);
  eq("undefinedNamespace", document.createElementNS(undefined, "y").namespaceURI, null);
  eq("createElementStillHtml", document.createElement("span").namespaceURI, "http://www.w3.org/1999/xhtml");
  const typeError = (fn) => {
    try {
      fn();
      return "none";
    } catch (error) {
      return error instanceof TypeError ? "TypeError" : nameOf(error);
    }
  };
  eq("namespaceType", typeError(() => document.createElementNS(42, "div")), "TypeError");
  eq("qualifiedType", typeError(() => document.createElementNS(null, 42)), "TypeError");
  eq("noNamespaceArg", typeError(() => document.createElementNS()), "TypeError");

  const event = document.createEvent("Event");
  eq("eventInstance", event instanceof Event, true);
  eq("eventUninitializedType", event.type, "");
  event.initEvent("ping", true, true);
  eq("eventInit", event.type + ":" + event.bubbles + ":" + event.cancelable, "ping:true:true");
  const seen = [];
  const listener = (received) => seen.push(received.type + ":" + received.bubbles + ":" + received.cancelable);
  document.body.addEventListener("ping", listener);
  document.body.dispatchEvent(event);
  document.body.removeEventListener("ping", listener);
  eq("eventDispatched", seen.join(","), "ping:true:true");

  const custom = document.createEvent("CustomEvent");
  eq("customInstance", custom instanceof CustomEvent && custom instanceof Event, true);
  custom.initCustomEvent("gesture", true, true, { kind: "tap" });
  eq("customInit", custom.type + ":" + custom.bubbles + ":" + custom.cancelable + ":" + custom.detail.kind, "gesture:true:true:tap");
  const details = [];
  const customListener = (received) => details.push(received.type + ":" + received.detail.kind);
  document.body.addEventListener("gesture", customListener);
  document.body.dispatchEvent(custom);
  document.body.removeEventListener("gesture", customListener);
  eq("customDispatched", details.join(","), "gesture:tap");

  let unsupported = "none";
  let unsupportedIsException = false;
  try {
    document.createEvent("MouseEvent");
  } catch (error) {
    unsupported = nameOf(error);
    unsupportedIsException = error instanceof DOMException;
  }
  eq("unsupportedName", unsupported, "NotSupportedError");
  eq("unsupportedIsDomException", unsupportedIsException, true);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "createElementNS/createEvent test failed: {out:#?}"
    );
    for expected in [
        "htmlNamespace",
        "svgNamespace",
        "svgLowercased",
        "nullNamespace",
        "namespaceType",
        "qualifiedType",
        "eventInit",
        "eventDispatched",
        "customInit",
        "customDispatched",
        "unsupportedName",
        "unsupportedIsDomException",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn document_readiness_visibility_focus_and_current_script() {
    let out = lines(
        r##"
import { div } from "korvid";
import "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  eq("readyState", document.readyState, "complete");
  eq("visibilityState", document.visibilityState, "visible");
  eq("hidden", document.hidden, false);
  eq("currentScript", document.currentScript, null);
  eq("hasFocusType", typeof document.hasFocus, "function");
  eq("hasFocusHeadless", document.hasFocus(), false);
  eq("windowHasFocusAbsent", typeof window.hasFocus, "undefined");

  function App() {
    // Headless hosts register no GPUI DOM window, so hasFocus stays false.
    eq("hasFocusAtRender", document.hasFocus(), false);
    const root = div();
    for (const line of out) root.child(line);
    return root;
  }

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "document state test failed: {out:#?}"
    );
    for expected in [
        "readyState",
        "visibilityState",
        "hidden",
        "currentScript",
        "hasFocusType",
        "hasFocusHeadless",
        "windowHasFocusAbsent",
        "hasFocusAtRender",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn window_match_media_evaluates_the_supported_query_subset() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  const throwing = (fn) => {
    try {
      fn();
      return "none";
    } catch (error) {
      return error instanceof TypeError ? "TypeError" : String(error);
    }
  };
  eq("windowMatchMedia", typeof window.matchMedia, "function");
  eq("globalMatchMedia", window.matchMedia === globalThis.matchMedia && typeof globalThis.matchMedia === "function", true);
  eq("noGlobalConstructor", typeof globalThis.MediaQueryList, "undefined");
  eq("noArgsThrows", throwing(() => window.matchMedia()), "TypeError");
  eq("nonCoercibleThrows", throwing(() => window.matchMedia(Object.create(null))), "TypeError");
  eq("coercedMedia", window.matchMedia(42).media, "42");
  const xterm = window.matchMedia("screen and (resolution: 1dppx)");
  eq("mediaEcho", xterm.media, "screen and (resolution: 1dppx)");
  eq("matchesInitial", xterm.matches, true);
  const matches = (query) => window.matchMedia(query).matches;
  eq("defaultViewport", window.innerWidth + "x" + window.innerHeight, "800x600");
  eq("widthEq", matches("(width: 800px)"), true);
  eq("widthNe", matches("(width: 799px)"), false);
  eq("minWidth", matches("(min-width: 800px)"), true);
  eq("minWidthOver", matches("(min-width: 801px)"), false);
  eq("maxWidth", matches("(max-width: 800px)"), true);
  eq("maxWidthUnder", matches("(max-width: 799px)"), false);
  eq("heightEq", matches("(height: 600px)"), true);
  eq("minHeight", matches("(min-height: 600px)"), true);
  eq("maxHeight", matches("(max-height: 599px)"), false);
  eq("unitlessZero", matches("(min-width: 0)"), true);
  eq("unitlessLength", matches("(min-width: 800)"), false);
  eq("negativeLength", matches("(min-width: -10px)"), false);
  eq("mediaTypes", [matches("all"), matches("screen"), matches("print"), matches("speech")].join(","), "true,true,false,false");
  eq("onlyScreen", matches("only screen and (min-width: 800px)"), true);
  eq("onlyScreenOver", matches("only screen and (min-width: 900px)"), false);
  eq("notScreen", matches("not screen"), false);
  eq("notPrint", matches("not print"), true);
  eq("notCondition", matches("not (min-width: 900px)"), true);
  eq("notConditionFalse", matches("not (min-width: 800px)"), false);
  eq("andChain", matches("(min-width: 600px) and (max-width: 900px)"), true);
  eq("andChainFalse", matches("(min-width: 900px) and (max-width: 1000px)"), false);
  eq("commaList", matches("print, screen and (min-width: 800px)"), true);
  eq("commaListFalse", matches("print, (max-width: 100px)"), false);
  eq("resolutionUnits", [
    matches("(resolution: 1x)"),
    matches("(resolution: 96dpi)"),
    matches("(resolution: 90dpi)"),
    matches("(min-resolution: 37dpcm)"),
    matches("(min-resolution: 0.9dppx)"),
    matches("(max-resolution: 0.5dppx)"),
  ].join(","), "true,true,false,true,true,false");
  eq("webkitRatio", [
    matches("(-webkit-min-device-pixel-ratio: 1)"),
    matches("(-webkit-max-device-pixel-ratio: 2)"),
    matches("(-webkit-device-pixel-ratio: 2)"),
  ].join(","), "true,true,false");
  eq("prefersColorScheme", [matches("(prefers-color-scheme: light)"), matches("(prefers-color-scheme: dark)")].join(","), "true,false");
  eq("orientationLandscape", matches("(orientation: landscape)"), true);
  eq("orientationPortrait", matches("(orientation: portrait)"), false);
  eq("unknownFeature", matches("(color: 8)"), false);
  eq("unknownName", matches("(min-frobnicate: 1px)"), false);
  eq("booleanFeature", matches("(color)"), false);
  eq("malformed", [
    matches("screen and ("),
    matches(""),
    matches("not"),
    matches("only (min-width: 1px)"),
    matches("garbage !"),
  ].join(","), "false,false,false,false,false");
  setViewport(400, 600);
  eq("resizedWidth", matches("(min-width: 500px)"), false);
  eq("resizedHeight", matches("(min-height: 600px)"), true);
  eq("resizedOrientation", [matches("(orientation: portrait)"), matches("(orientation: landscape)")].join(","), "true,false");
  eq("liveListRefreshed", xterm.matches, true);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "matchMedia evaluation test failed: {out:#?}"
    );
    for expected in [
        "windowMatchMedia",
        "globalMatchMedia",
        "noGlobalConstructor",
        "noArgsThrows",
        "nonCoercibleThrows",
        "coercedMedia",
        "mediaEcho",
        "matchesInitial",
        "defaultViewport",
        "unitlessZero",
        "unitlessLength",
        "mediaTypes",
        "commaList",
        "notCondition",
        "resolutionUnits",
        "webkitRatio",
        "prefersColorScheme",
        "orientationLandscape",
        "unknownFeature",
        "malformed",
        "resizedWidth",
        "resizedOrientation",
        "liveListRefreshed",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn media_query_list_dispatches_change_only_on_matches_flips() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  setViewport(800, 600);
  const query = "(min-width: 500px)";
  const list = window.matchMedia(query);
  eq("initialMatches", list.matches, true);
  const events = [];
  const handler = function (event) {
    events.push([
      "listener",
      event.type,
      event instanceof Event,
      event.bubbles,
      event.cancelable,
      event.target === list,
      this === list,
      event.matches,
      event.media,
      list.matches,
    ].join(":"));
  };
  const legacy = function (event) {
    events.push(["legacy", event.matches, event.media].join(":"));
  };
  const onchange = function (event) {
    events.push(["onchange", event.matches].join(":"));
  };
  list.addEventListener("change", handler);
  list.addListener(legacy);
  list.addListener(legacy);
  list.onchange = onchange;
  eq("noEventBeforeChange", events.length, 0);

  setViewport(400, 600);
  eq("flipped", list.matches, false);
  eq("flipEvents", events.join("|"), [
    "listener:change:true:false:false:true:true:false:(min-width: 500px):false",
    "legacy:false:(min-width: 500px)",
    "onchange:false",
  ].join("|"));
  setViewport(420, 600);
  eq("unflippedQuiet", events.length, 3);

  list.removeListener(legacy);
  setViewport(800, 600);
  eq("flippedBack", list.matches, true);
  eq("afterRemoveLegacy", events.slice(3).join("|"), [
    "listener:change:true:false:false:true:true:true:(min-width: 500px):true",
    "onchange:true",
  ].join("|"));

  list.removeEventListener("change", handler);
  setViewport(400, 600);
  eq("afterRemoveListener", events.slice(5).join("|"), "onchange:false");

  list.onchange = null;
  setViewport(800, 600);
  eq("afterClearOnchange", events.length, 6);

  const narrow = window.matchMedia("(max-width: 300px)");
  const wide = window.matchMedia("(min-width: 500px)");
  const flips = [];
  narrow.addEventListener("change", (event) => flips.push("narrow:" + event.matches));
  wide.addEventListener("change", (event) => flips.push("wide:" + event.matches));
  setViewport(400, 600);
  eq("onlyFlippedListFires", flips.join("|"), "wide:false");
  setViewport(250, 600);
  eq("eachFlippedListFires", flips.join("|"), "wide:false|narrow:true");

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "matchMedia change dispatch test failed: {out:#?}"
    );
    for expected in [
        "initialMatches",
        "noEventBeforeChange",
        "flipped",
        "flipEvents",
        "unflippedQuiet",
        "flippedBack",
        "afterRemoveLegacy",
        "afterRemoveListener",
        "afterClearOnchange",
        "onlyFlippedListFires",
        "eachFlippedListFires",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}

#[test]
fn media_query_list_is_an_event_target_with_legacy_and_onchange_edges() {
    let out = lines(
        r##"
import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  const out = [];
  const eq = (name, actual, expected) => {
    out.push(name + "=" + (actual === expected ? "ok" : "FAIL(" + String(actual) + " != " + String(expected) + ")"));
  };
  setViewport(400, 600);
  const list = window.matchMedia("(min-width: 500px)");
  eq("eventTarget", list instanceof EventTarget && typeof list.dispatchEvent === "function" && typeof list.addEventListener === "function" && typeof list.removeEventListener === "function", true);
  eq("matchesBefore", list.matches, false);

  let synthetic = 0;
  const handler = () => {
    synthetic += 1;
  };
  list.addListener(handler);
  list.addListener(handler);
  eq("dispatchReturn", list.dispatchEvent(new Event("change")), true);
  eq("dispatchReachesAddListener", synthetic, 1);
  list.removeListener(handler);
  list.dispatchEvent(new Event("change"));
  eq("removeListenerStops", synthetic, 1);

  let throughOnchange = 0;
  list.onchange = () => {
    throughOnchange += 1;
  };
  eq("onchangeGetter", typeof list.onchange, "function");
  list.dispatchEvent(new Event("change"));
  eq("onchangeReachedByDispatchEvent", throughOnchange, 1);
  list.onchange = 5;
  eq("onchangeNonFunctionCleared", list.onchange, null);
  list.dispatchEvent(new Event("change"));
  eq("onchangeClearedQuiet", throughOnchange, 1);

  let firstCalls = 0;
  let secondCalls = 0;
  const temp = window.matchMedia("(min-width: 500px)");
  temp.onchange = () => {
    firstCalls += 1;
  };
  temp.onchange = () => {
    secondCalls += 1;
  };
  setViewport(800, 600);
  eq("onchangeReplaced", temp.matches + ":" + firstCalls + ":" + secondCalls, "true:0:1");

  let counted = 0;
  const counter = () => {
    counted += 1;
  };
  list.addListener(counter);
  list.addListener(null);
  list.addListener(undefined);
  list.addListener(counter);
  list.removeListener(null);
  setViewport(400, 600);
  eq("duplicateAndNullIgnored", counted, 1);

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () => {
    const root = div();
    for (const line of out) root.child(line);
    return root;
  });
}
"##,
    );
    assert!(
        out.iter().all(|line| line.ends_with("=ok")),
        "matchMedia event target test failed: {out:#?}"
    );
    for expected in [
        "eventTarget",
        "matchesBefore",
        "dispatchReturn",
        "dispatchReachesAddListener",
        "removeListenerStops",
        "onchangeGetter",
        "onchangeReachedByDispatchEvent",
        "onchangeNonFunctionCleared",
        "onchangeClearedQuiet",
        "onchangeReplaced",
        "duplicateAndNullIgnored",
    ] {
        assert!(
            out.iter().any(|line| line.starts_with(&format!("{expected}="))),
            "{out:?}"
        );
    }
}
