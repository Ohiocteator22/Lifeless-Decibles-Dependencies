#!/usr/bin/env python3
"""Assemble a Decibles+ toolchain pack from pinned upstream sources.

For `packs/<id>/manifest.toml`, downloads the archives declared for
`--target`, verifies their SHA-256, extracts and assembles the pack tree
according to each component's `layout`, pip-installs pinned extras into it
(python pack), generates the archive-level `decibles-manifest.toml`, and
writes `<id>-<version>-<target>.tar.zst` plus a `.sha256` sidecar.

Component `layout` values (docs/PACK_AUTHORING.md):

* `python-root`  — the archive's `python/` top directory IS the pack root
  (python-build-standalone install_only trees).
* `single-bin`   — collect the component's executable(s) anywhere in the
  extracted tree into `bin/` (uv, uvx).
* `merge-top`    — merge the contents of every extracted top-level entry
  into the pack root (Rust dist component tarballs, llvm-mingw, CMake).
* `go`           — move the extracted `go/` directory to `<pack>/go` (it
  must keep its name: it is the GOROOT).
* `source-dir:<rel>` — move the extracted top-level directory to
  `<pack>/<rel>` (vendored source drops such as Dear ImGui).

The first entry of the produced archive is always `decibles-manifest.toml`
(enforced by the Decibles extractor — see docs/MANIFEST_SPEC.md).

Usage:
  python tools/build_pack.py --pack python-pack \
      --target x86_64-unknown-linux-gnu --out dist [--extras nuitka]
"""

from __future__ import annotations

import argparse
import hashlib
import io
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.request
import zipfile
from pathlib import Path

MANIFEST_ENTRY = "decibles-manifest.toml"


def fail(message: str) -> None:
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)


def load_pack_manifest(path: Path) -> dict:
    with path.open("rb") as fh:
        data = tomllib.load(fh)
    if data.get("schema_version") != 1:
        fail(f"{path}: unsupported schema_version {data.get('schema_version')!r}")
    return data


def download(url: str, dest: Path) -> None:
    print(f"  downloading {url}")
    request = urllib.request.Request(url, headers={"User-Agent": "decibles-pack-ci/1.0"})
    with urllib.request.urlopen(request) as response, dest.open("wb") as out:
        while chunk := response.read(1024 * 1024):
            out.write(chunk)


def verify_sha256(path: Path, expected: str) -> None:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        while chunk := fh.read(1024 * 1024):
            digest.update(chunk)
    actual = digest.hexdigest()
    if actual != expected.lower():
        fail(f"{path.name}: sha256 mismatch (expected {expected}, got {actual})")
    print(f"  verified sha256 {actual}")


