# Changelog

All notable changes to Decibles are documented here. Versions follow the
workspace version in `Cargo.toml` (`0.x.y-dev` until the first public
release).

## 0.7.0-dev — Phase 7: hardening & release (2026-11-18)

* **Install locking**: per-pack advisory locks serialize concurrent
  installs/uninstalls (`~/.decibles/tmp/decibles-lock-*.lock`, stale locks
  older than 10 minutes are stolen); racing the same pack now deterministically
  yields one winner + `AlreadyInstalled` for the rest (new hardening test).
* **Hardening tests** (roadmap Phase 7): 4-thread concurrent same-pack install
  race, two different packs installing concurrently, shared-content uninstall
  safety (identical content installed twice survives one uninstall with intact
  files, collects at zero references), and cancel-mid-extraction rollback
  (no pack dir, no record, no store leftovers).
* **Release gate**: `release.yml` gains a hardening job — full `cargo test
  --all --release`, clippy `-D warnings`, and `cargo deny check`
  (advisories/licenses/sources) must pass before any bundle is built; bundles
  attach to a draft GitHub release with checksums.
* **cargo-deny config**: yanked crates denied, sources restricted to
  crates.io, license allowlist extended (FSL-1.1-MIT app layer, LGPL/GPL only
  for pip-installed pack extras, CDLA/MPL for deps).
* **Docs**: GETTING_STARTED.md (first-hour flow), TROUBLESHOOTING.md
  (symptom → cause → fix), SDK.md (platform-crate API + extension recipe),
  VERSIONING.md (scheme, compatibility rules, release process),
  MAINTENANCE.md (triage, dependency hygiene, pack release & incident
  procedures, both repo layouts).
