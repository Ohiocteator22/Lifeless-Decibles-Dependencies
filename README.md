# Lifeless-Decibles — the Decibles boilerplate

**Decibles** is a native *Code-to-Executable Studio*: an IDE, a package
manager, an archive system, a dependency resolver and a runtime environment
that are independent of any particular programming language. This repository
is the **application build** implemented over the open scaffold: a working
native IDE shell (file explorer, highlighted editor, PTY terminal, build
runner) plus the Decibles+ platform libraries with their security tests.

- Language: Rust (stable) · Targets: Windows, Linux, macOS
- UI: `egui`/`eframe` (native, no web stack)
- Licensing: open core — see [docs/OPEN_CORE.md](docs/OPEN_CORE.md)

## What is implemented (v0.7.0-dev — roadmap Phases 1–7)

| Part | State |
| --- | --- |
| Cargo workspace, CI, formatting, supply-chain config | done |
| `decibles-core` (paths, config, logging, errors) | done |
| `decibles-archive` — manifest-driven `.tar.zst` extraction | done, hostile-archive corpus green |
| `decibles-store` — content-addressed store, refcounting, hardlinks | done |
| `decibles-registry` — registry/manifest parsing + dependency-graph validation | done |
| `decibles-env` — scoped child environments, library-path injection | done |
| `decibles-installer` — transactional installs, retry+resume downloads, registry sync, per-pack locks | done |
| `decibles-runtime` — scoped build execution, capture, cancel, JSONL history, WSL2 bridge | done |
| `decibles-terminal` — PTY sessions (ConPTY/openpty), ring buffer, kill | done |
| `decibles-project` — decibles.toml, templates + release scripts, language detection | done |
| `decibles-editor` — syntect engine + egui layout bridge | done |
| `decibles-ui` — explorer, editor tabs, terminal, build output, toolchain browser, settings | working v1 |
| `decibles` binary — IDE + `install`/`uninstall`/`packs`/`run`/`env`/`registry`/`doctor` CLI | done |
| Toolchain packs — python/go/cpp recipes pinned & verified; rust recipe pinned | done (CI assembles) |
| CI/CD — build-ide.yml (3 OS), build-packs.yml (4 packs), release gate with cargo-deny | done |
| Hardening — concurrent installs, uninstall safety, rollback, security regression gate | done |

See [docs/IMPLEMENTATION_STATUS.md](docs/IMPLEMENTATION_STATUS.md) for the
per-phase detail and [CHANGELOG.md](CHANGELOG.md) for the iteration history.

## Quick start

```sh
cargo build --workspace
cargo test --workspace               # 119 tests, incl. PTY + hostile archives + installer hardening
cargo run -p decibles-app            # launches the IDE
cargo run -p decibles-app -- ~/src/my-project
cargo run -p decibles-app -- install path/to/pack.tar.zst   # headless pack install
cargo run -p decibles-app -- packs                          # list installed packs
cargo run -p decibles-app -- run -- python3 --version       # run inside the project toolchain
cargo run -p decibles-app -- registry add main https://…/registry.toml   # cache a registry
cargo run -p decibles-app -- doctor [--json]                # platform + installation health
```

## Repository layout

```
crates/
  decibles-core      paths (~/.decibles), config.toml, logging, errors
  decibles-archive   secure .tar.zst pack extraction (manifest-driven)
  decibles-store     content-addressed component store, refcounting
  decibles-registry  registry.toml + toolchain manifest schemas
  decibles-env       scoped child-process environments
  decibles-runtime   build execution, output capture, cancellation
  decibles-terminal  PTY sessions for the built-in terminal
  decibles-project   decibles.toml projects, language detection
  decibles-editor    syntax highlighting behind a swappable trait
  decibles-ui        the application shell (FSL-licensed UI layer)
  decibles-app       the `decibles` binary
docs/                architecture, security model, manifest spec, roadmap
.github/             CI and release workflows
```

## Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — crate map, threading, conventions
- [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md) — threat model for pack installation
- [docs/MANIFEST_SPEC.md](docs/MANIFEST_SPEC.md) — pack and registry manifest formats
- [docs/DECIBLES_HOME.md](docs/DECIBLES_HOME.md) — the `~/.decibles/` layout
- [docs/OPEN_CORE.md](docs/OPEN_CORE.md) — what is Apache-2.0, what is FSL
- [docs/ROADMAP.md](docs/ROADMAP.md) — the development roadmap
- [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md) — first-hour flow
- [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) — symptoms → fixes
- [docs/SDK.md](docs/SDK.md) — platform-library APIs + adding a language
- [docs/SUPPORT_MATRIX.md](docs/SUPPORT_MATRIX.md) — platform × feature support
- [docs/VERSIONING.md](docs/VERSIONING.md) — scheme and compatibility rules
- [docs/MAINTENANCE.md](docs/MAINTENANCE.md) — triage, releases, incidents

## Setting up your repository copy

See [SETUP.md](SETUP.md) for the exact commands to push this repository
(for example
[Ohiocteator22/Lifeless-Decibles](https://github.com/Ohiocteator22/Lifeless-Decibles))
and how the scaffold fork relates to this build.

## License

The application layer (`decibles-ui`, `decibles-app`) is licensed under the
[Functional Source License, Version 1.1, MIT Future License](LICENSE)
(FSL-1.1-MIT). The platform libraries under `crates/` are
[Apache-2.0](LICENSES/Apache-2.0.txt). Toolchain packs and manifests in the
[Lifeless-Decibles-Dependencies](https://github.com/Ohiocteator22/Lifeless-Decibles-Dependencies)
repository are MIT-licensed.
