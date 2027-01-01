# WASM language package acceptance fixture

These tarballs are unmodified npm registry packages, checked in so
`crates/cli/tests/conformance.rs` can prove Oniguruma/TextMate tokenization and
Tree-sitter parsing run under Korvid without network access.

| File | Package | Version | Licence | SHA-512 SRI |
|---|---|---|---|---|
| `vscode-oniguruma-1.7.0.tgz` | `vscode-oniguruma` | 1.7.0 | MIT | `sha512-L9WMGRfrjOhgHSdOYgCt/yRMsXzLDJSL7BPrOZt73gU0iWO4mpqzqQzOz5srxqTvMBaR0XZTSrVWo4j55Rc6cA==` |
| `vscode-textmate-9.4.1.tgz` | `vscode-textmate` | 9.4.1 | MIT | `sha512-E783VjU3LhOf9CPCZno+lL/zLtLJzFCBaCXobHiOW1Z6PdWeW0RQy3StXtuEUWyklSbXj2e623EOe7utDmQGOg==` |
| `vscode-tree-sitter-wasm-0.3.1.tgz` | `@vscode/tree-sitter-wasm` | 0.3.1 | MIT | `sha512-RJFoomET6FajjG511fmQxeBQfU6M24a0aFZPqpid+ttIxanWf1VGytBG0UmsGjt07qmIPJS8U31D+aecuCucsQ==` |

Fetched from the npm registry on 2027-01-01 with `npm pack <name>@<version>`.
The tarballs exist only for the offline acceptance test, which extracts them
into a temporary Korvid store and never touches the network.
`@vscode/tree-sitter-wasm` ships 17 grammars (about 22 MB unpacked); the test
imports only `wasm/tree-sitter.wasm`, `wasm/tree-sitter-javascript.wasm` and
`wasm/tree-sitter-typescript.wasm`, so only those enter the project.
