# Implementation status — v0.7.0-dev (Phases 4–7 shipped)

Date: 2026-11-18 · Baseline: the Lifeless-Decibles open scaffold. Phases
1–3 (v0.1.0–v0.3.0-dev) are documented below; this iteration ships the
remaining four roadmap phases in one tree.

## Shipped in this iteration (Phases 4–7)

### Phase 4 — Initial toolchain lineup

* **Recipes with real pins** (Dependencies repo): `rust-pack` (rustc/cargo/
  rust-std/clippy/rustfmt 1.100.0 × 5 targets, official dist-channel
  checksums, component-overlay layout), `go-pack` (Go 1.27.4 × 6 targets,
  go.dev JSON checksums), `cpp-pack` (llvm-mingw 20261117 + CMake 4.5.0 +
  vendored Dear ImGui 1.93.0, hashes computed from the release archives;
  Qt deferred), `python-pack` extended with explicit `layout` fields and a
  pinned `[pip_extras]` table (PyInstaller default; Nuitka / CustomTkinter /
  PySide6 opt-in with license notes).
* **`build_pack.py`**: per-component `layout` modes (`python-root`,
  `single-bin`, `merge-top`, `go`, `source-dir:<rel>`) with collision
  detection, manifest-driven pip extras, in-pack third-party license
  notices, sidecar-naming and symlink-to-directory bug fixes (both found by
  real builds).
* **Real verification**: Linux python/go/cpp packs were built by the
  pipeline; bundled interpreter + PyInstaller `--onefile` and `--onedir`
  outputs executed, `go version go1.27.4`, `cmake 4.5.0` and `clang 23.1.6`
  ran from their pack trees; `validate_manifests.py` green over all recipes.
* **Templates**: every language ships paired release-build scripts
  (`build-release.sh` / `.ps1`) — PyInstaller onefile/onedir, cargo
  release, CMake Release, static `go build`.

### Phase 5 — CI/CD & distribution

* **Downloads**: retry (3×, exponential backoff, 4xx fail-fast, 429/5xx
  retried) + HTTP `Range` resume with clean restart when servers ignore
  ranges; resumable temp files keyed by URL hash; partial files kept on
  cancel.
* **Registry sync**: `Installer::sync_registry` fetch → validate → cache
  (`~/.decibles/registries/<name>.toml` + `.sync.json`), optional minisign
  verification, loopback-http allowance for local registries, plain-http
  refusal; CLI `decibles registry add|list|show`. Verified end-to-end
  against the real Dependencies registry index.
* **CI**: `build-packs.yml` (any of 4 packs × 3 targets, optional pip
  extras, publish job → gen_registry.py → draft release with checksums),
  `build-ide.yml` (release IDE bundles on all three platforms),
  `tools/gen_registry.py` regenerating registry release blocks.

### Phase 6 — Cross-platform support

* **WSL2 bridge** (`decibles-runtime::wsl`): detection (UTF-16-aware,
  injectable probe), Windows→WSL path translation (UNC rejected, POSIX
  passthrough), `wsl.exe [-d distro] -- sh -lc` command building with
  correct quoting, `WSLENV` construction; 8 unit tests.
* **`decibles doctor [--json]`**: platform/target, home layout (warnings,
  not failures), logs-writable probe, packs + storage, WSL status;
  checklist or JSON rendering; smoke-tested on this build.
* **Support matrix** (docs/SUPPORT_MATRIX.md) + per-OS bundling scripts
  (`scripts/dist/bundle.sh`, `bundle.ps1`).

### Phase 7 — Hardening & release

* **Install locking**: per-pack advisory locks (stale locks stolen after
  10 min); racing installs are serialized — one winner, losers get a clear
  `AlreadyInstalled`.
* **Hardening tests**: 4-thread same-pack race, concurrent different-pack
  installs, shared-content uninstall safety (one user removed, other's
  files intact; collection at zero references), cancel-mid-transaction
  rollback (deterministic via a pre-hash checkpoint).
* **Release gate**: `release.yml` requires full `--release` test pass,
  clippy `-D warnings`, `cargo deny check` (yanked denied, sources
  restricted) before bundling; draft releases with checksums.
* **Docs**: GETTING_STARTED, TROUBLESHOOTING, SDK, VERSIONING, MAINTENANCE.
* **Verification state**: 119 tests green locally (core 21, installer 32,
  runtime 16, env 11, registry 9, store 9, project 6+3, archive 7,
  terminal 6, app 2), clippy `-D warnings` clean, fmt clean; the
  `decibles-ui` test binary was not re-linked in this disk-constrained
  sandbox (crate untouched this iteration; Phase 3 baseline green) — CI
  runs the full matrix.

## Shipped in earlier iterations

### Platform libraries (all Apache-2.0, unit-tested)

* **decibles-core** — `~/.decibles` layout (with `DECIBLES_HOME` override),
  forward-compatible `config.toml` schema, daily-rolling file logging with a
  stdout mirror, shared error taxonomy.
* **decibles-archive** — manifest-driven `.tar.zst` extraction: first entry is
  the `decibles-manifest.toml`; every subsequent entry is matched 1:1 against
  it (declared, path-safe, exact size, exact SHA-256 while streaming);
  symlinks/hardlinks/devices refused; size and file-count budgets enforced
  during streaming; transactional staging with atomic publish and cleanup on
  failure. The hostile-archive corpus (traversal, absolute paths, crafted
  symlinks, hash drift, size drift, undeclared/missing/orphan entries,
  malformed manifests, cancellation) is green.
* **decibles-store** — content-addressed component store: SHA-256 tree keys,
  staged-then-renamed objects, refcount records, hardlink materialization
  with copy fallback, refcount-driven removal.
