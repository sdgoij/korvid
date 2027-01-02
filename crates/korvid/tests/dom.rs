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
