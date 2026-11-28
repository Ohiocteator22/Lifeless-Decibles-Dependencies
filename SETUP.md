# Turning this scaffold into your repository

The scaffold ships as plain files (no `.git` directory), so you control the
first commit. To push it into an existing empty GitHub repository:

```sh
cd Lifeless-Decibles
git init -b main
git add -A
git commit -m "chore: Decibles boilerplate scaffold"
git remote add origin git@github.com:Ohiocteator22/Lifeless-Decibles.git
git push -u origin main
```

## Recommended repository settings

1. **Default branch**: `main`, protected with:
   - required status check: `CI` (from `.github/workflows/ci.yml`)
   - require branches up to date before merging
2. **Branches**: work happens on feature branches; `main` stays green.
3. **Releases**: tag `v*` triggers `.github/workflows/release.yml`, which
   builds release binaries for all three platforms and opens a draft release.

## Implementing on top of the scaffold

Each stub crate documents its design contract in the crate root doc comment
and in `docs/`. The intended order (from docs/ROADMAP.md):

1. `decibles-project` scaffolding (small, unblocks the IDE experience)
2. `decibles-editor` syntect engine (unblocks the editor panel)
3. `decibles-terminal` PTY engine (unblocks the terminal panel)
4. `decibles-runtime` runner (unblocks build output)
5. `decibles-archive` + `decibles-store` (Decibles+ package system)
6. `decibles-ui` panel wiring over the implemented crates

Keep CI green per step: every stub has a test asserting `NotImplemented`,
so replacing it flips that test to assert real behavior instead.

## The dependencies repository

Toolchain manifests, pack build workflows and CI live in the separate
`Lifeless-Decibles-Dependencies` repository. It is intentionally
decoupled: pack releases should not require IDE releases.
