# Contributing to Decibles

Thank you for helping build the Code-to-Executable Studio. This scaffold is
designed so contributors can pick a **stub crate** and implement it with CI
green at every step.

## Prerequisites

* Rust stable (`rustup` — the pinned channel is in `rust-toolchain.toml`)
* On Linux, GUI builds need the usual dev packages (X11/GL); `cargo test`
  works headless everywhere.

## Workflow

1. Pick a stub (grep for `NotImplemented`) or an open issue.
2. Branch: `feat/editor-syntect-engine`, `fix/…`.
3. Implement; keep every crate's conventions:
   - one `thiserror` error enum per crate,
   - doc comments on every public item (the crate docs are the spec),
   - tests for new behavior; **replace the stub-contract test** with real
     assertions when you implement a stub.
4. `cargo fmt && cargo clippy --workspace --all-targets && cargo test --workspace`
5. PR against `main`; CI must pass (fmt, clippy `-D warnings`, tests on all
   three OSes).

## Ground rules

* No language-specific `match` in platform crates — language behavior lives
  in pack manifests and build scripts (docs/ARCHITECTURE.md §1).
* Never mutate the parent process environment; child envs are scoped
  (`decibles-env`).
* Archive/extractor changes must extend the hostile-archive test corpus and
  follow docs/SECURITY_MODEL.md.
* License changes require updating docs/OPEN_CORE.md and the affected
  `Cargo.toml` fields in the same PR.

## Good first issues (by area)

* `decibles-project` scaffolding + templates (small, self-contained)
* `decibles-editor` syntect engine + theme selection
* `decibles-terminal` PTY session (reader thread + ring buffer)
* `decibles-runtime` build runner + JSONL history
* `decibles-archive` extraction engine + hostile corpus tests
* `decibles-store` content-addressed store + refcounting
* docs, UI strings, and the `decibles env` command surface

## Reporting bugs

GitHub Issues; security-sensitive reports go through GitHub private security
advisories (see SECURITY.md).