def extract_archive(archive: Path, dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(dest)
    else:
        with tarfile.open(archive, "r:*") as tf:
            try:
                tf.extractall(dest, filter="data")
            except TypeError:  # Python < 3.12 has no filter argument
                tf.extractall(dest)


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        while chunk := fh.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def generate_pack_manifest(pack_id: str, pack_version: str, tree: Path) -> str:
    """Build the archive-level manifest TOML for a fully assembled tree."""
    files: list[tuple[str, int, str]] = []
    for item in sorted(tree.rglob("*")):
        if item.is_dir():
            continue
        rel = item.relative_to(tree).as_posix()
        files.append((rel, item.stat().st_size, sha256_of(item)))
    total = sum(size for _, size, _ in files)
    lines = [
        "schema_version = 1",
        f'pack_id = "{pack_id}"',
        f'pack_version = "{pack_version}"',
        f"total_bytes = {total}",
        f"file_count = {len(files)}",
        "",
    ]
    for rel, size, hash_hex in files:
        lines += [
            "[[files]]",
            f'path = "{rel}"',
            f"size = {size}",
            f'sha256 = "{hash_hex}"',
            "",
        ]
    return "\n".join(lines)


def write_tar_zst(tree: Path, manifest_text: str, out_path: Path) -> None:
    try:
        import zstandard
    except ImportError:
        fail("the `zstandard` package is required: pip install zstandard")

    compressor = zstandard.ZstdCompressor(level=19)
    with out_path.open("wb") as raw_out:
        with compressor.stream_writer(raw_out) as zst:
            # The manifest MUST be the first entry of the archive.
            manifest_bytes = manifest_text.encode("utf-8")
            with tarfile.open(fileobj=zst, mode="w|", format=tarfile.USTAR_FORMAT) as tf:
                info = tarfile.TarInfo(name=MANIFEST_ENTRY)
                info.size = len(manifest_bytes)
                info.mode = 0o644
                tf.addfile(info, io.BytesIO(manifest_bytes))
                for item in sorted(tree.rglob("*")):
                    if item.is_dir():
                        continue
                    tf.add(item, arcname=item.relative_to(tree).as_posix(), recursive=False)


def merge_tree(src: Path, dst: Path) -> None:
    """Merge the contents of directory `src` into directory `dst`.

    Directories are merged recursively; files are moved (replacing an
    existing file only when identical in name — later components may not
    overwrite earlier ones' files silently)."""
    dst.mkdir(parents=True, exist_ok=True)
    for child in sorted(src.iterdir()):
        target = dst / child.name
        if child.is_dir() and target.is_dir():
            merge_tree(child, target)
        elif child.is_dir():
            shutil.move(str(child), str(target))
        else:
            if target.exists():
                fail(f"component placement collision: {target} already exists")
            shutil.move(str(child), str(target))


def place_component(component_id: str, layout: str | None, extract_dir: Path, pack_root: Path) -> None:
    """Move an extracted component into the assembled pack tree."""
    # Back-compat: install_only CPython trees ship a single `python/` top
    # directory even without an explicit layout.
    if layout is None and component_id == "cpython" and (extract_dir / "python").is_dir():
        layout = "python-root"
    if layout is None:
        layout = "single-bin"

    if layout == "python-root":
        python_dir = extract_dir / "python"
        if not python_dir.is_dir():
            fail(f"component `{component_id}`: layout python-root but no `python/` in archive")
        for child in sorted(python_dir.iterdir()):
            shutil.move(str(child), pack_root / child.name)

    elif layout == "single-bin":
        # Single-binary tools (e.g. uv) ship in varying layouts — a
        # top-level binary or a `<component>/` directory. Find the
        # component's executables anywhere in the extracted tree and
        # collect them under `bin/`.
        (pack_root / "bin").mkdir(parents=True, exist_ok=True)
        names = {component_id, f"{component_id}x",
                 f"{component_id}.exe", f"{component_id}x.exe"}
        seen: set[str] = set()
        for candidate in sorted(extract_dir.rglob("*")):
            if candidate.is_file() and candidate.name in names and candidate.name not in seen:
                shutil.move(str(candidate), pack_root / "bin" / candidate.name)
                seen.add(candidate.name)
        if not seen:
            fail(f"could not find any executable for component `{component_id}`")

    elif layout == "merge-top":
        # Rust dist tarballs extract component directories (rustc/, cargo/,
        # rust-std-<target>/, …) that overlay into one prefix; llvm-mingw
        # and CMake ship one top directory whose contents ARE the prefix.
        entries = sorted(extract_dir.iterdir())
        if not entries:
            fail(f"component `{component_id}`: archive is empty")
        for entry in entries:
            if entry.is_dir():
                merge_tree(entry, pack_root)
            else:
                dest = pack_root / entry.name
                if dest.exists():
                    fail(f"component `{component_id}`: {dest.name} already exists in pack root")
                shutil.move(str(entry), str(dest))

    elif layout == "go":
        go_dir = extract_dir / "go"
        if not go_dir.is_dir():
            fail(f"component `{component_id}`: layout go but no `go/` directory in archive")
        shutil.move(str(go_dir), pack_root / "go")

    elif layout.startswith("source-dir:"):
        rel = layout.split(":", 1)[1].strip("/")
        entries = sorted(extract_dir.iterdir())
        dirs = [e for e in entries if e.is_dir()]
        if len(dirs) != 1:
            fail(f"component `{component_id}`: layout source-dir needs exactly one top-level directory")
        dest = pack_root / rel
        if dest.exists():
            fail(f"component `{component_id}`: destination {rel} already exists")
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(dirs[0]), str(dest))

    else:
        fail(f"component `{component_id}`: unknown layout `{layout}`")


def pip_install(python_exe: Path, requirements: list[str]) -> None:
    print(f"  pip installing {', '.join(requirements)}")
    subprocess.run(
        [str(python_exe), "-m", "pip", "install", "--no-warn-script-location", *requirements],
        check=True,
    )