* **decibles-registry** — `registry.toml` and toolchain-manifest parsing,
  target-triple validation, duplicate detection, dependency-graph validation
  (unknown deps and cycles rejected).
* **decibles-env** — explicit child environments: inherited/clean modes,
  `PATH` prepending, platform library-path injection (`LD_LIBRARY_PATH`,
  `DYLD_FALLBACK_LIBRARY_PATH`; Windows no-op documented), deterministic JSON
  export for `decibles env --json`.
* **decibles-runtime** — build execution against the **scoped** `PATH`
  (programs are resolved from the child environment, not the parent's),
  line-captured stdout/stderr events, cooperative cancellation, exit-code
  propagation, JSONL build history, global Tokio executor for future
  network work.
* **decibles-terminal** — PTY sessions via portable-pty, incremental UTF-8
  decode, bounded ring buffer with incremental drain, input/resize/interrupt,
  PID-based kill, exit detection.
* **decibles-project** — `decibles.toml` schema, project scaffolding with
  Python/Rust/C++/Go starter templates and sanitized crate/module names,
  extension-census language detection, recent-projects bookkeeping.
* **decibles-editor** — syntect engine (pure-Rust regex backend), contiguous
  highlight ranges, oversized-file guard, egui `LayoutJob` bridge.

### Application (FSL-1.1-MIT)

* Native shell: menu bar, file explorer, editor tabs with dirty tracking and
  Ctrl+S/Cmd+S, bottom panel with Terminal and Build Output tabs, status bar.
* Terminal panel: spawn/kill/interrupt/clear, input line with Enter-to-send.
* Build panel: run the project's `[build]` command through the scoped
  environment, live colored output, cancellation, exit summary, JSONL history.
* Dialogs: new-project wizard (name, parent directory picker, language),
  project opener, recent-projects menu, settings (theme, font size, shell,
  buffer size, line numbers), About.
* CLI: `decibles [PATH]` (opens a project or file), `decibles env [--json]`,
  `decibles --version`.

### Toolchain-backed builds (Phase 3, this iteration)

* **Injection**: `ScopedEnv::apply_pack` puts the installed pack first on
  `PATH` (bin + Scripts), its `lib/` on the library path, and records
  `DECIBLES_PACK_DIR` — the documented scoped-env contract from Phase 0 now
  has its consumer.
* **Manifest**: `decibles.toml` gains `toolchain` / `toolchain_version`
  (validated, persisted, clearable).
* **Resolution**: `Installer::resolve_toolchain` picks the pinned version or
  the highest installed one (numeric-aware); failures list what is installed.
* **Consumers**: Build runner (fail-fast + `[toolchain: …]` line + header
  label), terminals (spawn with the pack on PATH), Build → Set Toolchain
  menu, `decibles run` CLI with exit-code propagation, `decibles env
  --toolchain` introspection.
* **Real-data proof**: `decibles run -- python3 -c "import sys;
  print(sys.executable)"` inside a demo project resolves to the installed
  pack interpreter; PyInstaller and uv run through the injected PATH.

### Package system (Phase 2)

* **decibles-installer** (Apache-2.0): transactional installs — archive
  SHA-256, manifest-driven extraction, content-hash into the store,
  hardlinked pack directories, install records, refcount-driven uninstall,
  storage reporting, reuse detection. Downloads over https/file/local paths
  with progress + cancellation. Minisign registry signature verification
  when a trusted key is configured.
* **Registry releases**: optional per-target release entries (url/sha256/
  size/version), validated in the Rust parser and the Dependencies-repo CI.
* **Toolchain browser UI**: registry packs, per-target release info, install
  with download + extraction progress bars, "Install from archive…",
  uninstall controls, storage overview; settings for the registry path and
  trusted key.
* **Headless CLI**: `decibles install SOURCE [--pack ID --version V] [--force]`,
  `decibles uninstall PACK VERSION`, `decibles packs`.
* **Real-data verification**: the Dependencies pipeline built the Linux
  Python pack (73 MB: CPython 3.12.16 + uv 0.13.9 + PyInstaller 6.11.1) and
  the CLI round-tripped it — bundled interpreter, PyInstaller and uv all
  execute from the installed pack; uninstall collects the store content.
  This surfaced (and fixed) two real bugs: tar permission modes are now
  preserved during extraction, and single-binary components are collected
  from varying archive layouts.

### Engineering

* 109 tests green, `cargo clippy --workspace --all-targets -- -D warnings`
  clean, `cargo fmt --check` clean.
* CI (`.github/workflows/ci.yml`) runs fmt, clippy, build and tests on
  Windows, Linux and macOS; `release.yml` builds and attaches release
  artifacts on `v*` tags.

## Deliberately not in this iteration (roadmap order)

1. **Per-component pack partitioning** (MANIFEST_SPEC §5): cross-pack sharing
   currently happens at whole-pack granularity; per-component archives come
   with the next pack-layout revision (the store/records/refcounts already
   support it).
2. **Registry signature enforcement by default + HTTP retry/resume**
   (roadmap Phase 5): the minisign verification exists and is used when a
   trusted key is configured; publishing signed registries is part of the
   CDN/registry work.
3. **More packs** (roadmap Phase 4): the C++ (MinGW), Node, Go and Java
   packs ride the same pipeline — the Dependencies repo grows per pack.
4. **WSL2 bridge, Linux/macOS pack targets, plugin SDK** (Phases 6–7).

Known v1 limits, by design and documented in the crate docs: the terminal is
a streaming display rather than a full VT/xterm emulator; there are no
native OS file dialogs (the in-app picker is used); the editor renders
without line numbers yet (the config key exists).
