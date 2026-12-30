# Native package compatibility matrix fixtures

These are pinned, unmodified npm registry tarballs used by the opt-in
real-package compatibility matrix (ADR 027). The default `just gate` never
downloads or runs them; `just test-native-matrix` sets `KORVID_NATIVE_MATRIX=1`
and the conformance tests fetch any missing tarball into `cache/` (ignored by
git), verify its SHA-512 SRI against `packages.json`, and extract it into a
temporary Korvid store. CI runs the same recipe in the `native-matrix` job; the
default gate stays offline.

| Package | Version | Loader path | Licence | SHA-512 SRI |
|---|---|---|---|---|
| `bufferutil` | 4.3.0 | `node-gyp-build` | MIT | `sha512-EwE0k1whEPu7R2PN5r6HW0MCNTYTeEc2comaQz5CcigOGapqNUfvdW2gdj48GhUOsFw+3jSo8Ofg42jRhlMMSg==` |
| `@reckona/mreact-router-native-win32-x64-msvc` | 0.0.235 | literal `.node` | MIT | `sha512-76yvgheNYYkD2Ws7Y3gd06q5OjXLZTwaULl5HDIsC8mfC4w1xluSLuHXulrUJagOo+YO+WptO1GkyQQuX7V1Wg==` |
| `@reckona/mreact-router-native-linux-x64-gnu` | 0.0.235 | literal `.node` | MIT | `sha512-TKjaqmVU2W4nGHQu9NBOb7zpZYpXGFYMjtO0KdQhj4nO4Brf1E9vuGfMFkrY3/bMPtREzQNMBPFnBH2q2McsCg==` |
| `@reckona/mreact-router-native-darwin-arm64` | 0.0.235 | literal `.node` | MIT | `sha512-2Ttm4xfqfqFHno9ULyeZqDBoCY/J4hVLJXO34q4C6+YbN25HrzNa1XDrCCFyPHpK12kS34qoqTU7gHpUxu6D1A==` |
| `piper-phonemize-win-x64` | 1.6.1 | literal `.node` + sibling DLL | GPL-3.0-or-later | `sha512-zL8yoOKcpGfw8jYWxxJqkmAwV9ONPKDeSUn6ttAL0bJ6CUykHGfw0KZFB1Hju5/4gwrEjqYeoQxYcMbEoCWLGQ==` |
| `piper-phonemize-linux-x64` | 1.6.1 | literal `.node` + sibling `.so` | GPL-3.0-or-later | `sha512-M4O2YZnQGvxcox1WKRQ0TUfldxrx4qV57VnnvH3vjSGhepQZmjvOGi1dMm5sw9X8tQ89FsZWVGLLhFHtEDOQew==` |

The `@reckona/mreact-router-native` platform packages publish Windows x64,
Linux x64 glibc and macOS arm64 binaries; there is no darwin-x64 build, so the
literal-`.node` matrix test skips on that host. The `node-gyp-build` package is
a dependency of `bufferutil`; Korvid's built-in loader shim replaces it.

The `piper-phonemize-*` packages ship a literal `.node` beside a sibling shared
library (`piper_phonemize_core.dll` on Windows, `libpiper_phonemize_core.so` on
Linux) selected with `include` and staged into the addon's cache directory.
They cover Windows x64 and Linux x64 glibc; other hosts skip that test.

`bindings` has no pinned tarball here: packages that use `bindings` normally
compile their addon during install and ship no prebuilt `.node`. Since Korvid
never runs lifecycle scripts, that loader path stays covered by the compiled C
fixture (`bindings_shim_loads_admitted_addon_in_disk_and_compiled_builds`).

Tarballs were resolved from the npm registry on 2026-12-30. Each package ships
its own upstream licence file (MIT).
