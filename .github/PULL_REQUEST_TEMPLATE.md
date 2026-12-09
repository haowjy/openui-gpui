<!-- Describe the PR's final state, not how it got there. A reader should learn,
     in this order: what changes for someone using the crate, why, what it
     looks like rendered, what it costs and risks, and how we know it works.

     Write for a reader who knows nothing about this area. Explain each term in
     a few words the first time it appears, and link what you refer to
     (issues, PRs, code, snapshots, OpenUI docs) instead of assuming the
     reader remembers it. Say each thing once, in the section that owns it.

     Keep every ## section. When one doesn't apply, keep the heading and write
     "None." with the reason. Add ### subheadings freely. -->

## Changelog

<!-- One line per change a crate user will notice: an app embedding
     OpenUiView, a model's reply that now renders differently, or someone
     running the examples. Write it in their terms. Start each line with
     Added:, Changed:, Fixed: or Removed:, at most 300 characters. A refactor,
     test, documentation or tooling change nobody can notice says "None." and
     why. These lines become the release notes; the PR's release:* label
     (release:patch, release:minor, release:major) decides whether merging
     cuts a release (no label or release:skip waits for the next one). -->

- Fixed: <what renders or behaves correctly now that was broken before>

## Why

<!-- The problem or opportunity and who it hurts or helps, with before-state
     evidence when it exists: a snapshot of the current render, the fixture or
     reply that breaks, failing output, timings. Say which OpenUI behavior this
     matches when it closes a gap with the React renderer (`@openuidev/react-ui`)
     or the language spec. Then what must be true after merge, and the
     long-term direction when this PR is one step of it. Link the issues it
     fixes ("Fixes #N"). -->

## Examples

<!-- Walk through each behavior change as a crate user meets it, one ###
     block per change, in Changelog order. Each block gives:
     - Setup: main or this branch, and what to run: `cargo run --example demo`
       with a fixture, `cargo run --example chat` with a provider, or
       `cargo run -p snapshot -- <fixture>`.
     - Steps: numbered.
     - Snapshots or a recording beside the steps: Before and After for a fix
       or a changed render, After only for a new capability. Take them
       headless (`cargo run -p snapshot`, or Xvfb for the examples), never
       with a window on someone's desktop. Upload them with
       `gh pr edit --attach <file>`; don't commit them to the repo.
     - Expect: what main does and what this branch does.
     A parser or runtime change still shows a reply that exercises it, as a
     snapshot or as `ActionEvent`s / parse problems from the demo's inspector.
     When renderer files changed but nothing looks different, write "No
     visual change" and say why. When a change has no manual path, say so and
     give the test command plus the edit that makes it fail. -->

### <behavior change>

1. Setup: ...
2. ...
3. Expect: main ... This branch ...

## Benchmarks

<!-- Required when the PR touches how `openui-gpui-lang/` parses, lowers or
     evaluates, or the per-chunk path in `src/view.rs` / `src/render.rs`
     (AGENTS.md). Run `cargo run -p openui-gpui-lang --release --example bench` on
     main and on this branch on the same machine. State the machine and
     method once above the table (the bench warms up 5 streams and reports
     the median of 7), and give a range when runs vary. A path that got
     slower doesn't block the merge, but say below the table why the cost is
     worth it. Write "None." with why performance is unaffected when nothing
     on such a path changed. -->

<machine · `cargo run -p openui-gpui-lang --release --example bench` · median of 7>

| Fixture | Before (ms) | After (ms) | Change |
|---|---:|---:|---:|
| agent-control | <N> | <N> | <±N%> |
| example-form | <N> | <N> | <±N%> |
| sales-review | <N> | <N> | <±N%> |
| dashboard | <N> | <N> | <±N%> |

## Design decisions

<!-- The decisions that shaped the change, each aimed at an underlying problem
     rather than its symptom. For each: what was wrong, what this PR decides,
     and what it rules out. Give the reason, not who said it.
     Write "None." when the change involves no design choice. -->

1. **<decision>.** <the problem>. <what this PR decides>. Ruled out: <alternative and why>.

## Changes

<!-- Every part of the PR: each change a reviewer could ask "why is this here?"
     about, including fixes found along the way and anything added during
     review. A change missing from this table should not be in the diff.
     Line counts come from `git diff --numstat origin/main...HEAD`, excluding
     Cargo.lock, fixtures and images; parts sharing a file are approximate,
     the total is exact. Below the table, explain how a part works only where
     the diff alone would not make it clear: which module now owns which
     decision, what seam is new, what was merged or deleted. -->

| # | Part | Why it's here | Key paths | Source | Tests | Docs |
|---|---|---|---|---|---|---|
| 1 | <part> | <reason> | `<path>` | +N / -N | +N / -N | +N / -N |
| | **Total (N files)** | | | **+N / -N** | **+N / -N** | **+N / -N** |

## Compatibility and risk

<!-- What changes for apps already using the crate, and where a reviewer's
     time pays off most. Write "None." with the reason for an item that
     doesn't apply.
     - Public API: anything exported from `src/lib.rs` (`OpenUiView`,
       `Registry`, `RenderCx`, `Props`, `Tools`, `ActionEvent`, the prompts)
       that is added, renamed, removed or behaves differently. Say whether
       it breaks a host's build or only its behavior.
     - Rendered output: replies that render differently now, and which
       fixtures show it.
     - Dependencies: changes to the `gpui-pre` pin, gpui-component, the
       vendored `openui-gpui-lang/`, or the bundled `assets/` (library spec,
       system prompts). A prompt change changes what models write.
     - Platforms: Linux and macOS behavior, and anything that touches system
       libraries.
     - Where to look: the two or three riskiest files or behaviors. -->

- Public API:
- Rendered output:
- Dependencies:
- Platforms:
- Where to look:

## Verification

<!-- What you ran and what you saw, expected against observed.
     - Render: every change that can be seen ends with snapshots or a
       recording you looked at, attached in Examples. A PR with nothing
       visible says "Render: none" with the reason.
     - Model: when the change affects live replies (prompts, the chat example,
       streaming edge cases), name the provider and model each run used, or
       say it ran against a mock SSE server and why.
     - Tests: each test added, changed or deleted, with the risk it protects
       or why deleting it is safe.
     - Not exercised: what you didn't run, and why.
     - Gates: the commands, in one line: `cargo fmt --check`,
       `cargo clippy --all-targets`, `cargo test`, and
       `cargo test --release -- --ignored` (the one-character sweep, under
       Xvfb) after a change to how partial input is parsed or drawn. Run
       `cargo run --example coverage -- --write` when coverage changed. -->

- Render:
- Model:
- Tests:
- Not exercised:
- Gates:

## Deferred

<!-- Scope this PR leaves out, each with its tracking home: an issue for
     cross-cutting work, the nearest .context/ file for local work. Temporary
     code this PR ships names the trigger that removes it. Write "None." if
     nothing is. -->

- [ ] <deferred work>: <tracking home>

## References

<!-- Related PRs and issues and how they relate, upstream OpenUI or
     wenod/openui-lang changes this follows, the AGENTS.md, .context/ or
     README sections it updated (or why none needed it), what someone does
     right after merge, and every agent whose work it carries, with the model
     it ran on. -->

- Related:
- Docs updated:
- After merge:

| Agent | Model | Role |
|---|---|---|
| <agent> | <model> | <what it did, and what it reviewed or verified> |
