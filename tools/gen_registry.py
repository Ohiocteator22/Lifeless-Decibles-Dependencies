#!/usr/bin/env python3
"""Generate registry.toml release entries from built pack archives.

Scans `dist/<pack_id>-<version>-<target>.tar.zst` (+ `.sha256` sidecars
produced by build_pack.py), and rewrites `registry.toml` with per-target
`releases` blocks and `status = "released"` for packs that have at least
one published archive.

The archive URL is `<url_prefix>/<file name>`; the prefix defaults to the
Dependencies repo's GitHub Releases `latest` download path and can be
overridden for a CDN:

  python tools/gen_registry.py --url-prefix \
      "https://github.com/Ohiocteator22/Lifeless-Decibles-Dependencies/releases/download/packs-v1"

The generated registry keeps a fixed header comment; all pack entries are
regenerated from the manifests + dist artifacts (docs/MANIFEST_SPEC.md).
"""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
import tomllib
from pathlib import Path

DEFAULT_URL_PREFIX = (
    "https://github.com/Ohiocteator22/Lifeless-Decibles-Dependencies/releases/download/packs-latest"
)

FILE_RE = re.compile(r"^(?P<pack>[a-z0-9-]+)-(?P<target>[a-z0-9_-]+)\.tar\.zst$")


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        while chunk := fh.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--dist", type=Path, default=None, help="directory with built packs")
    parser.add_argument("--url-prefix", default=DEFAULT_URL_PREFIX)
    args = parser.parse_args()

    root: Path = args.root
    dist: Path = args.dist or root / "dist"
    registry_path = root / "registry.toml"

    with (root / "registry.toml").open("rb") as fh:
        registry = tomllib.load(fh)

    # Index existing manifests: pack id -> name/description.
    manifests: dict[str, dict] = {}
    for pack in registry.get("packs", []):
        manifest_file = root / pack["manifest_path"]
        if manifest_file.is_file():
            with manifest_file.open("rb") as fh:
                manifests[pack["id"]] = tomllib.load(fh)

    # Collect built archives: pack id -> {target: (file, version)}.
    built: dict[str, dict[str, tuple[Path, str]]] = {}
    for archive in sorted(dist.glob("*.tar.zst")):
        match = FILE_RE.match(archive.name)
        if not match:
            print(f"  skipping unrecognized {archive.name}", file=sys.stderr)
            continue
        pack_id = match.group("pack")
        target = match.group("target")
        # Version is embedded in the sidecar... no: versions come from the
        # manifest's component list; recover from the manifest.
        manifest = manifests.get(pack_id)
        if manifest is None:
            print(f"  no manifest for built pack `{pack_id}`", file=sys.stderr)
            continue
        version = "+".join(c["version"] for c in manifest["components"])
        built.setdefault(pack_id, {})[target] = (archive, version)

    packs_out: list[str] = []
    for pack in registry.get("packs", []):
        pack_id = pack["id"]
        releases = built.get(pack_id, {})
        if releases:
            pack["status"] = "released"
        else:
            pack["status"] = pack.get("status", "planned")
        block = [
            "[[packs]]",
            f'id            = "{pack_id}"',
            f'name          = "{pack["name"]}"',
            f'description   = "{pack["description"]}"',
            f'status        = "{pack["status"]}"',
            f'manifest_path = "{pack["manifest_path"]}"',
        ]
        for target, (archive, version) in sorted(releases.items()):
            size = archive.stat().st_size
            sha = sha256_of(archive)
            block += [
                "",
                f"[packs.releases.{target}]",
                f'url        = "{args.url_prefix.rstrip("/")}/{archive.name}"',
                f'sha256     = "{sha}"',
                f"size_bytes = {size}",
                f'version    = "{version}"',
            ]
        packs_out.append("\n".join(block))
        if releases:
            print(f"  {pack_id}: released for {', '.join(sorted(releases))}")
        else:
            print(f"  {pack_id}: no built archives (stays `{pack['status']}`)")

    header = """# Decibles+ registry index — served from this repository.
#
# Schema: docs/MANIFEST_SPEC.md (Lifeless-Decibles) — schema_version 1.
#
# GENERATED FILE: release blocks are produced by `tools/gen_registry.py`
# from the packs built in dist/. Edit pack descriptions in registry.toml
# and re-run the tool, or edit the manifests under packs/ directly.

schema_version = 1
name = "Lifeless-Decibles Dependencies"
"""
    body = header + "\n" + "\n\n".join(packs_out) + "\n"
    registry_path.write_text(body, encoding="utf-8")
    print(f"wrote {registry_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
