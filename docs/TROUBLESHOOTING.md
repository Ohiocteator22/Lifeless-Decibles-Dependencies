# Troubleshooting

Concrete symptoms → causes → fixes. Anything not here: run
`decibles doctor --json` and attach it to your issue.

## Installs

**`install failed: downloaded archive hash … does not match …`**
The registry's checksum or the mirror's copy is wrong. Re-sync the
registry (`decibles registry add …`); if it persists, the published
archive changed — check the release's `.sha256` sidecar.

**`another operation on PACK VERSION is in progress`**
A concurrent install/uninstall holds the per-pack lock (or a crashed
process left a stale lock; locks older than 10 minutes are stolen
automatically). Wait a moment and retry.

**`pack directory … already exists without an install record`**
A previous install crashed before writing its record. Delete the empty
directory and reinstall. Nothing half-installed is ever linked into the
store, so this is safe.

**Download keeps restarting on flaky Wi-Fi.**
Downloads retry (3×) and resume partial files; if a server ignores
`Range`, the restart is expected but retries still apply. The temp file
`~/.decibles/tmp/decibles-dl-<hash>.tar.zst` resumes across reruns of
the same command.

**Low disk space during install.**
Installs are transactional: extraction lands in `~/.decibles/tmp` and
the store commit is atomic, so a failed install leaves no pack behind.
Free space (or point `DECIBLES_HOME` at a bigger volume) and retry — the
download resumes where it stopped.

## Toolchains & builds

**`toolchain `X` is not installed (installed packs: …)`**
The project's `decibles.toml` pins a pack that is not installed. Install
it (Toolchain browser or `decibles install`) or clear the pin with
Build → Set Toolchain → *inherit system PATH*.

**Builds pick the wrong python/clang/go.**
The build runner resolves programs against the **scoped** `PATH`, not
the parent's — if a wrong tool is picked, the project has no toolchain
set and the system PATH won the lookup. Set a toolchain.

**PyInstaller fails on Windows with a linker/compiler error.**
Onedir/onefile builds do not need a compiler; Nuitka does. Install the
C++ pack (llvm-mingw) and point Nuitka at it, or use PyInstaller.

**Fyne (Go) won't build on Windows.**
Fyne needs CGO. Set `CC` to the C++ pack's clang
(`…\cpp-pack\<ver>\bin\clang.exe`) or use the pure-Go Ebitengine path.

**Linux: shared library not found inside a pack.**
Packs prepend `lib/` via `LD_LIBRARY_PATH`. If a binary was built with a
hard `rpath`, rebuild with `-Wl,-rpath,$ORIGIN/../lib` — the scoped env
still applies for our own invocations.

**macOS: DYLD_LIBRARY_PATH seems ignored.**
SIP strips DYLD_* for protected/system binaries. Packs ship plain files
and rely on `DYLD_FALLBACK_LIBRARY_PATH`; for shipped executables prefer
install-name `@rpath` / `@executable_path`.

## Windows specifics

**Linux builds from a Windows host.**
`decibles-runtime::wsl` bridges into WSL2: install WSL2
(`wsl --install`), then `decibles doctor` reports
`wsl: available (<distro>)`. Project paths on `C:\` translate to
`/mnt/c/...` automatically; env vars listed in
`decibles_runtime::wsl::FORWARDED_VARS` propagate via `WSLENV`.

**Terminal shows garbled output.**
The PTY uses ConPTY on Windows; very old Windows builds (pre-10) are not
supported.

## Registry

**`registry sync failed: registry failed validation: …`**
The index at that URL is not a valid `registry.toml` (schema_version 1).
If you run your own registry, validate it first with
`python tools/validate_manifests.py` in the Dependencies repo.

**Signature errors.**
Signatures are minisign; the trusted key must match the registry
publisher's. Signature and key are provided together
(`decibles registry add NAME URL --signature sig.minisig --key key.pub`).

## Logs

Everything lands in `~/.decibles/logs/decibles.log.<date>` (daily
rolling) — the last 200 lines usually contain the root cause for any of
the above.
