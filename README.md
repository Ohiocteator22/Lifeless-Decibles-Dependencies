# Lifeless-Decibles-Dependencies

The Decibles+ package repository: toolchain pack manifests, the pack build
pipeline, and the registry index that the Decibles IDE consumes.

- `registry.toml` — the pack index (`schema_version = 1`, see the
  Lifeless-Decibles repo's `docs/MANIFEST_SPEC.md`).
- `packs/<id>/manifest.toml` — per-pack manifests with **hash-pinned upstream
  archives** (`sha256` is verified by CI; drift fails the build).
- `tools/validate_manifests.py` — schema validation, run on every push/PR.
- `tools/build_pack.py` — the pack assembler: download pinned upstream →
  verify → assemble → generate `decibles-manifest.toml` → compress as
  `.tar.zst` → `.sha256` sidecar.
- `.github/workflows/build-packs.yml` — manual pack builds for
  `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`,
  `aarch64-apple-darwin`.

## Verified end-to-end (2026-11-18)

The Linux `python-pack` build was run locally against the pinned sources:
CPython 3.12.16 + uv 0.13.9 + PyInstaller 6.11.1 → 8232 files, zero links,
and the produced archive was checked 1:1 against its generated
`decibles-manifest.toml` — the exact format the Decibles extractor enforces.

## Current pins (python-pack)

| Component | Version | Upstream |
| --- | --- | --- |
| cpython | 3.12.16+20261110 | [python-build-standalone](https://github.com/astral-sh/python-build-standalone) `install_only_stripped` |
| uv | 0.13.9 | [astral-sh/uv](https://github.com/astral-sh/uv) |

PyInstaller is pip-installed at pack-build time (pinned `6.11.1`) so it
always matches the bundled interpreter — see `docs/PACK_AUTHORING.md`.

## Status

All packs are `planned` in the registry until CI publishes archives to
external storage (Phase 5 of the roadmap — CDN/registry selection). After
the first published build, flip the pack to `released` and record the pack
archive checksum in the release notes.

## License

MIT — the manifests and build recipes are maximally reusable. Upstream
toolchains keep their own licenses, recorded per pack in the manifest's
`license.spdx` field and shipped in the pack's `pack-THIRDPARTY.md`.