* This iteration ships phases 4–7 together (built overnight in one tree;
  see the four entries below — each phase's scope is listed separately).

## 0.6.0-dev — Phase 6: cross-platform support (2026-11-18)

* **WSL2 bridge** (`decibles-runtime::wsl`): detection via `wsl.exe
  --status` (UTF-16 aware, injectable probe), Windows→WSL path translation
  (`C:\proj` → `/mnt/c/proj`, UNC rejected, POSIX passthrough),
  `wsl.exe [-d distro] -- sh -lc "cd '…' && cmd"` command building with
  POSIX quoting, and `WSLENV` construction forwarding `DECIBLES_PACK_DIR`
  plus caller env. 8 unit tests; Windows-only code path is thin.
* **`decibles doctor [--json]`**: platform/target/version, home layout with
  missing-directory warnings, logs-writable probe, installed packs with
  storage usage, WSL status (not-applicable off-Windows), renderable as a
  checklist or JSON for issue reports. 2 unit tests.
* **Support matrix** (docs/SUPPORT_MATRIX.md): platform × feature table,
  language-pack lineup with verification status, output-format matrix,
  per-OS mechanisms, and known gaps (macOS pack checksums pending CI, Qt
  deferred, WSL UI wiring next).
* **Per-OS bundling**: `scripts/dist/bundle.sh` (posix tar.gz + sha256) and
  `bundle.ps1` (Windows zip + sha256), mirroring CI exactly; `build-ide.yml`
  builds the release IDE for all three platforms on every push to main.

## 0.5.0-dev — Phase 5: CI/CD & distribution (2026-11-18)

* **Retry + resume downloads**: `fetch_with`/`FetchOptions` (3 retries with
  exponential backoff, 4xx fail-fast, 429/5xx retry) and HTTP `Range`
  resume — a partial download continues instead of restarting; servers that
  ignore `Range` cause a clean restart; the temp file name is derived from
  the URL so a cancelled install resumes on rerun (partial files kept on
  cancel, removed on other failures).
* **Registry sync** (`decibles-installer::Installer::sync_registry`):
  fetch → validate (`decibles-registry` schema) → cache as
  `~/.decibles/registries/<name>.toml` + `.sync.json` sidecar (source,
  SHA-256, fetched-at); optional minisign verification (signature + trusted
  key together); plain-http sources refused; list/read-back APIs.
  6 unit tests over a scripted local HTTP server.
* **CLI**: `decibles registry add NAME SOURCE [--signature SIG --key KEY]`,
  `registry list`, `registry show NAME` — headless registry management
  alongside the Toolchain browser.
* **Dependencies-repo CI**: `build-packs.yml` now dispatches any of the four
  packs on linux/windows/macos with optional pinned pip extras, a publish
  job (artifact merge → `gen_registry.py` → draft release with checksums +
  generated registry); `build-ide.yml` builds the IDE release bundle on all
  three platforms. `tools/gen_registry.py` regenerates `registry.toml`
  release blocks from built archives.

## 0.4.0-dev — Phase 4: initial toolchain lineup (2026-11-18)

* **Pack recipes with real pins** (Dependencies repo): `rust-pack`
  (rustc/cargo/rust-std/clippy/rustfmt 1.100.0 × 5 targets, checksums from
  the official dist channel, component-overlay layout), `go-pack` (Go
  1.27.4 × 6 targets, official go.dev JSON checksums, GOROOT layout),
  `cpp-pack` (llvm-mingw 20261117 + CMake 4.5.0 + vendored Dear ImGui
  1.93.0, hashes computed from the release archives; Qt deferred by
  size/licensing). Python recipe gains explicit layouts and a pinned
  `[pip_extras]` table (PyInstaller 6.11.1 default; Nuitka 4.3.5,
  CustomTkinter 6.0.0, PySide6 6.12.0 opt-in with license notes).
* **`build_pack.py` layouts**: `python-root`, `single-bin`, `merge-top`
  (Rust dist overlay), `go`, `source-dir:<rel>` — with collision detection;
  manifest-driven pip extras; per-pack third-party license notices shipped
  in-pack; fixed the `.sha256` sidecar naming bug and the
  symlink-to-directory materialization bug (both found by real builds).
* **Real verification**: the Linux python/go/cpp packs were built by the
  pipeline and their toolchains executed — bundled interpreter +
  PyInstaller single-executable (`--onefile`) and portable folder
  (`--onedir`) outputs ran, `go version go1.27.4`, `cmake 4.5.0` and
  `clang 23.1.6` all ran from their pack trees; `validate_manifests.py`
  green over all four recipes.
* **Project templates**: every language now ships paired release-build
  scripts (`build-release.sh` + `build-release.ps1`) — PyInstaller
  onefile/onedir for Python, `cargo build --release`, CMake Release, and
  static `go build` — wired into scaffold + tests.

## 0.3.0-dev — Phase 3: toolchain-backed builds (2026-11-18)

* **Toolchain injection**: `decibles-env::ScopedEnv::apply_pack` prepends an
  installed pack's `bin/` (+ `Scripts/` for Windows-style layouts) to `PATH`,
  its `lib/` to the platform library path, and sets `DECIBLES_PACK_DIR`.
* **`decibles.toml` toolchain fields**: `toolchain = "python-pack"` and an
  optional exact `toolchain_version` pin, validated on open
  (`toolchain_version` without `toolchain` is rejected) and persisted through
  the new `Project::set_toolchain`/`Project::save`.
* **`decibles-installer::resolve_toolchain`**: pinned version or highest
  installed (numeric-aware compare — 3.12 sorts above 3.9); missing packs
  fail with the installed-version list and an actionable hint.
* **Builds**: the Build runner injects the configured pack before executing
  `[build].command`, logs `[toolchain: …]` into the output, and the build
  header names the active toolchain. Missing toolchains fail fast.
* **Terminals** spawn with the project toolchain on PATH as well.
* **Build menu → Set Toolchain**: pick an installed pack (pinned to its
  version) or clear to inherit the system PATH; written to `decibles.toml`.
* **Headless**: `decibles run [--project PATH] -- CMD` executes inside the
  project toolchain environment and propagates the child exit code;
  `decibles env --toolchain PACK [--version V]` prints the injected
  environment (for CI and debugging).
* Verified with real data: `decibles run -- python3` reports
  `sys.executable` inside the installed pack, PyInstaller and uv resolve
  through the injected PATH, exit codes propagate; pin-miss errors list the
  installed versions.

## 0.2.0-dev — Phase 2: Decibles+ package system (2026-11-18)

* **decibles-installer** (new, Apache-2.0): transactional pack installs —
  archive checksum, manifest-driven extraction (1:1 entry enforcement),
  content-hash into the store, hardlinked pack directories, JSONL-style
  install records, refcount-driven uninstall, storage reporting, reuse
  detection ("identical content already installed as …").
* Downloads over `https://`, `file://` and local paths with progress events
  and cooperative cancellation (`ureq`, rustls).
* Registry signature verification via minisign (used when a trusted public
  key is configured; archive checksums are always enforced).
* Registry schema: optional per-target `releases` with URL + SHA-256 + size +
  version; validated on both sides (Rust parser and Dependencies-repo CI).
* **Toolchain browser UI**: registry packs with status and per-target
  releases, install/uninstall with live progress (download + extraction
  bars), "Install from archive…" for local packs, storage overview.
* Headless CLI: `decibles install SOURCE`, `decibles uninstall PACK VERSION`,
  `decibles packs`.
* Extractor now preserves tar permission modes (toolchain binaries stay
  executable on Unix — found by installing the real Python pack).
* Pack CI (`build_pack.py`): collects single-binary components (uv/uvx) from
  varying archive layouts, materializes symlinks, fixes build-time shebangs.
* Tests: 109 green (installer round-trip, shared reuse, corruption rollback,
  cancellation, local HTTP download server).

Verified end-to-end with real data: the Dependencies-repo pipeline built the
Linux Python pack (CPython 3.12.16 + uv 0.13.9 + PyInstaller 6.11.1, 73 MB)
and the new installer round-tripped it — install, run the bundled
interpreter/PyInstaller/uv, uninstall with store collection.

## 0.1.0-dev — Phase 1: core IDE + platform libraries (2026-11-18)

* Open scaffold (boilerplate) with typed stub crates, docs, CI, open-core
  licensing (FSL-1.1-MIT app layer / Apache-2.0 platform libraries).
* Application: egui/eframe shell, file explorer, syntect-highlighted editor
  with tabs, PTY terminal, build runner with cancellation + history,
  project scaffolding for Python/Rust/C++/Go, settings persistence.
* Platform libraries: core (paths/config/logging), archive (secure
  .tar.zst extraction with hostile-archive corpus), store, registry, env,
  runtime, terminal, project, editor.
* 93 tests green; clippy `-D warnings`; fmt.
