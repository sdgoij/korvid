# React-from-npm acceptance fixture

These tarballs are unmodified npm registry packages, checked in so
`crates/cli/tests/conformance.rs` can prove the static CommonJS layer compiles
and runs React from npm without network access.

| File | Package | Version | Licence | SHA-512 SRI |
|---|---|---|---|---|
| `react-19.3.1.tgz` | `react` | 19.3.1 | MIT | `sha512-QNhWdt7nrgVWWQG58QuGsAR3jv3Hbe4mb4vz7w2csnHavciZJgda1CPNaldF6eVxv90ud3jUXpKlHL69gO38yw==` |
| `react-reconciler-0.34.0.tgz` | `react-reconciler` | 0.34.0 | MIT | `sha512-eVibvB1fc9j5Qf1KRkiM3GzRPBdjg2P6G6QV2f3P6Eb3OGMxRBhdg2rrUwjbV5JrQaJj8nOa8uajmmJA5tJWjQ==` |
| `react-refresh-0.17.0.tgz` | `react-refresh` | 0.17.0 | MIT | `sha512-z6F7K9bV85EfseRCp2bzrpyQ0Gkw1uLoCel9XBVWPg/TjRj94SkJzUTGfOa4bs7iJvBWtQG0Wq7wnI0syw3EBQ==` |
| `scheduler-0.28.0.tgz` | `scheduler` | 0.28.0 | MIT | `sha512-juorfCmIkIw8tT+p5BXSm6PJjQF/ycEYmKyzURCIt/RaZIhL+PulbQ9Yu2z1HdOJDdqDTlxA1+xKBmHXJsczAw==` |

Fetched from the npm registry on 2026-12-29 with `npm pack <name>@<version>`.
Each package ships its upstream `LICENSE` file (MIT). The tarballs exist only
for the offline acceptance test, which extracts them into a temporary Korvid
store and never touches the network.
