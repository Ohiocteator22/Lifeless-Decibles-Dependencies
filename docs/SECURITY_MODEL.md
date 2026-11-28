# Security model

Status: draft v1 · Owner: every crate that moves bytes or spawns processes

## 1. Threat model

Decibles is a supply chain. A user pressing "Install" trusts three parties:
Decibles (the client), the pack publisher (CI in the Dependencies repo), and
every upstream project a pack repackages (CPython, MinGW, CMake, …). The
model treats **archives from the network as hostile input** and **child
processes as the only execution boundary**.

Primary adversaries and the property that stops them:

| Adversary | Attack | Property |
| --- | --- | --- |
| Malicious pack / MITM | path traversal ("tar-slip") writes outside the pack dir | two-sided manifest matching + path validation |
| Malicious pack | symlink/hardlink escapes (RUSTSEC-2026-0067, RUSTSEC-2026-0113) | links are refused entirely |
| Malicious pack | decompression bomb fills the disk | `total_bytes` budget enforced while streaming |
| Malicious pack | undeclared payload hidden behind a valid checksum | every file hash-checked against the manifest |
| Compromised upstream | tampered CPython/MinGW tarball | upstream SHA-256 pinned in pack manifests, CI fails on drift |
| Compromised registry | forged checksums in `registry.toml` | registry signatures (Phase 2, ed25519/minisign) |
| Hostile project opened in IDE | build command exfiltrates files | builds run in a scoped env; Decibles never injects user-level credentials |

## 2. Defense in depth for pack installation

1. **Registry signature** (Phase 2): the registry document is signed with an
   ed25519 key; the public key ships in the binary and in the docs. Key
   rotation uses a cross-signed transition file.
2. **Archive checksum**: the downloaded `.tar.zst` must match the checksum
   recorded in the signed registry for that pack release.
3. **Manifest-driven extraction**: the archive's first entry declares every
   allowed file with size and SHA-256; extraction enforces a 1:1 match
   (no undeclared entries, no missing entries, no size or hash drift).
4. **Format restrictions**: regular files and directories only — no symlinks,
   hardlinks, device nodes, FIFOs (see RUSTSEC-2026-0067 /
   RUSTSEC-2026-0113 / RUSTSEC-2026-0328 for why this class keeps recurring
   in 2026-era tar extractors).
5. **Transactional writes**: everything lands in `~/.decibles/tmp/` staging
   and is moved into place only after full verification; failed installs
   leave nothing behind.
6. **Budgets**: declared total byte size and file count caps, enforced while
   streaming, not after.

## 3. Environment isolation

* The parent process never mutates its own environment or the user's global
  PATH (permanent PATH modification is explicitly forbidden by the roadmap).
* Child processes receive a `ScopedEnv`: toolchain dirs prepended to `PATH`,
  platform library-path variables (Linux `LD_LIBRARY_PATH`, macOS
  `DYLD_FALLBACK_LIBRARY_PATH`), nothing inherited implicitly in
  `from_clean()` mode.
* Builds are plain child processes; there is no daemon, no elevated helper,
  no privileged installer component.

## 4. Cryptographic posture

* Hashes: SHA-256 (`sha2` crate) everywhere; lowercase hex canonical form.
* Signatures: ed25519 via minisign-style detached signatures (Phase 2).
* No homegrown crypto. Key management decisions are recorded in this file
  when Phase 2 lands; the private signing key lives only in CI secrets.

## 5. Reporting vulnerabilities

See [SECURITY.md](../SECURITY.md). Please use GitHub private security
advisories for anything that looks exploitable; pack-manifest validation bugs
are security bugs.

## 6. Verification workflow for this repo

* `cargo test --workspace` includes the hostile-archive test corpus
  (traversal, absolute paths, symlinks, hash drift, undeclared entries,
  oversized packs) — extraction changes must extend the corpus.
* `cargo deny check` (config in `deny.toml`) audits dependencies against
  RustSec advisories; wire it into CI before the first public release.
