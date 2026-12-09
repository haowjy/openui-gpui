#!/usr/bin/env python3
"""Release helper for openui-gpui and openui-gpui-lang.

Handles PR lookup and collection, version computation and Cargo bumps,
CHANGELOG.md rendering, and GitHub Release note extraction.
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
from collections.abc import Sequence
from pathlib import Path

SECTIONS = ("Added", "Changed", "Fixed", "Removed")
SECTION_BY_LOWER = {name.lower(): name for name in SECTIONS}
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
TAG_RE = re.compile(r"^v(\d+)\.(\d+)\.(\d+)$")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
CHANGELOG_HEADING_RE = re.compile(r"^##\s+Changelog\s*$")
TOP_HEADING_RE = re.compile(r"^#{1,2}\s+")
SUB_HEADING_RE = re.compile(r"^###\s+(.+?)\s*$")
RELEASE_HEADING_RE = re.compile(r"^##\s+\[([^\]]+)\]")
FENCE_RE = re.compile(r"^(`{3,}|~{3,})")
BACKTICKS_RE = re.compile(r"`+")
MERGE_PR_SUBJECT_RE = re.compile(r"^Merge pull request #(\d+)(?: |$)")
BULLET_PREFIX_RE = re.compile(r"^(?:[-*]\s+)?(Added|Changed|Fixed|Removed)\s*:\s*(.+)$", re.I)
NONE_LINE_RE = re.compile(r"^(?:[-*]\s+)?None(?:\.|\b)", re.I)
PLACEHOLDER_RE = re.compile(r"^<[^<>\n]+>$")
PR_SUFFIX_RE = re.compile(r"\(#\d+\)\s*$")

BUMP_RANK = {
    "release:patch": 1,
    "release:minor": 2,
    "release:major": 3,
}
RANK_TO_BUMP = {1: "patch", 2: "minor", 3: "major"}
COMMIT_CAP = 200


class ReleaseError(RuntimeError):
    """Raised when release inputs or repository state are invalid."""


def _run(cmd: Sequence[str], *, check: bool = True) -> str:
    proc = subprocess.run(cmd, text=True, capture_output=True)
    if check and proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        raise ReleaseError(f"{' '.join(cmd)} failed: {detail}")
    return proc.stdout


def _parse_iso_timestamp(value: str) -> int:
    normalized = value.replace("Z", "+00:00")
    return int(datetime.datetime.fromisoformat(normalized).timestamp())


def _resolve_prs_for_commits(shas: Sequence[str]) -> list[dict[str, object]]:
    """Return [{number, body, labels}] for merged PRs matching `shas`, in input order."""
    if not shas:
        return []

    raw = _run(
        ["git", "show", "--no-walk=unsorted", "-s", "--format=%H\t%ct\t%P\t%s", *shas, "--"]
    )
    commits: list[tuple[str, int, str]] = []
    seen_shas: set[str] = set()
    for line in raw.splitlines():
        if not line:
            continue
        sha, ts_str, parents, subject = line.split("\t", 3)
        if sha in seen_shas:
            continue
        seen_shas.add(sha)
        pr_hint = ""
        if " " in parents:
            match = MERGE_PR_SUBJECT_RE.match(subject)
            if match:
                pr_hint = f"#{match.group(1)}"
        commits.append((sha, int(ts_str), pr_hint))

    if not commits:
        return []

    wanted = {sha for sha, _, _ in commits}
    oldest = min(ts for _, ts, _ in commits)
    by_number: dict[int, dict[str, object]] = {}

    def fetch_page(page: int) -> bool:
        out = _run(
            [
                "gh",
                "api",
                "-H",
                "Accept: application/vnd.github+json",
                f"repos/{{owner}}/{{repo}}/pulls?state=closed&base=main&sort=updated&direction=desc&per_page=100&page={page}",
            ]
        )
        items = json.loads(out)
        if not isinstance(items, list):
            raise ReleaseError("unexpected response from GitHub pulls API")
        for pr in items:
            if pr.get("merged_at") is None:
                continue
            merge_sha = pr.get("merge_commit_sha")
            if merge_sha in wanted:
                by_number[int(pr["number"])] = {
                    "merge_commit_sha": merge_sha,
                    "number": int(pr["number"]),
                    "body": pr.get("body") or "",
                    "labels": [label["name"] for label in (pr.get("labels") or [])],
                }
        if len(items) < 100:
            return False
        last_updated = _parse_iso_timestamp(items[-1]["updated_at"])
        return last_updated >= oldest

    page = 1
    while fetch_page(page):
        page += 1
    # Re-read page 1 if we paged: a PR updated mid-walk shifts to page 1.
    if page > 1:
        fetch_page(1)

    by_sha: dict[str, list[dict[str, object]]] = {}
    for entry in by_number.values():
        sha = str(entry["merge_commit_sha"])
        by_sha.setdefault(sha, []).append(entry)

    resolved: list[dict[str, object]] = []
    for sha, _, pr_hint in commits:
        matches = by_sha.get(sha, [])
        if len(matches) > 1:
            nums = ", ".join(f"#{m['number']}" for m in matches)
            raise ReleaseError(f"multiple merged PRs match {sha}: {nums}")
        if len(matches) == 1:
            match = matches[0]
            resolved.append(
                {
                    "number": match["number"],
                    "body": match["body"],
                    "labels": match["labels"],
                }
            )
        elif pr_hint:
            raise ReleaseError(
                f"no merged PR targeting main matches {sha} (PR {pr_hint}); re-run the release job"
            )
    return resolved


def _semver_tags_by_commit() -> dict[str, list[str]]:
    out = _run(["git", "tag", "--list", "v*", "--format=%(objectname) %(refname:short)"])
    result: dict[str, list[str]] = {}
    for line in out.splitlines():
        if not line.strip():
            continue
        _obj, tag = line.split(" ", 1)
        if not TAG_RE.match(tag):
            continue
        commit = _run(["git", "rev-parse", f"{tag}^{{commit}}"]).strip()
        result.setdefault(commit, []).append(tag)
    return result


def _collect_commits_since_release(head: str, since: str | None) -> tuple[list[str], str | None]:
    head_sha = _run(["git", "rev-parse", "--verify", "--quiet", f"{head}^{{commit}}"]).strip()
    if since is not None:
        anchor = _run(["git", "rev-parse", "--verify", "--quiet", f"{since}^{{commit}}"]).strip()
    else:
        tags_by_commit = _semver_tags_by_commit()
        anchor = None
        log_out = _run(["git", "log", "--first-parent", "--format=%H\t%s", head_sha])
        for line in log_out.splitlines():
            if not line:
                continue
            sha, subject = line.split("\t", 1)
            if subject.startswith("release: v") or sha in tags_by_commit:
                anchor = sha
                break

    rev_range = f"{anchor}..{head_sha}" if anchor else head_sha
    commits_out = _run(
        ["git", "log", "--first-parent", "--reverse", "--format=%H\t%s", rev_range]
    )
    commits: list[str] = []
    for line in commits_out.splitlines():
        if not line:
            continue
        sha, subject = line.split("\t", 1)
        if subject.startswith("release: v"):
            continue
        commits.append(sha)

    if len(commits) > COMMIT_CAP:
        raise ReleaseError(
            f"{len(commits)} commits since {anchor or 'repository start'} exceed the "
            f"{COMMIT_CAP}-commit cap"
        )
    return commits, anchor


def _cmd_resolve_pr(args: argparse.Namespace) -> int:
    prs = _resolve_prs_for_commits([args.sha])
    print(json.dumps(prs[0] if prs else None))
    return 0


def _cmd_collect_prs(args: argparse.Namespace) -> int:
    commits, anchor = _collect_commits_since_release(args.head, args.since)
    if args.trigger_sha:
        trigger = _run(
            ["git", "rev-parse", "--verify", "--quiet", f"{args.trigger_sha}^{{commit}}"]
        ).strip()
        if trigger not in commits:
            commits.append(trigger)

    prs = _resolve_prs_for_commits(commits)
    out_path = Path(args.out)
    _write_atomic(str(out_path), json.dumps(prs, indent=2) + "\n")
    nums = ", ".join(f"#{pr['number']}" for pr in prs) or "none"
    print(
        f"collected {len(prs)} PR(s) since {anchor[:7] if anchor else 'start'} ({nums})",
        file=sys.stderr,
    )
    return 0


def _parse_semver(version: str) -> tuple[int, int, int]:
    match = SEMVER_RE.match(version)
    if not match:
        raise ReleaseError(f"invalid semver version {version!r}; expected X.Y.Z")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def _bump_semver(version: str, bump: str) -> str:
    major, minor, patch = _parse_semver(version)
    if bump == "patch":
        return f"{major}.{minor}.{patch + 1}"
    if bump == "minor":
        return f"{major}.{minor + 1}.0"
    if bump == "major":
        return f"{major + 1}.0.0"
    raise ReleaseError(f"unsupported bump {bump!r}; expected patch, minor, or major")


def _latest_semver_tag() -> str | None:
    out = _run(["git", "tag", "--list", "v*"])
    versions: list[tuple[tuple[int, int, int], str]] = []
    for line in out.splitlines():
        tag = line.strip()
        match = TAG_RE.match(tag)
        if match:
            key = (int(match.group(1)), int(match.group(2)), int(match.group(3)))
            versions.append((key, tag))
    if not versions:
        return None
    versions.sort()
    return versions[-1][1]


def _tag_exists(tag: str) -> bool:
    proc = subprocess.run(
        ["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return proc.returncode == 0


def _cmd_next_version(args: argparse.Namespace) -> int:
    bump = args.bump
    if bump is None:
        if not args.prs_json:
            raise ReleaseError("next-version needs --bump or --prs-json")
        prs = json.loads(Path(args.prs_json).read_text(encoding="utf-8"))
        best_rank = 0
        for pr in prs:
            for label in pr.get("labels", []):
                best_rank = max(best_rank, BUMP_RANK.get(label, 0))
        if best_rank == 0:
            raise ReleaseError("no release:patch/minor/major label found in collected PRs")
        bump = RANK_TO_BUMP[best_rank]

    if args.current:
        base = args.current.lstrip("v")
    else:
        latest = _latest_semver_tag()
        base = latest[1:] if latest else "0.0.0"

    candidate = _bump_semver(base, bump)
    while _tag_exists(f"v{candidate}"):
        candidate = _bump_semver(candidate, bump)

    print(candidate)
    return 0


def _replace_in_toml_section(text: str, section: str, pattern: re.Pattern[str], version: str) -> str:
    lines = text.splitlines(keepends=True)
    in_section = False
    replaced = 0
    out: list[str] = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("[") and not stripped.startswith("[["):
            in_section = stripped == f"[{section}]"
        elif in_section and replaced == 0:
            new_line, count = pattern.subn(rf"\g<1>{version}\g<2>", line, count=1)
            if count:
                line = new_line
                replaced += count
        out.append(line)
    if replaced != 1:
        raise ReleaseError(f"expected 1 replacement in [{section}], got {replaced}")
    return "".join(out)


def _cmd_bump(args: argparse.Namespace) -> int:
    _parse_semver(args.version)
    root_toml = Path("Cargo.toml")
    lang_toml = Path("openui-gpui-lang/Cargo.toml")

    pkg_version_re = re.compile(r'^(version\s*=\s*")[^"]+(")')
    lang_dep_re = re.compile(r'^(openui-gpui-lang\s*=\s*\{[^}]*\bversion\s*=\s*")[^"]+(")')

    root_text = root_toml.read_text(encoding="utf-8")
    root_text = _replace_in_toml_section(root_text, "package", pkg_version_re, args.version)
    root_text = _replace_in_toml_section(root_text, "dependencies", lang_dep_re, args.version)
    _write_atomic(str(root_toml), root_text)

    lang_text = lang_toml.read_text(encoding="utf-8")
    lang_text = _replace_in_toml_section(lang_text, "package", pkg_version_re, args.version)
    _write_atomic(str(lang_toml), lang_text)

    if not args.no_lock:
        _run(["cargo", "update", "--workspace", "--offline"])

    print(f"bumped Cargo.toml, openui-gpui-lang/Cargo.toml{'' if args.no_lock else ', Cargo.lock'} to {args.version}")
    return 0


def _mask_inline(line: str) -> str:
    masked = list(line)
    runs = [(m.start(), len(m.group(0))) for m in BACKTICKS_RE.finditer(line)]
    i = 0
    while i < len(runs):
        start, length = runs[i]
        close = next((j for j in range(i + 1, len(runs)) if runs[j][1] == length), None)
        if close is None:
            i += 1
            continue
        for pos in range(start, runs[close][0] + length):
            masked[pos] = "x"
        i = close + 1
    return "".join(masked)


def _strip_comments(lines: Sequence[str]) -> tuple[list[str], list[str]]:
    """Return (visible, clean) lines with HTML comments stripped outside code spans/fences."""
    visible: list[str] = []
    clean: list[str] = []
    fence: str | None = None
    in_comment = False

    for line in lines:
        stripped = line.lstrip()
        if fence is not None:
            tail = stripped.rstrip()
            if tail and set(tail) == {fence[0]} and len(tail) >= len(fence):
                fence = None
            visible.append("")
            clean.append(line.rstrip())
            continue

        if in_comment:
            end = _mask_inline(line).find("-->")
            if end == -1:
                visible.append("")
                clean.append("")
                continue
            prose = line[end + 3 :]
            in_comment = False
        else:
            fence_match = FENCE_RE.match(stripped)
            if fence_match:
                fence = fence_match.group(1)
                visible.append("")
                clean.append(line.rstrip())
                continue
            prose = line

        masked = _mask_inline(prose)
        while (start := masked.find("<!--")) != -1:
            end = masked.find("-->", start + 4)
            if end == -1:
                prose = prose[:start]
                masked = masked[:start]
                in_comment = True
                break
            prose = prose[:start] + prose[end + 3 :]
            masked = masked[:start] + masked[end + 3 :]

        visible.append(masked.rstrip())
        clean.append(prose.rstrip())

    return visible, clean


def _parse_pr_changelog(body: str, pr_number: int) -> dict[str, list[str]]:
    """Extract grouped changelog bullets from one PR body's `## Changelog` section."""
    lines = body.splitlines()
    visible, clean = _strip_comments(lines)

    start = next((i for i, line in enumerate(visible) if CHANGELOG_HEADING_RE.match(line)), None)
    if start is None:
        return {}
    end = next(
        (i for i in range(start + 1, len(visible)) if TOP_HEADING_RE.match(visible[i])),
        len(visible),
    )

    grouped: dict[str, list[str]] = {}
    current_section: str | None = None

    for i in range(start + 1, end):
        text = clean[i].strip()
        if not text:
            continue

        sub = SUB_HEADING_RE.match(visible[i].strip())
        if sub:
            heading_name = SECTION_BY_LOWER.get(sub.group(1).strip().lower())
            current_section = heading_name
            continue

        if NONE_LINE_RE.match(text):
            continue

        bullet_match = BULLET_PREFIX_RE.match(text)
        if bullet_match:
            section = SECTION_BY_LOWER[bullet_match.group(1).lower()]
            item = bullet_match.group(2).strip()
            if PLACEHOLDER_RE.match(item):
                continue
            grouped.setdefault(section, []).append(_with_pr_suffix(item, pr_number))
            continue

        if current_section and (text.startswith("- ") or text.startswith("* ")):
            item = text[2:].strip()
            if item and not PLACEHOLDER_RE.match(item) and not NONE_LINE_RE.match(item):
                grouped.setdefault(current_section, []).append(_with_pr_suffix(item, pr_number))

    return grouped


