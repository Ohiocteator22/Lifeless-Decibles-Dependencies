# Decibles SDK — the platform library layer

Decibles is built as a platform, not four compiler integrations: every
language capability is a manifest + pack + build script, and the IDE is
one consumer of a set of small, Apache-2.0 platform crates. This is the
API surface a fork (or a future Decibles+ plugin) builds on.

## Crate map (all `crates/decibles-*`, Apache-2.0)

| Crate | Responsibility | Key types |
| --- | --- | --- |
| `decibles-core` | home layout, config, logging, version | `Paths`, `logging`, `version()` |
| `decibles-archive` | secure `.tar.zst` extraction | `PackManifest`, `DefaultExtractor`, `ExtractOptions`, `CancelFlag` |
| `decibles-store` | content-addressed storage, hardlinks, refcounts | `FileStore`, `ComponentStore`, `StoreKey` |
| `decibles-registry` | `registry.toml` + pack manifest schemas, validation | `Registry`, `ToolchainManifest`, `ReleaseArtifact`, `TARGETS` |
| `decibles-installer` | transactional installs, downloads, registry sync | `Installer`, `InstallEvent`, `install_from_url`, `sync_registry`, `resolve_toolchain` |
| `decibles-env` | scoped child environments | `ScopedEnv::from_inherited/apply_pack/apply_to` |
| `decibles-runtime` | build execution, cancellation, history, WSL bridge | `DefaultRunner`, `BuildCommand`, `BuildEvent`, `resolve_program`, `wsl` |
| `decibles-terminal` | PTY sessions, incremental VT decode | (session handles, ring buffer) |
| `decibles-project` | `decibles.toml`, scaffolding, language detection | `Project`, `create_project`, `detect_language` |
| `decibles-editor` | syntect highlight engine (behind a trait) | highlight ranges → egui `LayoutJob` |
| `decibles-ui` | the egui shell (FSL-1.1-MIT app layer) | panels + dialogs |

The application binary (`decibles-app`, FSL-1.1-MIT) is the open-core
"app layer": it ties the crates together and holds the CLI
(`env`, `run`, `install`, `uninstall`, `packs`, `registry`, `doctor`).

## Typical flows

### Install a pack (transactional, three verification layers)

```rust
let paths = Paths::resolve();
let installer = decibles_installer::Installer::new(&paths);
let report = installer.install_from_url(
    "python-pack", "3.12.16+20261110+0.13.9",
    "https://…/python-pack-….tar.zst",
    Some("6688…"),            // registry checksum (always enforced)
    &[], false,
    Some(progress_tx),        // InstallEvent stream (download/extract/store)
    CancelFlag::new(),
)?;
```

1. source checksum (SHA-256 vs registry entry),
2. manifest-driven extraction (1:1 entry enforcement, symlinks refused),
3. content-hash into the store, hardlinked pack dir, then — and only
   then — the install record is written. Any failure leaves no trace.

### Run a command in a project toolchain

```rust
let mut env = ScopedEnv::from_inherited();
let pack_root = installer.resolve_toolchain("python-pack", None)?;
env.apply_pack(&pack_root)?;
let program = decibles_runtime::resolve_program("python3", env.get("PATH"), &cwd)?;
let mut cmd = Command::new(program);
env.apply_to(&mut cmd);
```

`resolve_program` searches the **scoped** PATH — never the parent's, or
the wrong toolchain wins silently.

### Execute a build with live events + cancellation

```rust
let command = BuildCommand::parse("python main.py", cwd, env)?;
let (tx, rx) = std::sync::mpsc::channel();
let cancel = CancelFlag::new();
std::thread::spawn(move || { DefaultRunner.run(&command, &tx, &cancel); });
for event in rx { match event { BuildEvent::Line { .. } => …, … } }
```

### Bridge to WSL2 (Windows host, Linux builds)

```rust
use decibles_runtime::wsl::{detect, build_wsl_command, build_wslenv};
let detection = detect();                     // wsl.exe --status
let cmd = build_wsl_command(&detection, &project_dir, "cargo build", &[])?;
// cmd.program = "wsl.exe"; cmd.args = ["-d", distro?, "--", "sh", "-lc", "cd '/mnt/c/…' && cargo build"]
```

### Sync a registry index

```rust
let report = installer.sync_registry("main", "https://…/registry.toml",
    /*signature*/ None, /*trusted key*/ None, None, &CancelFlag::new())?;
// cached at ~/.decibles/registries/main.toml (+ .sync.json sidecar)
```

## Conventions

* **Events over callbacks**: long operations stream
  `InstallEvent` / `BuildEvent` through `std::sync::mpsc`; the UI thread
  never blocks.
* **Cooperative cancellation**: every cancellable API takes
  `CancelFlag`; cancellation is *checked*, never aborted mid-write.
* **Transactional everything**: installs, registry syncs and builds
  stage into `~/.decibles/tmp` and publish atomically; failures clean up.
* **Stable error surfaces**: errors are typed per crate (`thiserror`)
  and every install failure leaves the previous state untouched.
* **Platform code is thin**: per-OS branches (`#[cfg(windows)]` etc.)
  stay small; the logic lives in tested, portable functions (see the
  WSL bridge for the pattern).

## Extending Decibles with a new language

1. Add `packs/<id>/manifest.toml` in the Dependencies repo (pinned
   upstream URLs + SHA-256, per-target, `layout` per component —
   docs/PACK_AUTHORING.md).
2. Let CI assemble it (`build-packs.yml`) and publish releases;
   `tools/gen_registry.py` updates the registry.
3. Add a project template + release script pair in
   `decibles-project::template_files` (one `build-release.sh` /
   `build-release.ps1` per language).
4. Nothing in the IDE changes — that is the platform contract.
