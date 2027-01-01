# Proxy/cookie package acceptance fixture

These tarballs are unmodified npm registry packages, checked in so
`crates/cli/tests/conformance.rs` can prove the proxy/cookie acceptance
packages compile and run without network access.

| File | Package | Version | Licence | SHA-512 SRI |
|---|---|---|---|---|
| `agent-base-7.1.4.tgz` | `agent-base` | 7.1.4 | MIT | `sha512-MnA+YT8fwfJPgBx3m60MNqakm30XOkyIoH1y6huTQvC0PwZG7ki8NacLBcrPbNoo8vEZy7Jpuk7+jMO+CUovTQ==` |
| `debug-4.4.3.tgz` | `debug` | 4.4.3 | MIT | `sha512-RGwwWnwQvkVfavKVt22FGLw+xYSdzARwm0ru6DhTVA3umU5hZc28V3kO4stgYryrTlLpuvgI9GiijltAjNbcqA==` |
| `http-proxy-agent-7.0.2.tgz` | `http-proxy-agent` | 7.0.2 | MIT | `sha512-T1gkAiYYDWYx3V5Bmyu7HcfcvL7mUrTWiM6yOfa3PIphViJ/gFPbvidQ+veqSOHci/PxBcDabeUNCzpOODJZig==` |
| `https-proxy-agent-7.0.6.tgz` | `https-proxy-agent` | 7.0.6 | MIT | `sha512-vK9P5/iUfdl95AI+JVyUuIcVtd4ofvtrOr3HNtM2yxC9bnMbEdp3x01OhQNnjb8IJYi38VlTE3mBXwcfvywuSw==` |
| `ms-2.1.3.tgz` | `ms` | 2.1.3 | MIT | `sha512-6FlzubTLZG3J2a/NVCAleEhjzq5oxgHyaCU9yYXvcLsvoVaHJq/s5xXI6/XXP6tz7R9xAOtHnSO/tXtF3WRTlA==` |
| `tldts-core-7.6.10.tgz` | `tldts-core` | 7.6.10 | MIT | `sha512-vzgx1/xfJPXPeq9CsQn1iWvAAlwRiMuy62EXUNo8Sxgb5T2BHKhSt0uFLmx0OCTIECZS5qwaRz1IdolM4UneRA==` |
| `tldts-7.6.10.tgz` | `tldts` | 7.6.10 | MIT | `sha512-wtF8fVtodOhD/V/JmDIE9HrE1y6tTaLWlCQXHiJ3C7dMEMQqd6QPVMnY4zHlYaLwHZ27vrNSMkb2HAGgPobH7Q==` |
| `tough-cookie-6.1.1.tgz` | `tough-cookie` | 6.1.1 | BSD-3-Clause | `sha512-rc1lW5ADTz0l5vDXcz/9SU9ud2n5c3eNyDHOaQjf1Qxiu6F4s/DcyCDRsRQ1E2jrgxrS9ig3WhK50nZtuoQ0Dw==` |

Fetched from the npm registry on 2027-01-01 with `npm pack <name>@<version>`.
The tarballs exist only for the offline acceptance test, which extracts them
into a temporary Korvid store and never touches the network.
