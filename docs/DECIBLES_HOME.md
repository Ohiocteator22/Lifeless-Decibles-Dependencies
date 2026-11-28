# The `~/.decibles/` home directory

Status: draft v1 · Implemented by `decibles-core::paths`.

## Layout

```text
~/.decibles/                     (override with $DECIBLES_HOME)
├── config.toml                  user configuration (schema: decibles-core::config)
├── logs/
│   └── decibles.log.YYYY-MM-DD  daily-rolling tracing logs
├── tmp/
│   └── extract-<uuid>/          staging dirs for transactional operations
├── store/                       content-addressed component store
│   ├── objects/<xx>/<sha256>/
│   │   ├── tree.json            per-file hash listing
│   │   └── files/…              actual content
│   └── refs/<sha256>.json       {"refcount": N}
├── packs/                       installed toolchain packs (manifest-driven)
│   └── python-pack/3.12.x/…     hardlinked from store
└── cache/                       download cache (resumable, verified)
```

## Rules

1. **Everything is relocatable.** `DECIBLES_HOME` moves the whole tree; the
   Windows location is `%USERPROFILE%\.decibles` unless overridden.
2. **`tmp/` is disposable.** Anything left there after a crash is garbage and
   may be removed at startup (recovery for incomplete installs).
3. **The store is content-addressed.** Two components with identical content
   are stored once; packs link from the store (hardlinks within one volume,
   copy fallback documented in `decibles-store`).
4. **The store lives on one volume.** Hardlinks cannot cross filesystems; the
   store and packs must share a volume for deduplication to work.
5. **Nothing here is hand-edited.** The UI owns `config.toml`; the package
   system owns everything else. Diagnostics may be *read* freely — the
   diagnostics exporter bundles logs + config (redacted) for bug reports.
6. **Uninstallation is refcount-driven.** Removing a pack decrements
   reference counts; content at zero references is collected.

## Per-project data

Projects carry their own state inside the project directory (portable,
version-controllable):

```text
my-project/
├── decibles.toml                project manifest (decibles-project)
└── .decibles/
    └── build-history.jsonl      one JSON line per build
```
