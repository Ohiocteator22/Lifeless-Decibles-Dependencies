# Notices

This repository contains software with the following licensing:

* `crates/decibles-ui` and `crates/decibles-app` are licensed under the
  Functional Source License, Version 1.1, MIT Future License (FSL-1.1-MIT) —
  see [LICENSE](LICENSE).
* All other crates under `crates/` are licensed under the Apache License,
  Version 2.0 — see [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt).
* Documentation in `docs/` is licensed under CC-BY-4.0.

## Third-party dependencies

Rust dependency licensing is audited with `cargo deny` (configuration in
`deny.toml`) and full third-party license reports are generated for release
binaries with `cargo about` during release builds. The toolchain packs
distributed through the Dependencies repository are assembled from upstream
releases whose licenses are recorded in each pack manifest (SPDX expression
plus a shipped, CI-generated `pack-THIRDPARTY.md`).

## Trademarks

"Decibles" and "Decibles+" name this project. Forks that change the product
in a way users would find confusing should rename their build.
