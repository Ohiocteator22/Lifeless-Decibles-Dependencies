# Pack authoring guide

How to add a toolchain pack to this repository. A pack is **data**: a
manifest plus CI. The Decibles IDE needs no code changes to consume a new
language — that is the whole point of the platform design.

## 1. Manifest

Create `packs/<id>/manifest.toml` (`<id>` must match the manifest's `id`
field). Every component declares per-target upstream archives:

* `url` — the **upstream** archive (`.tar.gz` or `.zip`; pack CI repacks to
  `.tar.zst`).
* `sha256` — the archive hash **as downloaded**. Get it from the upstream
  project when it publishes sidecar files (uv does), otherwise download and
  `sha256sum` it locally, then let CI re-verify on every build.
* `size_bytes` — the upstream archive size in bytes (shown as the download
  size before installing).

Validate with `python tools/validate_manifests.py --root .`.

## 2. What pack CI does per target

`tools/build_pack.py` (called by `build-packs.yml`):

1. Downloads every component's archive for the target and verifies SHA-256.
2. Extracts into the pack tree:
   - `install_only`-style trees (a single `python/` top dir) are unwrapped to
     the pack root;
   - single-binary tools (uv) land in `bin/`.
3. Optionally pip-installs pinned build tools (PyInstaller for the Python
   pack — pinned so it matches the bundled interpreter).
4. **Materializes symlinks into plain files** — the Decibles pack format
   refuses links at extraction time (docs/SECURITY_MODEL.md), and it also
   rewrites pip-generated shebangs that point into the build machine's
   staging directory.
5. Generates the archive-level `decibles-manifest.toml` (every file, its
   size, its SHA-256, plus the uncompressed-size budget) and writes it as
   the **first** entry of the archive.
6. Compresses with Zstandard (level 19) and emits a `.sha256` sidecar.

## 3. Registering the pack

Add the pack to `registry.toml` with `status = "planned"`. After the first
CI build is published to external storage, flip it to `released`.

## 4. Per-language notes

* **Python** — python-build-standalone `install_only_stripped` builds are
  relocatable and redistributable (PSF license). `uv` ships SHA-256 sidecar
  files; pin them from the release page. PyInstaller via pip, pinned.
  PySide6/CustomTkinter are deliberately **not** in the pack: user projects
  pull them at build time through uv, keeping the pack small.
* **Rust** — the official dist tarballs (`rust-<ver>-<target>.tar.gz` from
  `static.rust-lang.org/dist`) are relocatable with `rustup`-less installs.
  egui/Slint are *project dependencies*, not pack components — pre-warming a
  cargo registry cache is a separate, larger pack (see the roadmap review).
* **C++** — MSVC `cl.exe` cannot be redistributed; use MinGW-w64 or
  llvm-mingw releases. Qt is its own pack (LGPL documentation obligations);
  Dear ImGui is source-only and trivial.
* **Go** — the official tarball is relocatable by design. Fyne requires CGO:
  macOS needs Xcode Command Line Tools (detect and guide the user — it
  cannot be bundled), Windows needs the bundled MinGW from the C++ pack.

## 5. Upstream hygiene

* Pin exact release tags; never "latest" URLs.
* Record the pin in `docs/UPSTREAM_SOURCES.md`.
* CI re-verifies every hash; a changed upstream fails the build instead of
  silently shipping new bytes.
* Generate `pack-THIRDPARTY.md` from the manifest's license fields and each
  component's upstream notice files — never hand-maintain it.
