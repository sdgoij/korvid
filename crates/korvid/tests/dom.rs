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