def _with_pr_suffix(item: str, pr_number: int) -> str:
    if PR_SUFFIX_RE.search(item):
        return item
    return f"{item} (#{pr_number})"


def _render_release_block(
    prs: Sequence[dict[str, object]], version: str, date: str
) -> str:
    merged: dict[str, list[str]] = {}
    for pr in prs:
        number = int(pr["number"])  # type: ignore[arg-type]
        body = str(pr.get("body") or "")
        for section, items in _parse_pr_changelog(body, number).items():
            merged.setdefault(section, []).extend(items)

    block = [f"## [{version}] - {date}", ""]
    has_sections = False
    for section in SECTIONS:
        items = merged.get(section)
        if not items:
            continue
        if has_sections:
            block.append("")
        has_sections = True
        block.append(f"### {section}")
        for item in items:
            block.append(f"- {item}")

    if not has_sections:
        block.append("No user-facing changes.")

    return "\n".join(block)


def _write_atomic(path: str, content: str) -> None:
    directory = os.path.dirname(os.path.abspath(path)) or "."
    mode = None
    with contextlib.suppress(OSError):
        mode = os.stat(path).st_mode
    fd, tmp = tempfile.mkstemp(dir=directory, prefix=".release-", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(content)
            fh.flush()
            os.fsync(fh.fileno())
        if mode is not None:
            os.chmod(tmp, stat.S_IMODE(mode))
        os.replace(tmp, path)
    except BaseException:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise


def _cmd_changelog(args: argparse.Namespace) -> int:
    _parse_semver(args.version)
    if not DATE_RE.match(args.date):
        raise ReleaseError(f"invalid date {args.date!r}; expected YYYY-MM-DD")
    datetime.date.fromisoformat(args.date)

    prs = json.loads(Path(args.prs_json).read_text(encoding="utf-8"))
    block = _render_release_block(prs, args.version, args.date)

    if args.dry_run:
        print(block)
        return 0

    changelog_path = Path(args.changelog)
    existing = changelog_path.read_text(encoding="utf-8")
    lines = existing.splitlines()
    visible, _ = _strip_comments(lines)

    for idx, line in enumerate(visible):
        match = RELEASE_HEADING_RE.match(line)
        if match and match.group(1) == args.version:
            raise ReleaseError(
                f"{args.changelog}:{idx + 1}: '## [{args.version}]' already exists"
            )

    insert_at = next(
        (idx for idx, line in enumerate(visible) if RELEASE_HEADING_RE.match(line)),
        len(lines),
    )

    before = list(lines[:insert_at])
    while before and not before[-1].strip():
        before.pop()
    after = list(lines[insert_at:])
    while after and not after[0].strip():
        after.pop(0)

    parts = []
    if before:
        parts.append("\n".join(before))
    parts.append(block)
    if after:
        parts.append("\n".join(after))

    _write_atomic(str(changelog_path), "\n\n".join(parts).rstrip("\n") + "\n")
    print(block)
    return 0


def _cmd_extract(args: argparse.Namespace) -> int:
    _parse_semver(args.version)
    lines = Path(args.changelog).read_text(encoding="utf-8").splitlines()
    visible, _ = _strip_comments(lines)

    start = next(
        (
            idx
            for idx, line in enumerate(visible)
            if (m := RELEASE_HEADING_RE.match(line)) is not None and m.group(1) == args.version
        ),
        None,
    )
    if start is None:
        raise ReleaseError(f"{args.changelog} has no '## [{args.version}]' section")

    end = next(
        (idx for idx in range(start + 1, len(visible)) if TOP_HEADING_RE.match(visible[idx])),
        len(visible),
    )
    body = list(lines[start + 1 : end])
    while body and not body[0].strip():
        body.pop(0)
    while body and not body[-1].strip():
        body.pop()
    if not body:
        raise ReleaseError(f"{args.changelog}: '## [{args.version}]' section is empty")
    print("\n".join(body))
    return 0


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_resolve = sub.add_parser("resolve-pr", help="Print the merged PR matching a commit SHA.")
    p_resolve.add_argument("sha")

    p_collect = sub.add_parser(
        "collect-prs", help="Collect merged PRs since the last release commit or v* tag."
    )
    p_collect.add_argument("--out", required=True)
    p_collect.add_argument("--head", default="HEAD")
    p_collect.add_argument("--since", default=None)
    p_collect.add_argument("--trigger-sha", default=None)

    p_next = sub.add_parser("next-version", help="Compute the next semver version from git tags.")
    p_next.add_argument("--bump", choices=("patch", "minor", "major"), default=None)
    p_next.add_argument("--prs-json", default=None)
    p_next.add_argument("--current", default=None)

    p_bump = sub.add_parser("bump", help="Bump Cargo.toml, openui-gpui-lang/Cargo.toml, Cargo.lock.")
    p_bump.add_argument("--version", required=True)
    p_bump.add_argument("--no-lock", action="store_true")

    p_changelog = sub.add_parser("changelog", help="Render PR notes into CHANGELOG.md.")
    p_changelog.add_argument("--prs-json", required=True)
    p_changelog.add_argument("--version", required=True)
    p_changelog.add_argument("--date", required=True)
    p_changelog.add_argument("--changelog", default="CHANGELOG.md")
    p_changelog.add_argument("--dry-run", action="store_true")

    p_extract = sub.add_parser("extract", help="Print one release's notes from CHANGELOG.md.")
    p_extract.add_argument("--version", required=True)
    p_extract.add_argument("--changelog", default="CHANGELOG.md")

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    handlers = {
        "resolve-pr": _cmd_resolve_pr,
        "collect-prs": _cmd_collect_prs,
        "next-version": _cmd_next_version,
        "bump": _cmd_bump,
        "changelog": _cmd_changelog,
        "extract": _cmd_extract,
    }
    try:
        return handlers[args.command](args)
    except ReleaseError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