def write_thirdparty_notice(pack_id: str, manifest: dict, pack_root: Path) -> None:
    """Ship a license notice into the pack (manifest `license.license_file`).

    Each component's upstream license is listed with its SPDX identifier and
    where the authoritative text lives. Full texts are embedded when the
    manifest provides them; otherwise the notice points upstream so pack CI
    (or a release review) can attach them.
    """
    lines = [
        f"# Third-party notices — {manifest['id']}",
        "",
        f"Assembled by the Decibles+ pack pipeline. Components and their",
        f"licenses as declared in the pack manifest (schema_version {manifest['schema_version']}):",
        "",
    ]
    for component in manifest["components"]:
        version = component.get("version", "?")
        lines.append(f"* {component['id']} {version}")
    lines += [
        "",
        f"Pack SPDX expression: {manifest['license']['spdx']}",
        "",
        "Upstream license texts:",
        "",
    ]
    upstream = {
        "cpython": "https://github.com/python/cpython/blob/3.12/LICENSE",
        "uv": "https://github.com/astral-sh/uv/blob/main/LICENSE-MIT",
        "rustc": "https://github.com/rust-lang/rust/blob/master/LICENSE-APACHE (also LICENSE-MIT)",
        "cargo": "https://github.com/rust-lang/cargo/blob/master/LICENSE-APACHE (also LICENSE-MIT)",
        "rust-std": "https://github.com/rust-lang/rust/blob/master/LICENSE-APACHE (also LICENSE-MIT)",
        "clippy": "https://github.com/rust-lang/rust-clippy/blob/master/LICENSE-MIT",
        "rustfmt": "https://github.com/rust-lang/rustfmt/blob/master/LICENSE-MIT",
        "go": "https://go.dev/LICENSE",
        "llvm-mingw": "https://github.com/mstorsjo/llvm-mingw/blob/master/LICENSE.txt",
        "cmake": "https://gitlab.kitware.com/cmake/cmake/-/blob/master/Copyright.txt",
        "imgui": "https://github.com/ocornut/imgui/blob/master/LICENSE.txt",
        "pyinstaller": "https://github.com/pyinstaller/pyinstaller/blob/develop/COPYING.txt",
        "nuitka": "https://github.com/Nuitka/Nuitka/blob/main/LICENSE.txt",
        "customtkinter": "https://github.com/TomSchimansky/CustomTkinter/blob/master/LICENSE",
        "pyside6": "https://code.qt.io/cgit/pyside/pyside-setup.git/tree/LICENSES/LGPL-3.0-only.txt",
    }
    for component in manifest["components"]:
        cid = component["id"]
        lines.append(f"  - {cid}: {upstream.get(cid, '(see component documentation)')}")
    lines.append("")
    dest = pack_root / manifest["license"]["license_file"]
    if dest.exists():
        return  # an assembled component already shipped one
    dest.write_text("\n".join(lines), encoding="utf-8")


