# Decibles Architecture

Status: **draft v1** (reviewed 2026-11) · Applies to the boilerplate and every
fork built on it.

## 1. Product thesis

Decibles is a *platform, not four compiler integrations*. The IDE, package
manager, archive system, dependency resolver and runtime environment work
independently of any programming language. Adding a language means shipping a
manifest, a toolchain pack and build scripts — not rewriting the IDE. The
crate layout below makes that rule enforceable: **no crate other than pack
manifests may contain a language switch** (`match language { ... }` belongs
in pack data, not in code).

## 2. Crate map

| Crate | Responsibility | License |
| --- | --- | --- |
| `decibles-core` | paths (`~/.decibles`), config, logging, shared errors | Apache-2.0 |
| `decibles-archive` | secure `.tar.zst` extraction, manifest validation | Apache-2.0 |
| `decibles-store` | content-addressed component store, refcounting | Apache-2.0 |
| `decibles-registry` | `registry.toml` + toolchain manifest schemas | Apache-2.0 |
| `decibles-env` | scoped child-process environments | Apache-2.0 |
| `decibles-runtime` | build execution, capture, cancellation, history | Apache-2.0 |
| `decibles-terminal` | PTY sessions for the built-in terminal | Apache-2.0 |
| `decibles-project` | `decibles.toml`, project scaffolding, detection | Apache-2.0 |
| `decibles-editor` | highlighting engine behind a trait | Apache-2.0 |
| `decibles-installer` | downloads, transactional installs, install records, reuse, uninstall | Apache-2.0 |
| `decibles-ui` | application shell and panels | FSL-1.1-MIT |
| `decibles-app` | the `decibles` binary | FSL-1.1-MIT |

Dependency direction: `ui → {project, terminal, runtime, editor, archive,
store, registry, env, core}`; every platform crate may use `core`; no crate
depends on `ui`. This keeps the UI replaceable and the platform reusable by
other frontends (a future headless CLI uses the same crates).

## 3. UI framework decision

`egui`/`eframe` was selected in the Phase 0 review (2026-11) against the
alternatives:

| Option | Verdict |
| --- | --- |
| **egui/eframe** | chosen — most-depended-on Rust GUI, MIT/Apache-2.0, immediate mode suits tooling, AccessKit accessibility, panel/dock ecosystem |
| iced | Elm architecture; fewer IDE-grade widgets today |
| Slint | polished, but the triple license (GPLv3 / royalty-free / commercial) interacts badly with an open-core product |
| GPUI (Zed) | proven at IDE scale but an unresolved Apache/GPL provenance question (zed-industries/zed#55470) |
| Tauri | uses a webview — contradicts the "no web technologies in core" rule |

Consequences of immediate mode worth knowing: the UI repaints continuously
while a panel is "active"; long-running work must never run on the UI thread
(see §4); the editor widget renders through a `LayoutJob` produced by the
highlight engine per frame, so highlighting must be cheap or cached.

## 4. Threading model

* **UI thread**: owns the eframe event loop. Never blocks, never touches the
  async runtime, never waits on a lock held by a worker.
* **Terminal**: one reader thread per PTY session (blocking pipe reads are
  the right tool); output lands in a ring buffer guarded by a mutex that the
  UI drains each frame.
* **Builds**: `decibles-runtime` spawns the child process with dedicated
  reader threads and publishes `BuildEvent`s through an `std::sync::mpsc`
  channel the UI drains.
* **Toolchain injection**: when a project declares `toolchain`, builds and
  terminals resolve the installed pack (`Installer::resolve_toolchain`) and
  call `ScopedEnv::apply_pack` — pack `bin/` leads `PATH`, `lib/` joins the
  library path, `DECIBLES_PACK_DIR` records provenance. Missing packs fail
  fast with the installed-version list.
* **Installs**: `decibles-installer` runs each install/uninstall on a worker
  thread and streams `InstallEvent`s over an `std::sync::mpsc` channel the UI
  drains per frame (same pattern as builds); downloads stream to disk with
  cooperative cancellation.
* **Async runtime**: a lazily-initialized global Tokio multi-thread runtime
  (`decibles_runtime::global_executor()`) is reserved for future async work;
  downloads and installs use blocking reader threads with channels, which is
  the correct tool for pipe/network I/O here.
* **Cancellation**: cooperative `CancelFlag` (an atomic) threaded through
  extraction, builds and terminal sessions. Every cancellable operation is
  transactional — it writes to a staging area and is moved into place only on
  success.

## 5. Error handling and logging conventions

1. Every crate defines its own `thiserror` enum with contextual variants
   (`UnsafeEntry { path, reason }`, not a bare string).
2. Cross-crate conversion happens at call sites via `?` and explicit
   `#[from]`s; there is no dynamic error downcasting anywhere.
3. User-facing errors carry stable IDs starting `DB-<AREA>-<NNN>` when shown
   in the UI (added as panels wire up), so support conversations can reference
   failures precisely.
4. Logging goes through `tracing` into daily-rolling files in
   `~/.decibles/logs/`, mirrored to stdout. `RUST_LOG` overrides filters.
5. `decibles-app` never panics on recoverable conditions; UI-facing failures
   surface as messages in the panel that owns them.

## 6. Configuration

`~/.decibles/config.toml` (schema in `decibles-core::config`) is
forward-compatible: every struct has `#[serde(default)]`, unknown fields are
tolerated, missing files yield defaults. The UI saves on explicit change only.

## 7. Extension points (where forks plug in)

| Trait | Crate | Purpose |
| --- | --- | --- |
| `Extractor` | `decibles-archive` | swap/extend the pack extraction engine |
| `ComponentStore` | `decibles-store` | alternate store backends |
| `BuildRunner` | `decibles-runtime` | alternate build executors |
| `HighlightEngine` | `decibles-editor` | syntect → tree-sitter/LSP upgrade path |
| `TerminalSession` | `decibles-terminal` | richer VT emulation backend |

## 8. Windows, Linux, macOS notes (Phase 3 groundwork)

* **Windows**: `PATH` prepend drives DLL discovery for v1; `AddDllDirectory`
  plus `LOAD_LIBRARY_SEARCH_*` is the Phase 3 upgrade. Long-path awareness and
  OEM codepage decoding of child output are tracked in docs/ROADMAP.md.
* **Linux**: `LD_LIBRARY_PATH` prepend; packs may add `$ORIGIN` rpaths.
* **macOS**: SIP strips `DYLD_*` for protected binaries — injection uses
  `DYLD_FALLBACK_LIBRARY_PATH` and pack assembly fixes `@rpath` at build time.

## 9. What is deliberately not here yet

HTTP retry/resume and registry signature enforcement by default (Phase 5),
per-component pack partitioning (see docs/MANIFEST_SPEC.md §5), the WSL2
bridge (Phase 6), and the plugin SDK.
