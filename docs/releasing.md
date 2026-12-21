# Releasing

`openui-gpui`, `openui-gpui-lang`, and `openui-gpui-charts` share one version in lockstep under one `vX.Y.Z` tag. Nothing runs on PRs; checks and publishing happen in `.github/workflows/release.yml` when a release is triggered.

## Automatic release on merge

Add a label to a PR before merging it to `main`:

| Label | Effect on merge |
|---|---|
| *(none)* or `release:skip` | No release. The PR's `## Changelog` lines wait for the next release. |
| `release:patch` | Bumps `X.Y.Z` → `X.Y.(Z+1)`. |
| `release:minor` | Bumps `X.Y.Z` → `X.(Y+1).0`. |
| `release:major` | Bumps `X.Y.Z` → `(X+1).0.0`. |

When multiple PRs have merged since the last release, the highest label in the range wins (`major` > `minor` > `patch`).

## What the workflow does

1. Resolves the merged PR for the pushed commit via `merge_commit_sha`. Direct pushes, unlabelled PRs, and `release:skip` PRs exit without installing Rust or running checks.
2. Installs the Linux GPUI system libraries and runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.
3. Collects every merged PR since the last `release: v*` commit or `vX.Y.Z` tag and computes the next version.
4. Updates `version` in `Cargo.toml`, `openui-gpui-lang/Cargo.toml`, `openui-gpui-charts/Cargo.toml`, the root `openui-gpui-lang` and `openui-gpui-charts` dependency requirements, and `Cargo.lock` (`scripts/release.py bump`).
5. Groups each PR's `## Changelog` bullets (`Added:`, `Changed:`, `Fixed:`, `Removed:`) into `CHANGELOG.md` under `## [X.Y.Z] - YYYY-MM-DD`, appending `(#N)` and dropping `None.` lines (`scripts/release.py changelog`).
6. Commits `release: vX.Y.Z` (with `Release-Trigger: <sha>` in the body), pushes `main`, and pushes annotated tag `vX.Y.Z`.
7. Exchanges a GitHub OIDC token for a short-lived crates.io token via `rust-lang/crates-io-auth-action@v1` and publishes `openui-gpui-lang`, then `openui-gpui-charts`, then `openui-gpui`.
8. Creates the GitHub Release `vX.Y.Z` with the same notes from `CHANGELOG.md`.

## One-time crates.io trusted-publisher setup

Configure Trusted Publishing on crates.io for **all three** crates so the workflow can publish without a stored API token:

- [`openui-gpui-lang` settings](https://crates.io/crates/openui-gpui-lang/settings) → **Trusted Publishing** → **Add**
- [`openui-gpui-charts` settings](https://crates.io/crates/openui-gpui-charts/settings) → **Trusted Publishing** → **Add**
- [`openui-gpui` settings](https://crates.io/crates/openui-gpui/settings) → **Trusted Publishing** → **Add**

Enter the same values on all three crates:

| Field | Value |
|---|---|
| Publisher | GitHub Actions |
| Repository owner | `haowjy` |
| Repository name | `openui-gpui` |
| Workflow filename | `release.yml` |
| Environment name | *(leave blank)* |

## Manual release and dry run

Run **Actions → Release → Run workflow** (or `gh workflow run release.yml`):

- `bump`: `patch`, `minor`, or `major`.
- `dry_run`: when checked, runs all checks, bumps the Cargo files locally, and prints the next version, Cargo diff, and rendered changelog notes to the job log and summary without committing, pushing, tagging, or publishing.

```sh
gh workflow run release.yml -f bump=patch -f dry_run=true
gh workflow run release.yml -f bump=patch -f dry_run=false
```

## Rerunning a failed release

Re-run the failed workflow run in GitHub Actions (or `gh run rerun <run-id>`). Every side effect is idempotent:

- If `release: vX.Y.Z` already landed on `main` for the trigger commit, the workflow skips checks and version bumping, ensures tag `vX.Y.Z` exists on that commit, and checks out the tag.
- If `openui-gpui-lang`, `openui-gpui-charts`, or `openui-gpui` is already on crates.io at `X.Y.Z`, that crate is skipped.
- If the GitHub Release `vX.Y.Z` already exists, its notes are updated in place.
