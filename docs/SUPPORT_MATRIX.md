# Platform support matrix

Status: shipped / partial / planned. "MVP" = the Windows-first first
milestone (roadmap: Windows-native execution + automated releases).

## Platforms

| Platform | Triple | IDE shell | Pack install | Scoped env | Toolchain builds | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Windows 10/11 x64 | `x86_64-pc-windows-msvc` | shipped | shipped | shipped (PATH prepending; DLL search uses app/system dirs) | shipped | MVP target; CI builds every push (`build-ide.yml`) |
| Linux x64 (glibc) | `x86_64-unknown-linux-gnu` | shipped | shipped | shipped (`PATH` + `LD_LIBRARY_PATH`; rpath `$ORIGIN` recommended for shipped binaries) | shipped (Python/Go/C++ packs real-built) | all packs real-verified on this platform |
| macOS arm64 | `aarch64-apple-darwin` | shipped (eframe) | shipped | shipped (`DYLD_FALLBACK_LIBRARY_PATH`; SIP strips DYLD_* for protected binaries — packs ship plain files) | partial (pack CI ships once checksums are recorded by CI) | code signing/notarization planned (Phase 7) |
| Linux arm64 | `aarch64-unknown-linux-gnu` | planned | planned | shipped (same code path) | planned | manifests already declare these targets where upstream ships them |
| Windows arm64 | `aarch64-pc-windows-msvc` | planned | planned | shipped | planned | |
| macOS x64 (Intel) | `x86_64-apple-darwin` | planned | planned | shipped | planned | retire date follows Apple's cadence |

## Language packs (Phase 4 lineup)

| Pack | Components (pinned) | Targets | Status | Verification |
| --- | --- | --- | --- | --- |
| `python-pack` | CPython 3.12.16 (python-build-standalone), uv 0.13.9, PyInstaller 6.11.1 (pip, default); optional pinned extras: Nuitka 4.3.5, CustomTkinter 6.0.0, PySide6 6.12.0 | windows-x64, linux-x64, macos-arm64 | shipped | Linux pack real-built and round-tripped through the installer; bundled interpreter + PyInstaller single-executable and portable-folder outputs executed |
| `go-pack` | Go 1.27.4 | all 6 | shipped (recipe) | Linux pack real-built; bundled `go version` executed |
| `cpp-pack` | llvm-mingw 20261117 (clang 23.1.6 + mingw-w64), CMake 4.5.0, Dear ImGui 1.93.0 (vendored source) | windows-x64, linux-x64 (macOS once CI pins checksums) | shipped (recipe) | Linux pack real-built; bundled `cmake` and `clang` executed; ImGui tree present. Qt intentionally deferred (multi-GB LGPL component) |
| `rust-pack` | rustc / cargo / rust-std / clippy / rustfmt 1.100.0 | all 5 | shipped (recipe) | checksums pinned from the official dist channel; CI assembles on demand (component-overlay layout) |

`egui`/`Slint` (Rust) and `Fyne` (Go) are project dependencies resolved by
cargo/`go get`, not pack content; templates scaffold them (see
`crates/decibles-project`). Go GUI with Fyne needs CGO — on Windows use the
C++ pack's mingw clang as the C compiler; the pure-Go Ebitengine template
needs nothing extra.

## Output formats (Phase 4 test matrix)

| Output | Producer | Tested with real data |
| --- | --- | --- |
| Single executable (onefile) | PyInstaller `--onefile` | yes (Linux, run verified) |
| Portable folder (onedir) | PyInstaller `--onedir` | yes (Linux, run verified) |
| Cargo release binary | `cargo build --release` | template script shipped |
| CMake release build | `cmake --build build` | template script shipped |
| Go single static binary | `go build -trimpath -ldflags "-s -w"` | template script shipped |

## Cross-platform mechanisms (Phase 6)

| Mechanism | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Library lookup | `PATH` for tool DLLs; `SetDefaultDllDirectories`/`AddDllDirectory` planned hook for pack DLL dirs | `LD_LIBRARY_PATH` prepend | `DYLD_FALLBACK_LIBRARY_PATH` (SIP may strip for protected processes) |
| WSL2 bridge (Linux builds from Windows) | `decibles-runtime::wsl` — detect, path translation, `wsl.exe -d … sh -lc` | n/a | n/a |
| CI matrix | `build-ide.yml` (windows-latest) | `build-ide.yml` (ubuntu-latest) | `build-ide.yml` (macos-latest) |
| Bundling | zip via workflow | tar.gz via workflow | tar.gz scaffold; .app bundle + notarization planned |

## Known gaps / unsupported combinations

* **macOS packs**: recipes exist for the target, but CI must record the
  llvm-mingw/CMake macOS checksums before cpp-pack ships there.
* **aarch64 Windows/Linux**: manifests declare the targets where upstream
  publishes them (Go: all; Rust: no Windows-ARM dist for clippy/rustfmt
  composite); IDE binaries for those hosts are planned.
* **Qt for C++**: deferred by size and licensing (see
  `packs/cpp-pack/manifest.toml`).
* **Nuitka on Windows** needs MinGW64 (from cpp-pack) or MSVC — documented
  in TROUBLESHOOTING.md; verified on Linux only.
* **WSL2 bridge** is a scaffold: detection/path-translation/command
  wrapping are implemented and unit-tested; UI wiring ("Run in WSL" toggle)
  lands with the Windows-focused iteration.
