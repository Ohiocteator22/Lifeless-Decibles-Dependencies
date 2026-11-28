# Manifest specification (draft v1)

Status: draft · Parser: `decibles-registry` · Archive manifest enforcement:
`decibles-archive`

This document specifies the three TOML documents that drive Decibles+.

## 1. Pack archive manifest — `decibles-manifest.toml`

Carried as the **first entry** of every `.tar.zst` pack archive. It is the
source of truth for what extraction may write; the archive must match it
exactly.

```toml
schema_version = 1
pack_id     = "python-pack"
pack_version = "3.12.7-1"
total_bytes = 412_000_000        # uncompressed size budget (bomb guard)
file_count  = 18_542

[[files]]
path   = "python/bin/python3.12"
size   = 18_234_112
sha256 = "b5bb9d8014a0f9b1d61e21e796d78dccdf1352f23cd32812f4850b878ae4944c"
```

### Rules

1. `schema_version` must be `1`.
2. The manifest entry itself is not listed in `files` and must be first.
3. Every other entry must appear in `files` exactly once; entries not in the
   manifest are refused; manifest entries missing from the archive are an
   error (transaction fails, staging directory is discarded).
4. Only regular files and directories are allowed. Symlinks, hardlinks,
   device nodes and FIFOs are refused outright. Packs that need link-like
   sharing use the store's hardlink mechanism at install time instead.
5. Paths are relative, slash-separated, UTF-8, and must pass the path-safety
   checks in `decibles-archive::validate_entry_path`:
   - no absolute paths, no `.`/`..` components, no empty components,
   - no drive letters or backslashes,
   - no Windows-reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1-9`,
     `LPT1-9`, case-insensitive, with or without extension),
   - no trailing dots or spaces in any component,
   - no characters invalid on Windows filesystems: `< > : " | ? *`.
6. `total_bytes` is enforced during streaming: decompression stops once the
   budget is exceeded (Zstandard ratios above 1000:1 make a crafted archive a
   disk-exhaustion attack).
7. `file_count` is enforced against the same style of guard (see
   `MAX_FILE_COUNT` in `decibles-archive`).

## 2. Toolchain pack manifest — `manifest.toml`

One per pack, stored in the Dependencies repository. Describes what a pack
installs and where archives live.

```toml
schema_version = 1
id      = "python-pack"
name    = "Python Pack"
vendor  = "Python Software Foundation / Astral (python-build-standalone)"

[license]
spdx         = "PSF-2.0 AND MIT"
license_file = "pack-THIRDPARTY.md"

[[components]]
id = "cpython"
version = "3.12.16"
depends_on = []

[components.targets.x86_64-pc-windows-msvc]
url        = "https://github.com/astral-sh/python-build-standalone/releases/download/20261110/cpython-3.12.16+20261110-x86_64-pc-windows-msvc-install_only_stripped.tar.gz"
sha256     = "355ee61b8207b91574491b1c6dc9b0ebb4408fc56bfafe498f3ef439314b52dc"
size_bytes = 22365213

[[components]]
id = "uv"
version = "0.13.9"
depends_on = []
```

### Rules

1. Target keys must be Rust-style triples from the set in
   `decibles-registry::TARGETS`.
2. `depends_on` references component `id`s within the same pack; the graph
   must be acyclic and complete (`validate_graph`).
3. `sha256` pins the archive **as downloaded from upstream** (upstream
   archives may be `.tar.gz` or `.zip`; pack CI verifies the hash, then
   repacks the assembled tree as `.tar.zst` with a `decibles-manifest.toml`).
   The pack CI recomputes it and fails the build on drift.
4. `license.spdx` is an SPDX expression; `license_file` must exist in the
   published pack and is displayed in the toolchain browser.
5. Versions are upstream-aligned; pack revisions use a `-N` suffix.

## 3. Registry index — `registry.toml`

Served from the Dependencies repository root; the IDE fetches it to list
available packs.

```toml
schema_version = 1
name = "Lifeless-Decibles Dependencies"

[[packs]]
id             = "python-pack"
name           = "Python Pack"
description    = "CPython + PyInstaller + Nuitka for building executables"
status         = "released"          # released | planned
manifest_path  = "packs/python-pack/manifest.toml"

# Optional: published pack archives (present once CI has built them).
[packs.releases.x86_64-unknown-linux-gnu]
url        = "https://…/python-pack-3.12.16-x86_64-unknown-linux-gnu.tar.zst"
sha256     = "…"                  # of the assembled .tar.zst
size_bytes = 73_000_000
version    = "3.12.16+20261110+0.13.9"
```

### Rules

1. `status = "planned"` packs are listed but not installable.
2. `manifest_path` is resolved relative to the registry base URL.
3. `releases` entries are validated like component targets (https URL,
   lowercase-hex SHA-256, positive size, non-empty version); a release for a
   target makes the pack installable on that platform.
4. When a minisign public key is configured in the app, the registry document
   must be accompanied by `registry.toml.minisig`; installs verify the
   signature before downloading (docs/SECURITY_MODEL.md §4). Without a
   configured key, installs proceed on archive checksums alone and the UI
   warns.

## 4. Versioning rules

* Pack versions are upstream-aligned (`3.12.16+20261110`); pack revisions
  append a `-N` suffix (`…-1`). The assembled pack archive version joins its
  component versions with `+` (`3.12.16+20261110+0.13.9`), matching the
  archive manifest's `pack_version`.
* Component versions follow their upstream scheme verbatim.
* Reinstalling the same pack id + version requires `--force` (replacement);
  otherwise the installer reports `AlreadyInstalled`.
* Identical content is installed once: the installer content-hashes every
  tree into the store, so a second pack (or a forced reinstall) with the same
  bytes only bumps the reference count.

## 5. Component partitioning (planned)

Packs currently ship as one archive with a monolithic tree, so cross-pack
sharing happens at whole-pack granularity. A future pack-layout revision
allows `components/<id>/` subtrees inside the archive; the installer will
then content-address each component separately, which is what makes e.g. a
MinGW toolchain shared between the Python (Nuitka) and C++ packs. The store,
records and refcount machinery already support it — only the archive layout
and assembler change.

## 6. Project manifest — `decibles.toml`

Per-project metadata (see `decibles-project` for the schema and
docs/ARCHITECTURE.md for scope). The manifest is optional metadata around an
ordinary source directory; importing an existing folder never rewrites source
files.
