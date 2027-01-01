import { test, expect } from "korvid/test";
import { loadWASM, OnigScanner, OnigString } from "../src/adapters/vscode-oniguruma.js";
import { Registry, INITIAL, parseRawGrammar } from "../src/adapters/vscode-textmate.js";
import { Parser, Language, Query } from "../src/adapters/tree-sitter.js";
import onigWasm from "vscode-oniguruma/release/onig.wasm";
import treeSitterWasm from "@vscode/tree-sitter-wasm/wasm/tree-sitter.wasm";
import javascriptWasm from "@vscode/tree-sitter-wasm/wasm/tree-sitter-javascript.wasm";
import typescriptWasm from "@vscode/tree-sitter-wasm/wasm/tree-sitter-typescript.wasm";

const GRAMMAR = {
  scopeName: "source.demo",
  patterns: [{ include: "#keywords" }, { include: "#strings" }, { include: "#numbers" }],
  repository: {
    keywords: { match: "\\b(if|else|return|function)\\b", name: "keyword.control.demo" },
    strings: { match: "\"([^\"\\\\]|\\\\.)*\"", name: "string.quoted.double.demo" },
    numbers: { match: "\\b[0-9]+\\b", name: "constant.numeric.demo" },
  },
};

test("oniguruma wasm loads and scans", async () => {
  await loadWASM({ data: onigWasm });
  const scanner = new OnigScanner(["\\bfoo\\b"]);
  const match = scanner.findNextMatchSync("a foo b", 0);
  expect(match.captureIndices[0].start).toBe(2);
  expect(match.captureIndices[0].end).toBe(5);
});

test("textmate tokenizes a grammar with oniguruma wasm", async () => {
  await loadWASM({ data: onigWasm });
  const registry = new Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns) => new OnigScanner(patterns),
      createOnigString: (text) => new OnigString(text),
    }),
    loadGrammar: async (scopeName) => {
      if (scopeName === "source.demo") {
        return parseRawGrammar(JSON.stringify(GRAMMAR), "demo.json");
      }
      return null;
    },
  });
  registry.setTheme({ name: "demo", settings: [{ settings: { foreground: "#ffffff" } }] });
  const grammar = await registry.loadGrammarWithConfiguration("source.demo", 1, {});
  expect(grammar).toBeTruthy();
  const line = "if (x) return \"hi\" + 42";
  const result = grammar.tokenizeLine(line, INITIAL);
  const tokens = result.tokens.map((token) => [
    line.slice(token.startIndex, token.endIndex),
    token.scopes[token.scopes.length - 1],
  ]);
  expect(tokens).toEqual([
    ["if", "keyword.control.demo"],
    [" (x) ", "source.demo"],
    ["return", "keyword.control.demo"],
    [" ", "source.demo"],
    ["\"hi\"", "string.quoted.double.demo"],
    [" + ", "source.demo"],
    ["42", "constant.numeric.demo"],
  ]);
});

test("tree-sitter parses javascript and queries typescript", async () => {
  await Parser.init({ wasmBinary: treeSitterWasm });
  const js = await Language.load(javascriptWasm);
  const parser = new Parser();
  parser.setLanguage(js);
  const tree = parser.parse("function greet(name) { return 'hi ' + name; }");
  expect(tree.rootNode.type).toBe("program");
  const fn = tree.rootNode.child(0);
  expect(fn.type).toBe("function_declaration");
  expect(fn.childForFieldName("name").text).toBe("greet");

  await Parser.init({ wasmBinary: treeSitterWasm });
  const ts = await Language.load(typescriptWasm);
  const tsParser = new Parser();
  tsParser.setLanguage(ts);
  const tsTree = tsParser.parse("const total: number = add(1, 2);");
  const query = new Query(
    ts,
    "(lexical_declaration (variable_declarator name: (identifier) @name value: (call_expression) @call))",
  );
  const matches = query.matches(tsTree.rootNode);
  expect(matches.length).toBe(1);
  const captures = matches[0].captures.map((capture) => [capture.name, capture.node.text]);
  expect(captures).toEqual([
    ["name", "total"],
    ["call", "add(1, 2)"],
  ]);
  query.delete();
});
