# Security Policy

## Reporting a vulnerability

Please use **GitHub private security advisories** on this repository
(Security → Advisories → New draft advisory). Do not open public issues for
exploitable bugs.

What counts as security-sensitive here:

* anything that lets a pack archive escape its target directory
  (path traversal, symlink/hardlink tricks, resource exhaustion),
* anything that makes Decibles mutate the user's global environment,
* anything that executes code before an explicit user action,
* signature/checksum verification bypasses once Phase 2 lands.

## Response targets

* Acknowledgement: within 7 days.
* Triage and severity assignment: within 14 days.
* Fix or mitigation: within 30 days for high severity.

## Supported versions

Security fixes land on the latest release series only (pre-1.0: `main` plus
the newest tagged release).

## Scope notes

Decibles executes build commands defined in project files (`decibles.toml`)
and shell commands typed by the user in the terminal. Running a build is an
explicit user action; the IDE does not sandbox builds. Supply-chain
protections target **toolchain installation**, not project build execution.