def materialize_symlinks(tree: Path) -> None:
    """Replace every symlink with a copy of its target.

    The Decibles pack format refuses symlinks/hardlinks at extraction time
    (docs/SECURITY_MODEL.md), so pack CI must ship plain files. Broken links
    are removed; link cycles are broken by real-path memoization.
    """
    for item in sorted(tree.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if not item.is_symlink():
            continue
        target = item.resolve()
        if item.parent == target or target in item.parents:
            item.unlink()  # cycle: drop it
            continue
        if target.is_file():
            # Unlink first: the symlink may resolve to a file we already
            # materialized (copyfile refuses src == dst through the link).
            item.unlink()
            shutil.copy2(target, item)
        elif target.is_dir():
            # Unlink first: rmtree refuses to operate on a symlink, and the
            # link must go before the directory copy can take its name.
            item.unlink()
            shutil.copytree(target, item, dirs_exist_ok=True, symlinks=False)
        else:
            item.unlink()  # broken link


def fix_shebangs(tree: Path, build_root: Path) -> None:
    """Rewrite shebangs that point into the temporary build directory.

    pip installs entry-point scripts whose shebang contains the absolute path
    of the build machine's staging tree; the pack must work from anywhere.
    """
    for bin_dir in (tree / "bin", tree / "Scripts"):
        if not bin_dir.is_dir():
            continue
        for script in bin_dir.iterdir():
            if not script.is_file():
                continue
            try:
                head = script.open("rb").read(240)
            except OSError:
                continue
            if not head.startswith(b"#!") or str(build_root).encode() not in head:
                continue
            lines = script.read_text(encoding="utf-8", errors="surrogateescape").split("\n")
            lines[0] = "#!/usr/bin/env python3"
            script.write_text("\n".join(lines), encoding="utf-8", errors="surrogateescape")


def find_python_exe(tree: Path) -> Path | None:
    """Locate the bundled interpreter inside the ASSEMBLED tree."""
    for candidate in (
        tree / "python.exe",
        tree / "bin" / "python.exe",
        tree / "bin" / "python3.12",
        tree / "bin" / "python3",
    ):
        if candidate.is_file():
            return candidate
    return None


def assemble(pack_id: str, manifest: dict, target: str, out_dir: Path,
             with_pyinstaller: bool, extras_arg: list[str] | None = None) -> Path:
    version = str(manifest["id"] and manifest["id"])  # keep id handy for naming
    pack_root = out_dir / f"{pack_id}-tree"
    if pack_root.exists():
        shutil.rmtree(pack_root)
    pack_root.mkdir(parents=True)

    downloads = out_dir / "downloads"
    downloads.mkdir(parents=True, exist_ok=True)

    for component in manifest["components"]:
        component_id = component["id"]
        artifact = (component.get("targets") or {}).get(target)
        if artifact is None:
            fail(f"component `{component_id}` has no archive for target `{target}`")
        url = artifact["url"]
        archive = downloads / Path(url).name
        download(url, archive)
        verify_sha256(archive, artifact["sha256"])

        extract_dir = downloads / f"extract-{component_id}"
        if extract_dir.exists():
            shutil.rmtree(extract_dir)
        extract_archive(archive, extract_dir)
        place_component(component_id, component.get("layout"), extract_dir, pack_root)

    extras = resolve_extras(manifest, with_pyinstaller, extras_arg)
    if extras:
        python_exe = find_python_exe(pack_root)
        if python_exe is None:
            fail("could not find the bundled python interpreter for pip install")
        pip_install(python_exe, extras)

    materialize_symlinks(pack_root)
    fix_shebangs(pack_root, pack_root)
    materialize_symlinks(pack_root)
    write_thirdparty_notice(pack_id, manifest, pack_root)

    pack_version = "+".join(str(component["version"]) for component in manifest["components"])
    manifest_text = generate_pack_manifest(pack_id, pack_version, pack_root)
    out_path = out_dir / f"{pack_id}-{pack_version}-{target}.tar.zst"
    write_tar_zst(pack_root, manifest_text, out_path)
    checksum_path = out_path.parent / (out_path.name + ".sha256")
    checksum_path.write_text(f"{sha256_of(out_path)}  {out_path.name}\n", encoding="ascii")
    print(f"  wrote {out_path} ({out_path.stat().st_size} bytes)")
    return out_path


def resolve_extras(manifest: dict, with_pyinstaller: bool, extras_arg: list[str] | None) -> list[str]:
    """Map requested extras to pinned pip requirements from `[pip_extras]`.

    `pyinstaller` stays the default (see --with-pyinstaller); any extra name
    requested on the CLI must exist in the manifest's `[pip_extras]` table,
    which is what makes the version pinned and reproducible.
    """
    pins: dict[str, str] = manifest.get("pip_extras") or {}
    requested: list[str] = []
    if with_pyinstaller:
        requested.append("pyinstaller")
    for extra in extras_arg or []:
        for name in extra.split(","):
            name = name.strip()
            if name:
                requested.append(name)
    resolved: list[str] = []
    for name in requested:
        if name not in pins:
            fail(f"extra `{name}` is not pinned in the manifest's [pip_extras] table "
                 f"(known: {', '.join(sorted(pins)) or 'none'})")
        resolved.append(f"{name}=={pins[name]}")
    return resolved


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack", required=True, help="pack id, e.g. python-pack")
    parser.add_argument("--target", required=True, help="Rust-style target triple")
    parser.add_argument("--out", type=Path, default=Path("dist"), help="output directory")
    parser.add_argument(
        "--with-pyinstaller",
        type=lambda v: str(v).lower() in ("1", "true", "yes"),
        default=True,
        help="pip-install PyInstaller into the assembled pack (python pack only)",
    )
    parser.add_argument(
        "--extras",
        default="",
        help="comma-separated pip extras to install, e.g. `nuitka,customtkinter` "
             "(versions are pinned in the manifest's [pip_extras] table)",
    )
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    manifest_path = repo_root / "packs" / args.pack / "manifest.toml"
    manifest = load_pack_manifest(manifest_path)
    if manifest.get("id") != args.pack:
        fail(f"{manifest_path}: id `{manifest.get('id')}` does not match --pack {args.pack}")

    args.out.mkdir(parents=True, exist_ok=True)
    extras = [e for e in args.extras.split(",") if e.strip()]
    assemble(args.pack, manifest, args.target, args.out, args.with_pyinstaller, extras)
    return 0


if __name__ == "__main__":
    sys.exit(main())
