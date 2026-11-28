# Maintenance procedures

How the project runs day-to-day: triage, dependency hygiene, pack
releases, incident handling.

## Issue tracking

* Labels: `phase-N` (roadmap phase), `area:installer|runtime|ui|packs`,
  `platform:windows|linux|macos`, `good first issue`.
* Every bug report should include `decibles doctor --json` output and
  the last ~200 lines of `~/.decibles/logs/`.
* Security issues go to the maintainer privately first (open-core repo,
  same rules as SECURITY_MODEL.md); a fix ships before disclosure.

## Triage flow

1. Reproduce from the report (CLI reproductions preferred — `decibles
   run/doctor/install` cover most surfaces headlessly).
2. Label + milestone (`phase-N`), or close with the troubleshooting link.
3. Regressions get a test in the same PR as the fix — the installer's
   hostile-archive corpus and hardening tests are the template.

## Dependency hygiene

* `cargo deny check advisories` must stay green; `cargo audit` runs in
  the release hardening gate.
* Dependency additions need: a reason written into the PR, a license in
  `deny.toml`'s allowlist, and no new process-network surface without a
  `CancelFlag`.
* Upstream pins (toolchain packs) are updated by editing the
  `packs/<id>/manifest.toml` URLs+SHA-256 in the Dependencies repo —
  never by hand-editing a published registry block; `gen_registry.py`
  regenerates those from built artifacts.

## Pack release procedure

1. Bump the component version(s) in `packs/<id>/manifest.toml` with real
   checksums (download the upstream release, hash it).
2. `python tools/validate_manifests.py --root .`
3. Dispatch `build-packs.yml` with `pack=<id>`, `target=all`,
   `publish=true`, `release_tag=packs-<date>` (draft release).
4. Verify the draft: archive checksums match sidecars, spot-install one
   target with `decibles install <url>`, run its binary (`decibles env
   --toolchain <id>` + a smoke command).
5. Publish the release; `registry.toml` in the repo (generated) now
   lists the releases.

## Incident handling (bad pack / compromised upstream)

1. Flip the pack's registry entry to `status = "planned"` (installers
   show it but refuse installs) and re-sync clients' registries.
2. If content already shipped: rotate the release (new archive, new
   checksum), and note the compromised version range in the registry
   entry description — the installer's checksum layer blocks old copies
   only when the registry checksum changes.
3. Post-mortem goes into the repo (`docs/incidents/`), including which
   verification layer caught it (or why it was missed).

## Logs and support surfaces

* Client-side: `~/.decibles/logs/decibles.log.<date>` (rolling daily),
  `decibles doctor --json`, `decibles packs`, build history
  `.decibles/build-history.jsonl` in each project.
* Pack CI: workflow artifacts keep 7 days; releases are permanent.
* The nightly CI (`build-ide.yml`) is the health signal — a red matrix
  cell blocks the release gate, which requires green tests on all three
  platforms.

## Repo layout (Lifeless-Decibles)

```text
crates/decibles-*    platform libraries (Apache-2.0)
crates/decibles-app  the IDE binary + CLI (FSL-1.1-MIT)
docs/                architecture, specs, support matrix, SDK
.github/workflows/   ci.yml, build-ide.yml, release.yml
scripts/dist/        bundle.sh / bundle.ps1 (used by release.yml)
```

## Repo layout (Lifeless-Decibles-Dependencies)

```text
packs/<id>/manifest.toml   pinned upstream recipes
registry.toml              GENERATED index (gen_registry.py) — descriptions editable
tools/build_pack.py        pack assembler (layouts, pip extras, notices)
tools/validate_manifests.py schema validation (CI gate)
tools/gen_registry.py      registry regeneration from built packs
.github/workflows/         build-packs.yml, validate.yml
```
