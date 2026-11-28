# Getting started with Decibles

Decibles is a code-to-executable studio: open a project, install a
toolchain pack from Decibles+, and produce a runnable executable or
portable folder — all offline-capable, all local-first
("If you have storage, you have power").

## 1. Install

Build from source (Rust 1.85+):

```sh
cargo build --release -p decibles-app
# binary at target/release/decibles(.exe)
```

CI builds bundles for Windows x64, Linux x64 and macOS arm64 on every
push to `main` (workflow `build-ide.yml`) and on tags (`release.yml`).

First launch prepares `~/.decibles/` (override with `DECIBLES_HOME`):

```text
~/.decibles/
  config.toml   settings
  packs/        installed toolchain packs
  store/        content-addressed pack content (deduplicated)
  registries/   cached registry indexes (decibles registry add)
  cache/        downloads & scratch
  tmp/          transactional staging
  logs/         daily-rolling logs
```

## 2. Create or import a project

`decibles <path>` opens the IDE at a folder. **New Project** scaffolds a
language starter — Python, Rust, C++ or Go — with `decibles.toml`
(manifest), a build command, starter sources, and paired release scripts
(`build-release.sh` / `build-release.ps1`) producing single-executable or
portable-folder outputs.

```toml
# decibles.toml
[project]
name = "demo"
language = "python"
# toolchain = "python-pack"          # pin a Decibles+ pack (optional)
# toolchain_version = "3.12.16"      # exact pin (optional)

[build]
command = "python main.py"
```

## 3. Install a toolchain pack

Use the IDE's Toolchain browser (registry packs, install progress, storage
overview) or the CLI:

```sh
# From a registry that CI has published packs to:
decibles registry add main https://raw.githubusercontent.com/Ohiocteator22/Lifeless-Decibles-Dependencies/main/registry.toml
decibles registry show main
# ... then install from the Toolchain browser, or:

# From a local archive (dev workflow):
decibles install ./python-pack-3.12.16+20261110+0.13.9-x86_64-unknown-linux-gnu.tar.zst
decibles packs
```

Packs are checksum-pinned and manifest-verified before anything is
written; identical content is stored once and hardlinked.

## 4. Build

The **Build** panel runs the project's `[build]` command inside the
scoped toolchain environment: the pack's `bin/` is first on `PATH`, its
`lib/` on the library path, and `DECIBLES_PACK_DIR` points at the pack
root. Set the toolchain via **Build → Set Toolchain** (writes the
`toolchain` field to `decibles.toml`).

Headless (CI-friendly), with exit-code propagation:

```sh
decibles run --project . -- python main.py
decibles run --project . -- sh build-release.sh      # PyInstaller single exe
decibles env --toolchain python-pack --json          # inspect the scoped env
```

Verified end-to-end (Linux): `decibles run -- python3 -c 'import sys;
print(sys.executable)'` resolves to the installed pack interpreter, and
PyInstaller's `--onefile` / `--onedir` outputs both execute.

## 5. Diagnose

```sh
decibles doctor            # platform, home layout, packs, WSL status
decibles doctor --json     # machine-readable (attach to bug reports)
```

Next stops: `docs/TROUBLESHOOTING.md` when something bites,
`docs/SDK.md` for the platform library APIs, `docs/SUPPORT_MATRIX.md`
for what runs where.
