# ADR 028 — Platform signing after packaging

- Status: Accepted
- Date: 2026-12-30
- Related: ADR 005 (runner matrix; no signing in v1), ADR 017 (compiled
  snapshots), ADR 023 (runner embedding), ADR 027 (native packages),
  [`docs/cli.md`](../cli.md), [`docs/native-packages.md`](../native-packages.md)

## Context

`korvid build` writes `[runner][payload][footer]` to `dist/<name>[.exe]`.
Appending the snapshot changes executable bytes, so any signature already on
the embedded runner (stock or generated plugin host) is invalidated. macOS
arm64 additionally requires at least an ad-hoc signature to execute, and
distribution on macOS/Windows needs platform signing with the author's
credentials. ADR 005 deliberately deferred signing until there was a release
process; `docs/native-packages.md` left the same item open for embedded native
assets.

Signing must not put certificates, private keys or passwords into
`korvid.toml`, the lockfile or the snapshot. Cross-target builds also cannot
run the target platform's signing tools on the host.

## Decision

- **Sign the final output last.** `build` signs after writing the complete
  package (stock and host-plugin paths). A signing failure fails the command
  and reports the tool, target and tool stderr (the unsigned output remains on
  disk for diagnosis). Successful signing is reported in the build summary.
- **macOS (host = macOS):** sign with `codesign --force --sign <identity>
  --options runtime --entitlements <plist> [--timestamp] <output>`.
  - Default identity is ad-hoc (`-`) so local arm64 builds execute; a custom
    identity comes from `--macos-identity` or `KORVID_MACOS_SIGN_IDENTITY`.
  - `--timestamp` is added for non-ad-hoc identities.
  - Default entitlements (generated in the temp directory and removed after
    signing) enable `com.apple.security.cs.allow-jit`,
    `com.apple.security.cs.allow-unsigned-executable-memory`, and
    `com.apple.security.cs.disable-library-validation`; the first two cover
    Slag's JIT under the hardened runtime and the third lets embedded npm
    `.node`/`.dylib` assets load without being re-signed with the app's Team
    ID. `--macos-entitlements` / `KORVID_MACOS_ENTITLEMENTS` replaces the
    default plist.
  - `KORVID_MACOS_SIGN_IDENTITY=none` (or `off`) skips signing explicitly.
- **Windows (host = Windows):** Authenticode signing is opt-in. With
  `--windows-certificate` or `KORVID_WINDOWS_SIGN_CERTIFICATE`, run `signtool
  sign /fd SHA256 /f <pfx> [/p <password>] /tr <url> /td SHA256 <output>`.
  The password is read only from `KORVID_WINDOWS_SIGN_PASSWORD` (never a CLI
  flag); the timestamp URL defaults to `http://timestamp.digicert.com` and can
  be overridden with `--windows-timestamp-url` /
  `KORVID_WINDOWS_SIGN_TIMESTAMP_URL`.
- **Linux:** no platform signing; the executable bit is set on the output.
- **Cross-target builds:** signing runs only when the target platform is the
  host platform. A cross-target build without explicit signing configuration
  stays unsigned (as before); an explicit macOS identity or Windows certificate
  for a non-host target is an error naming both platforms rather than silently
  producing an unsigned artifact.
- **Secrets:** certificates, passwords and identities live in the environment
  or external files; non-secret paths/identities may be passed as build flags.
  `KORVID_MACOS_CODESIGN` / `KORVID_WINDOWS_SIGNTOOL` can point at custom tool
  binaries (tests, SDKs); the defaults are `codesign` and `signtool`.
- **Embedded native assets:** the snapshot payload keeps the original verified
  bytes and digests; signing the outer executable does not re-sign embedded
  `.node`/shared libraries. On macOS the default
  `disable-library-validation` entitlement covers extracted npm addons;
  Windows SmartScreen evaluates the outer executable and any extracted binary
  independently. Re-signing embedded third-party binaries (and macOS app
  bundles/notarization/stapling) is a packaging step outside v1 and remains a
  follow-up.

## Consequences

- A macOS build on a macOS host is runnable by default (ad-hoc signed) and can
  be distributed with a Developer ID identity without changing the pipeline.
- Windows builds remain unsigned unless the author provides a certificate;
  timestamping keeps signatures valid after certificate expiry.
- Builds on CI without credentials still work where signing is optional
  (Windows, non-macOS cross builds); macOS host builds require `codesign` (or
  an explicit `none`), which is a system tool on macOS.
- Signing happens once on the final bytes, so there is no need to sign embedded
  runners before appending the snapshot.
- Notarization, app-bundle layout and re-signing embedded npm binaries are not
  solved by this ADR; see the open questions in `docs/native-packages.md` and
  `docs/cli.md`.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Sign the runner before appending the payload | Appending bytes invalidates the signature; macOS rejects the result and the payload is not covered |
| Put certificate paths/passwords in `korvid.toml` | Secrets and machine-specific paths do not belong in a portable project manifest; environment/CLI keep them out of lockfiles and snapshots |
| Sign automatically on Windows whenever a cert exists in the OS store | Implicit identity selection is surprising and hard to audit; opt-in via certificate/flag is deterministic |
| Require Developer ID on every macOS build | Local development has no distribution identity; ad-hoc signing keeps macOS arm64 builds runnable |
| Notarize the bare executable | `notarytool`/`stapler` are designed for bundles, disk images and packages; bare-executable notarization and stapling need the app-bundle decision first |
| Re-sign every embedded `.node` with the app identity | Requires tools and certificates during snapshot encoding, changes asset digests, and breaks upstream signatures; macOS library validation is handled by the default entitlement for v1 |
