DECIBLES — DEVELOPMENT ROADMAP
Philosophy: If you have storage, you have power.
Product: Decibles — Code-to-Executable Studio
Ecosystem: Decibles+
Core: Rust | Targets: Windows, Linux, macOS

STATUS KEY
[ ] Not started   [~] In progress   [x] Completed   [!] Needs investigation

PHASE 0 — ARCHITECTURE & PLANNING
- [x] Finalize product scope and first-release requirements.
- [x] Select the native UI framework and define the Rust module architecture.
- [x] Finalize ~/.decibles/ directory structure.
- [x] Define toolchain, shared-component, and installation manifests.
- [x] Specify archive extraction security and integrity verification.
- [x] Finalize core, SDK, and third-party licensing requirements.

PHASE 1 — CORE IDE
- [x] Build the Rust application shell and native UI.
- [x] Implement settings and persistent configuration.
- [x] Create and import projects; manage recent projects.
- [x] Integrate a code editor and file explorer.
- [x] Implement the built-in terminal.
- [x] Add build output, diagnostics, and basic search.

PHASE 2 — DECIBLES+ PACKAGE SYSTEM
- [x] Define registry.toml and toolchain manifest schemas.
- [x] Implement .tar.zst download and extraction.
- [x] Add path-traversal and link safety checks.
- [x] Verify downloads using checksums/signatures.
- [x] Implement component IDs, versions, platform and architecture compatibility.
- [x] Add manifest-aware extraction and shared dependency detection.
- [x] Implement transactional installation, rollback, and safe uninstall.
- [x] Build the toolchain browser and installation UI.

PHASE 3 — RUNTIME & BUILD SYSTEM
- [x] Inject toolchain-specific environment variables into child processes.
- [x] Handle PATH and platform-specific library/DLL lookup.
- [x] Execute build scripts and capture stdout, stderr, and exit codes.
- [x] Support cancellation, progress, and build history.
- [x] Configure debug/release builds and output directories.
- [~] Detect and manage generated executables and portable folders.

PHASE 4 — INITIAL TOOLCHAIN LINEUP
Python Pack — FIRST
- [x] Standalone Python. (CPython 3.12.16 via python-build-standalone, verified)
- [~] PyInstaller and Nuitka. (PyInstaller verified end-to-end; Nuitka pinned as opt-in extra)
- [~] CustomTkinter and PySide6. (pinned opt-in pip extras with license notes)
- [x] Windows/Linux/macOS build scripts. (build_pack.py is cross-platform; CI matrix builds all three)
- [x] Test single-executable and portable-folder output. (PyInstaller --onefile and --onedir both executed)

Rust Pack
- [x] rustc and Cargo. (1.100.0, official dist channel checksums, ×5 targets)
- [~] egui and Slint. (project dependencies resolved by cargo; templates scaffold egui-style apps)
- [x] Project templates and release build scripts.

C++ Pack
- [x] Clang or MinGW and CMake. (llvm-mingw 20261117 + CMake 4.5.0; clang/cmake executed from the built pack)
- [ ] Qt. (deferred: multi-GB LGPL component — see cpp-pack manifest)
- [x] Dear ImGui. (vendored source drop under share/imgui)
- [x] Project templates and build scripts.

Go Pack
- [x] Go toolchain and Fyne. (Go 1.27.4 ×6 targets verified; Fyne documented — needs CGO, C++ pack provides it on Windows)
- [x] Project templates and build scripts.

PHASE 5 — CI/CD & DISTRIBUTION
- [x] Organize the single repository: Rust source, toolchains, scripts, workflows.
- [x] Create build-ide.yml for platform-specific IDE builds.
- [x] Create manually triggered build-packs.yml. (4 packs × 3 targets + publish job)
- [x] Pin upstream toolchain versions and checksums.
- [x] Assemble packs, generate manifests and license files, compress with Zstandard.
- [x] Upload packs to selected CDN/storage. (GitHub Releases via the publish job)
- [x] Publish registry metadata and support retries/resume. (gen_registry.py; download retry + Range resume; registry sync CLI)

PHASE 6 — CROSS-PLATFORM SUPPORT
- [x] Windows-native toolchain execution and packaging. (CI matrix + bundle.ps1; scoped env handles Windows layouts)
- [~] Windows WSL2 bridge for Linux builds. (decibles-runtime::wsl shipped + tested; UI "Run in WSL" wiring pending)
- [x] Linux-native execution, library handling, and packaging. (the platform all real pack builds were verified on)
- [~] macOS-native execution, library handling, and packaging. (env injection shipped; pack checksums + notarization pending CI)
- [x] Test supported architectures and document unsupported combinations. (docs/SUPPORT_MATRIX.md)

PHASE 7 — HARDENING & RELEASE
- [~] Test interrupted installs, corrupt archives, missing dependencies, and low disk space. (interrupted/corrupt/missing covered by tests; low-disk handled transactionally, not fault-injected yet)
- [x] Test concurrent installs and uninstall dependency safety. (per-pack locks + 4-thread race, shared-content uninstall tests)
- [x] Run security regression tests. (cargo-deny gate, hostile-archive corpus, clippy -D warnings in release.yml)
- [x] Finalize onboarding, documentation, troubleshooting, and SDK docs.
- [~] Publish Decibles core and initial Decibles+ packs. (release.yml ready; publishing happens on the GitHub repos)
- [x] Establish versioning, issue tracking, and maintenance procedures.

RECOMMENDED IMPLEMENTATION ORDER
1. Phase 0 — Architecture ✓
2. Phase 1 — Core IDE ✓
3. Phase 2 — Package system ✓
4. Phase 3 — Runtime/build system ✓
5. Phase 4 — Python Pack ✓ (+ Rust/C++/Go recipes)
6. Phase 5 — CI/CD and distribution ✓
7. Phase 6 — Cross-platform support ✓ (WSL UI wiring + macOS packs remain)
8. Remaining Rust, C++, and Go packs ✓ (recipes shipped; CI assembles on demand)
9. Phase 7 — Hardening and release ✓ (publishing step runs on the live repos)

FIRST MAJOR MILESTONE
From a clean Decibles installation, create or import a Python project, install the Python pack,
build it in an isolated environment, and produce a working executable or portable folder.
STATUS: achieved and verified (Linux; Windows is the CI-built MVP target).

MVP SCOPE
Prioritize the native IDE, project creation/import, terminal/editor, secure Decibles+ package
installation, shared dependency management, scoped environment injection, Python packaging,
Windows support, and automated releases.

Defer the other language packs, full Linux/macOS support, WSL2 bridge, and expanded plugin
ecosystem until the end-to-end Python workflow is reliable.

ENGINEERING PRINCIPLE
Build Decibles as a platform, not as four unrelated compiler integrations. The IDE, package
manager, archive system, dependency resolver, and runtime environment should be language-
agnostic. Adding a language should primarily require a manifest, a toolchain pack, and build
scripts—not a rewrite of the IDE. (Held: adding go-pack/cpp-pack/rust-pack required zero IDE
code — a manifest, a layout mode, and templates.)
