# Korvid developer tasks.
#
# One place for the commands in CONTRIBUTING.md. `.github/workflows/ci.yml`
# runs the same recipes; if the two disagree, CI is the truth.
#
#   just            list what is here
#   just gate       everything CI runs, before committing
#   just fast       the inner loop while a change is still in progress

set minimum-version := "1.56.0"
set shell := ["sh", "-cu"]

cargo := "cargo"
tsc := "tsc"

# List the recipes.
default:
    @just --list

# Check formatting and whitespace. This is the whole gate for docs-only changes.
fmt:
    {{cargo}} fmt --all --check
    @if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then git --no-pager diff --check; fi

# Rewrite formatting in place.
fmt-fix:
    {{cargo}} fmt --all

# Lints, with warnings treated as errors.
clippy:
    {{cargo}} clippy --workspace --all-targets -- -D warnings

# Licences, advisories, yanked crates and sources (needs `cargo-deny`).
deny:
    {{cargo}} deny check

# Regenerate types/korvid.d.ts from the Rust contract schema.
types-fix:
    {{cargo}} run --quiet -p contract

# Check the generated contract and type-check it with its usage fixture (needs `tsc` on PATH).
types:
    {{cargo}} run --quiet -p contract -- --check
    {{tsc}} --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler --lib ES2022,DOM types/korvid.d.ts types/api-usage.ts

# The workspace suite.
test:
    {{cargo}} test --workspace

# One crate: `just test-crate korvid`.
test-crate crate:
    {{cargo}} test -p {{crate}}

# Compile the C N-API fixture with the platform toolchain and load it through
# the bridge in disk and compiled builds. Set KORVID_REQUIRE_C_COMPILER=1 to
# fail instead of skipping when no compiler is available.
test-napi:
    {{cargo}} test -p cli --test conformance napi_addon_loads_in_disk_and_compiled_builds
    {{cargo}} test -p cli --test conformance napi9_addon_is_rejected_by_the_napi8_bridge
    {{cargo}} test -p cli --features napi9 --test conformance napi9_addon_loads_in_disk_and_compiled_builds
    {{cargo}} test -p cli --test conformance napi10_addon_is_rejected_by_the_lower_bridge
    {{cargo}} test -p cli --features napi10 --test conformance napi10_addon_loads_in_disk_and_compiled_builds
    {{cargo}} test -p cli --test conformance bindings_shim_loads_admitted_addon_in_disk_and_compiled_builds
    {{cargo}} test -p cli --test conformance native_asset_plugin_loads_shared_library_in_disk_and_compiled_builds

# Opt-in real-package compatibility matrix. Downloads pinned tarballs into
# `crates/cli/fixtures/napi-npm/cache/` (ignored) when missing; not part of the
# default gate because it loads npm-supplied binaries and needs network.
test-native-matrix:
    KORVID_NATIVE_MATRIX=1 {{cargo}} test -p cli --test conformance native_matrix_

# Doc tests. There are none yet; the recipe exists so a broken example fails.
doc:
    {{cargo}} test --workspace --doc

# Release-mode suite with the slow cases (long fixtures, packaging, measurements).
test-long:
    {{cargo}} test --workspace --release -- --include-ignored

# Build the workspace without optimisation.
build:
    {{cargo}} build --workspace

# Enable the pre-commit hook for this clone and silence the Windows CRLF warning.
hooks:
    git config core.hooksPath .githooks
    git config core.safecrlf false

# Rewrite tracked files as LF after an editor saved them as CRLF (needs a clean tree).
lf:
    git diff --quiet
    git ls-files -z | xargs -0 touch
    git checkout -- .

# Run the React example in dev mode with Fast Refresh and Korvid's watcher.
react:
    #!/usr/bin/env sh
    set -eu
    root="$(pwd)"
    example="$root/examples/react"
    cd "$example"
    {{cargo}} run -p cli -- install
    {{cargo}} run -p cli -- dev

# Remove build artefacts.
clean:
    {{cargo}} clean

# Every gate, in the order CI runs them.
gate: fmt clippy deny types test doc

# The inner loop. Not the gate.
fast: fmt clippy types test
