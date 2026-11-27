#!/usr/bin/env python3
"""Validate the registry index and every pack manifest against the schema
described in docs/MANIFEST_SPEC.md (Lifeless-Decibles).

Usage: python tools/validate_manifests.py [--root PATH]

Exit codes: 0 = valid, 1 = invalid (problems printed to stderr).
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path

TARGETS = {
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
}
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
STATUSES = {"released", "planned"}


class Problems(list):
    def add(self, where: str, message: str) -> None:
        self.append(f"{where}: {message}")


def load_toml(path: Path, problems: Problems) -> dict:
    try:
        with path.open("rb") as fh:
            return tomllib.load(fh)
    except FileNotFoundError:
        problems.add(path, "file is missing")
    except tomllib.TOMLDecodeError as err:
        problems.add(path, f"TOML parse error: {err}")
    return {}


def validate_registry(root: Path, problems: Problems) -> list[Path]:
    path = root / "registry.toml"
    data = load_toml(path, problems)
    if not data:
        return []

    if data.get("schema_version") != 1:
        problems.add(path, f"schema_version must be 1, found {data.get('schema_version')!r}")
    if not str(data.get("name", "")).strip():
        problems.add(path, "name must be a non-empty string")

    seen: set[str] = set()
    manifest_paths: list[Path] = []
    for index, pack in enumerate(data.get("packs", [])):
        where = f"{path} packs[{index}]"
        pack_id = str(pack.get("id", ""))
        if not pack_id:
            problems.add(where, "id must be a non-empty string")
        elif pack_id in seen:
            problems.add(where, f"duplicate pack id `{pack_id}`")
        seen.add(pack_id)
        if pack.get("status") not in STATUSES:
            problems.add(where, f"status must be one of {sorted(STATUSES)}")
        manifest_path_value = str(pack.get("manifest_path", ""))
        if not manifest_path_value:
            problems.add(where, "manifest_path must be a non-empty string")
            continue
        releases = pack.get("releases") or {}
        for target, release in releases.items():
            rwhere = f"{where} releases[{target}]"
            if target not in TARGETS:
                problems.add(rwhere, f"unknown target `{target}`")
            url = str(release.get("url", ""))
            if not url.startswith("https://"):
                problems.add(rwhere, "url must be https")
            sha = str(release.get("sha256", ""))
            if not SHA256_RE.fullmatch(sha):
                problems.add(rwhere, "sha256 must be 64 lowercase hex chars")
            size = release.get("size_bytes")
            if not isinstance(size, int) or size <= 0:
                problems.add(rwhere, "size_bytes must be a positive integer")
            if not str(release.get("version", "")).strip():
                problems.add(rwhere, "version must be a non-empty string")

        manifest_path = root / manifest_path_value
        if manifest_path.is_file():
            # Validate whatever exists; `planned` packs may not have a
            # manifest yet, `released` packs must.
            manifest_paths.append(manifest_path)
        elif pack.get("status") == "released":
            problems.add(where, f"released pack manifest is missing: {manifest_path}")
    return manifest_paths


def validate_pack_manifest(path: Path, problems: Problems) -> None:
    data = load_toml(path, problems)
    if not data:
        return

    if data.get("schema_version") != 1:
        problems.add(path, f"schema_version must be 1, found {data.get('schema_version')!r}")
    pack_id = str(data.get("id", ""))
    if not pack_id:
        problems.add(path, "id must be a non-empty string")
    if path.parent.name != pack_id:
        problems.add(path, f"directory `{path.parent.name}` does not match pack id `{pack_id}`")
    for field in ("name", "vendor"):
        if not str(data.get(field, "")).strip():
            problems.add(path, f"{field} must be a non-empty string")

    license_info = data.get("license") or {}
    if not str(license_info.get("spdx", "")).strip():
        problems.add(path, "license.spdx must be a non-empty string")
    if not str(license_info.get("license_file", "")).strip():
        problems.add(path, "license.license_file must be a non-empty string")

    components = data.get("components") or []
    if not components:
        problems.add(path, "manifest must declare at least one component")

    # First pass: collect ids so dependencies may be declared before or
    # after the component that depends on them.
    ids: set[str] = set()
    for index, component in enumerate(components):
        component_id = str(component.get("id", ""))
        if component_id:
            if component_id in ids:
                problems.add(f"{path} components[{index}]", f"duplicate component id `{component_id}`")
            ids.add(component_id)

    for index, component in enumerate(components):
        where = f"{path} components[{index}]"
        component_id = str(component.get("id", ""))
        if not component_id:
            problems.add(where, "id must be a non-empty string")
            continue
        if not str(component.get("version", "")).strip():
            problems.add(where, f"component `{component_id}` needs a version")

        targets = component.get("targets") or {}
        if not targets:
            problems.add(where, f"component `{component_id}` declares no targets")
        for target, artifact in targets.items():
            if target not in TARGETS:
                problems.add(where, f"component `{component_id}`: unknown target `{target}`")
            sha = str(artifact.get("sha256", ""))
            if not SHA256_RE.fullmatch(sha):
                problems.add(
                    where,
                    f"component `{component_id}` target `{target}`: sha256 must be 64 lowercase hex chars",
                )
            url = str(artifact.get("url", ""))
            if not url.startswith("https://"):
                problems.add(
                    where,
                    f"component `{component_id}` target `{target}`: url must be https",
                )
            size = artifact.get("size_bytes")
            if not isinstance(size, int) or size <= 0:
                problems.add(
                    where,
                    f"component `{component_id}` target `{target}`: size_bytes must be a positive integer",
                )

        for dep in component.get("depends_on") or []:
            if dep not in ids:
                problems.add(
                    where,
                    f"component `{component_id}` depends on unknown component `{dep}`",
                )

    # Cycle detection (iterative DFS with colors).
    WHITE, GREY, BLACK = 0, 1, 2
    color = {component_id: WHITE for component_id in ids}
    edges = {
        str(component.get("id", "")): list(component.get("depends_on") or [])
        for component in components
    }

    def visit(node: str) -> bool:  # True when a cycle was found
        color[node] = GREY
        for dep in edges.get(node, []):
            if color.get(dep) == GREY:
                return True
            if color.get(dep) == WHITE and visit(dep):
                return True
        color[node] = BLACK
        return False

    for node in list(ids):
        if color[node] == WHITE and visit(node):
            problems.add(path, f"dependency cycle involving `{node}`")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    args = parser.parse_args()

    problems = Problems()
    manifest_paths = validate_registry(args.root, problems)
    for manifest_path in manifest_paths:
        validate_pack_manifest(manifest_path, problems)

    if problems:
        print(f"{len(problems)} problem(s) found:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        return 1
    print("registry and pack manifests are valid")
    return 0


if __name__ == "__main__":
    sys.exit(main())
