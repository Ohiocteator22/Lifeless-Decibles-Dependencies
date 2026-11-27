# Upstream sources — current pins

Recorded 2026-11-18. CI re-verifies every hash on every build; a hash drift
upstream fails the pack build (docs/SECURITY_MODEL.md — you are the supply
chain for every user of the pack).

## python-pack (packs/python-pack/manifest.toml)

### cpython 3.12.16+20261110

Source: python-build-standalone release `20261110`
(<https://github.com/astral-sh/python-build-standalone>), `install_only_stripped`
variants. Redistributable under PSF-2.0; relocatable; includes bundled pip.

| Target | sha256 | Size (bytes) |
| --- | --- | --- |
| x86_64-pc-windows-msvc | `355ee61b8207b91574491b1c6dc9b0ebb4408fc56bfafe498f3ef439314b52dc` | 22,365,213 |
| x86_64-unknown-linux-gnu | `6a9e62dad033790aef722dbd370e0ce76ce17b73627ba3ae679f537049350b39` | 34,709,145 |
| aarch64-apple-darwin | `2f11b8aa3726bdbd87dd9eb76568412faddf4f47e26913fa45d6a2e424972acd` | 25,237,581 |

Hashes computed locally from the downloaded archives (no sidecars published
for this release); `build-packs.yml` re-verifies them on every build.

### uv 0.13.9

Source: <https://github.com/astral-sh/uv/releases/tag/0.13.9>. License:
MIT OR Apache-2.0 (MIT recorded in the manifest). Hashes are taken from the
upstream `.sha256` sidecars and re-verified by CI.

| Target | sha256 | Size (bytes) |
| --- | --- | --- |
| x86_64-pc-windows-msvc | `edd61f7f5728a56cc62455386661860bdfc7bab65872f39b0c25bdcc1d8e1beb` | 15,567,875 |
| x86_64-unknown-linux-gnu | `a7fbaff2b9a271d85c1bdb540941090fd1ce011797b4abeb48e4dcd39c2471d5` | 17,068,176 |
| aarch64-apple-darwin | `5aeca67f2283f75235de40d0bd9c0a5bbc5fce23b6d48b3bf9fa1b2db08382ca` | 14,554,974 |

### PyInstaller 6.11.1 (pip-installed at pack build time)

Not an archived component. Pinned by `build_pack.py` (`pyinstaller==6.11.1`)
and installed with the bundled interpreter so it always matches. License:
GPL-2.0-or-later with the PyInstaller bootloader exception — the pack ships
the tool; user projects create the outputs.

## Verification record (2026-11-18, updated)

`python-pack` for `x86_64-unknown-linux-gnu` was assembled locally with
`tools/build_pack.py`: CPython + uv + PyInstaller → zero link entries,
archive verified 1:1 against its generated `decibles-manifest.toml`, and the
produced pack was then installed through the Lifeless-Decibles v0.2.0
installer CLI — the bundled interpreter, PyInstaller and uv/uvx all executed
from the installed pack (this validated the uv archive-layout handling and
tar permission-mode preservation).
