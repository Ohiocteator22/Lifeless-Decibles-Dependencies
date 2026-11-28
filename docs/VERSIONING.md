# Versioning

## Scheme

`MAJOR.MINOR.PATCH[-dev]`, CalVer-flavored by milestone until 1.0:

* **Workspace version** lives in the root `Cargo.toml`
  (`[workspace.package].version`); every crate inherits it
  (`version.workspace = true`). One version for the whole platform —
  crates move together.
* Until the first public release versions carry a `-dev` suffix
  (`0.7.0-dev`). Iterations are milestones, not semver releases:
  * `0.1.0` — Phase 1: core IDE + platform libraries (open scaffold)
  * `0.2.0` — Phase 2: Decibles+ package system
  * `0.3.0` — Phase 3: toolchain-backed builds
  * `0.4.0` — Phase 4: initial toolchain lineup (python/go/cpp recipes + templates)
  * `0.5.0` — Phase 5: CI/CD & distribution (retry/resume, registry sync)
  * `0.6.0` — Phase 6: cross-platform (WSL bridge, doctor, support matrix)
  * `0.7.0` — Phase 7: hardening & release (concurrency locks, release gate, docs)
* After 1.0: standard semver. Breaking the SDK crate APIs = minor bump
  pre-1.0, major bump after.

## Compatibility rules

* **`decibles.toml` (project manifest)**: additive evolution. Unknown
  keys are rejected with actionable errors today (fail-fast), but any
  *removal* or *meaning change* of a key requires a version note here.
* **Pack archive format**: `decibles-manifest.toml` `schema_version = 1`
  (docs/MANIFEST_SPEC.md). Extractors accept exactly the schema versions
  they know; a new schema version ships before packs start using it.
* **`registry.toml`**: `schema_version = 1`; validators exist on both
  sides (Rust parser and Dependencies-repo CI) and must be updated
  together.
* **`~/.decibles/` layout**: directories are additive; `DECIBLES_HOME`
  always wins over the default.
* **Install records** (`.decibles-install.json`): additive fields only;
  unknown fields are preserved on rewrite.

## Release process (summary; details in MAINTENANCE.md)

1. Bump `[workspace.package].version` (drop `-dev`), update CHANGELOG.
2. `cargo test --all` + `cargo clippy -D warnings` + `cargo deny check`.
3. Tag `vX.Y.Z` → `release.yml` runs the hardening gate, bundles all
   three platforms, and attaches them to a draft GitHub release.
4. Pack releases are independent: pack CI tags are `packs-*`; the pack
   version string is the component-version concatenation recorded in the
   registry.
