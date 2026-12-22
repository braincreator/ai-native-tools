#!/usr/bin/env python
"""Generator of the drifted-edit corpus for benches/edit_compare.rs.

The corpus is fifty real edits from this repository's own history, over
the files of `crates/reel-core/src` (the directories with the most real
edits here). Half of the cases get their context drifted: an unrelated
edit (one or two comment lines) lands above the target block, as a real
edit between two versions would.

A second corpus variant, `duplicate`, exists because the drift above
cannot separate formats that anchor on content: every content-anchored
format sees the same context and applies. In the duplicate variant the
identical target block appears twice in the file, at two different
distances from the hinted position (the hint being the line index
brain-rt's program carries and aider's block does not): a copy of the
pre-image is inserted above the real target, most of the way across the
file, so aider's first-match window patches the copy while a program
with a position hint picks the occurrence the hint names. The expected
after-text replaces the real target and leaves the copy untouched; a
format must therefore both find and disambiguate. Cases whose pre-image
does not occur exactly once in the parent get no duplicate variant.

Both instructions of a case are derived from the SAME diff, never tuned:
  (a) aider's search-and-replace block — the exact format of
      https://aider.chat/docs/more/edit-formats.html (file path, fenced
      block, `<<<<<<< SEARCH` / `=======` / `>>>>>>> REPLACE`);
      the block carries the hunk's pre-image (context + removed lines)
      and post-image (context + added lines).
  (b) a brain-rt edit program: one anchored `replace_block` step,
      `[i, j, new_lines, old_lines]`, with the same two line sequences
      and the hunk's position.

The commit only ever touches `crates/reel-core/src`; the edit per case is
one hunk of `git diff <commit>^ <commit> -- <file>`. The hunk is verified
against the parent file: the pre-image (context + removed lines) must
match the parent at the hunk's position exactly. A file a commit touched
with several hunks still yields real edits: the hunk's pre/post-image is
what the commit really changed there, and the case's "after" text is the
parent with exactly that hunk applied (an intermediate state one real
edit away from the parent). Cases whose hunk has no removed or no added
lines (pure insertion or deletion — no search/replace pair) are dropped,
never adjusted.

Deterministic and reproducible: run from the repository root,
    python3 crates/brain-rt/benches/gen_edit_compare_corpus.py
writes crates/brain-rt/benches/edit_compare_corpus.json, byte-identical
on every run over the same history.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
# HERE is <repo>/crates/brain-rt/benches; the repository root is three up
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
SCOPE = "crates/reel-core/src"
OUT = os.path.join(HERE, "edit_compare_corpus.json")

WANTED = 50
CONTEXT = 2          # context lines on each side of the change, as in aider
MAX_BLOCK = 40       # cap on the pre/post-image length, in lines
DRIFT_TEXT = "// drift: an unrelated edit landed above the hunk (case {idx})"


def git(*args: str) -> str:
    out = subprocess.run(
        ["git", "-C", REPO, *args],
        check=True, capture_output=True, text=True,
    )
    return out.stdout


def commits_touching_scope() -> list[str]:
    """Commits that touch `SCOPE`, newest first — the order `git log` gives."""
    return [c for c in git("log", "--format=%H", "--", SCOPE).split() if c]


def changed_files(sha: str) -> list[str]:
    files = git("diff-tree", "--no-commit-id", "--name-only", "-r", sha, "--", SCOPE)
    return sorted(f for f in files.splitlines() if f)


def file_at(sha: str, path: str) -> str:
    return git("show", f"{sha}:{path}")


def hunks(sha: str, path: str) -> list[dict]:
    """Parse `git diff <sha>^ <sha> -- path` into hunk line lists."""
    try:
        text = git("diff", "-U3", "--no-color", f"{sha}^", sha, "--", path)
    except subprocess.CalledProcessError:
        return []  # a root commit has no parent to diff against
    out: list[dict] = []
    lines = text.splitlines()
    idx = 0
    while idx < len(lines):
        line = lines[idx]
        if line.startswith("@@"):
            # @@ -a,b +c,d @@ ...
            header = line
            old_start = int(header.split()[1].lstrip("-").split(",")[0])
            body: list[str] = []
            idx += 1
            while idx < len(lines) and not lines[idx].startswith(("@@", "diff --git")):
                body.append(lines[idx])
                idx += 1
            out.append({"old_start": old_start, "body": body})
            continue
        idx += 1
    return out


def hunk_pair(hunk: dict) -> tuple[list[str], list[str]] | None:
    """Pre-image (context + removed) and post-image (context + added)."""
    old: list[str] = []
    new: list[str] = []
    for line in hunk["body"]:
        if line.startswith("+"):
            new.append(line[1:])
        elif line.startswith("-"):
            old.append(line[1:])
        elif line.startswith(("\\", "diff --git")):
            continue
        else:
            old.append(line[1:] if line.startswith(" ") else line)
            new.append(line[1:] if line.startswith(" ") else line)
    if not old or not new:
        return None  # pure insertion or pure deletion: no search/replace pair
    if len(old) > MAX_BLOCK or len(new) > MAX_BLOCK:
        return None
    return old, new


def try_case(sha: str, path: str, hunk: dict, idx: int, drift: bool) -> dict | None:
    """One corpus case from one hunk, or None if the hunk does not yield."""
    pair = hunk_pair(hunk)
    if pair is None:
        return None
    old, new = pair
    try:
        before = file_at(f"{sha}^", path)
    except subprocess.CalledProcessError:
        return None  # a root commit or a deleted file: nothing to diff
    before_lines = before.split("\n")

    i = hunk["old_start"] - 1          # zero-based position of the pre-image
    j = i + len(old)
    if i < 0 or j > len(before_lines) or before_lines[i:j] != old:
        return None
    # "after" = the parent with exactly this real hunk applied; for a
    # single-hunk file that is the committed file, for a multi-hunk file
    # an intermediate state one real edit away from the parent
    after_lines = before_lines[:i] + new + before_lines[j:]
    after = "\n".join(after_lines)
    occurrences = before.count("\n".join(old))
    if occurrences < 1:
        return None

    case: dict = {
        "commit": sha[:12],
        "file": path,
        "hunk_old_start": hunk["old_start"],
        "pre_image_occurrences": occurrences,
        "clean": {"before": before, "after": after},
    }

    if drift:
        shift = 1 + (idx % 2)          # one or two lines, alternating
        p = max(0, i - 5)              # above the target block
        drift_lines = [DRIFT_TEXT.format(idx=idx)] * shift
        case["drifted"] = {
            "before": "\n".join(before_lines[:p] + drift_lines + before_lines[p:]),
            "after": "\n".join(after_lines[:p] + drift_lines + after_lines[p:]),
            "shift_lines": shift,
            "insert_line": p,
        }
    else:
        case["drifted"] = None

    # the duplicate variant: the same block twice, the copy above the real
    # target at a varying distance; the hint still names the real one
    block = "\n".join(old)
    occurrences_full = before.count(block)
    if occurrences_full == 1:
        dist = 2 + (idx % 7)          # two to eight lines of separation
        if i >= dist + 1:
            p_dup = i - dist          # the copy goes above the target
        else:
            p_dup = j + dist          # no room above: below the target
        dup_lines = before_lines[:p_dup] + old + before_lines[p_dup:]
        dup_before = "\n".join(dup_lines)
        if p_dup < i:
            i_dup = i + len(old)      # the target shifted down by the copy
        else:
            i_dup = i
        j_dup = i_dup + len(old)
        if dup_before.count(block) != 2 or dup_lines[i_dup:j_dup] != old:
            dup = None
        else:
            dup_after = "\n".join(dup_lines[:i_dup] + new + dup_lines[j_dup:])
            dup = {
                "before": dup_before,
                "after": dup_after,
                "copy_insert_line": p_dup,
                "hint_line": i_dup,
                "distance_lines": dist,
            }
    else:
        dup = None
    case["duplicate"] = dup

    # brain-rt keeps the trailing newline on every internal line, so the
    # program's line lists carry it (the anchor comparison trims, the
    # inserted lines must not lose theirs)
    case["brainrt_program"] = [
        {
            "op": "replace_block",
            "args": [i, j, [l + "\n" for l in new], [l + "\n" for l in old]],
        }
    ]
    if case["duplicate"] is not None:
        i_dup = case["duplicate"]["hint_line"]
        j_dup = i_dup + len(old)
        case["brainrt_program_duplicate"] = [
            {
                "op": "replace_block",
                "args": [i_dup, j_dup, [l + "\n" for l in new], [l + "\n" for l in old]],
            }
        ]
    else:
        case["brainrt_program_duplicate"] = None
    search_text = "\n".join(old)
    replace_text = "\n".join(new)
    ext = os.path.splitext(path)[1].lstrip(".") or "text"
    case["aider_block"] = (
        f"{path}\n"
        f"```{ext}\n"
        f"<<<<<<< SEARCH\n{search_text}\n=======\n{replace_text}\n>>>>>>> REPLACE\n"
        f"```"
    )
    return case


def main() -> None:
    shas = commits_touching_scope()
    print(f"{len(shas)} commits touch {SCOPE}")

    # pass 1: one edit per commit (newest first), alternating clean/drifted;
    # pass 2: further hunks of the same commits until WANTED cases.
    cases: list[dict] = []
    skipped = {"no_pair": 0, "not_exact": 0}
    queued: list[tuple[str, str, dict]] = []
    for sha in shas:
        for path in changed_files(sha):
            for hunk in hunks(sha, path):
                queued.append((sha, path, hunk))

    for pass_one in (True, False):
        for sha, path, hunk in queued:
            if len(cases) >= WANTED:
                break
            if pass_one and any(c["commit"] == sha[:12] for c in cases):
                continue
            if not pass_one and any(
                c["commit"] == sha[:12]
                and c["file"] == path
                and c["hunk_old_start"] == hunk["old_start"]
                for c in cases
            ):
                continue
            idx = len(cases)
            case = try_case(sha, path, hunk, idx, drift=(idx % 2 == 0))
            if case is None:
                skipped["no_pair" if hunk_pair(hunk) is None else "not_exact"] += 1
                continue
            cases.append(case)
        if len(cases) >= WANTED:
            break

    if len(cases) < WANTED:
        print(
            f"only {len(cases)} usable edits in {len(shas)} commits "
            f"(wanted {WANTED}); lower WANTED or widen SCOPE",
            file=sys.stderr,
        )
        sys.exit(1)

    drifted_n = sum(1 for c in cases if c["drifted"] is not None)
    dup_n = sum(1 for c in cases if c["duplicate"] is not None)
    doc = {
        "generator": "crates/brain-rt/benches/gen_edit_compare_corpus.py",
        "source": (
            f"this repository's history over {SCOPE}: {len(shas)} commits "
            f"touch the scope; one edit per commit first (newest first, the "
            f"order git log gives), further usable hunks of the same "
            f"commits after that, until {WANTED} edits. Each edit is one "
            f"hunk's pre/post-image; 'after' is the parent file with that "
            f"hunk applied"
        ),
        "aider_format": "https://aider.chat/docs/more/edit-formats.html",
        "aider_rules": (
            "applied by benches/edit_compare.rs, a port of "
            "aider/coders/editblock_coder.py @ main 5dc9490bb35f9729ef2c95d00a19ccd30c26339c"
        ),
        "drift": DRIFT_TEXT,
        "duplicate": (
            "the identical pre-image block appears twice: a copy inserted "
            "2-8 lines above the real target (below it when there is no "
            "room), the hint naming the real occurrence; the expected "
            "after-text replaces the real target and leaves the copy "
            "untouched; cases whose pre-image is not unique in the parent "
            "carry duplicate: null"
        ),
        "wanted": WANTED,
        "cases": cases,
    }
    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=1, ensure_ascii=False)
        f.write("\n")
    print(
        f"written {OUT}: {len(cases)} cases "
        f"({drifted_n} drifted, {len(cases) - drifted_n} clean, "
        f"{dup_n} with a duplicate block); skipped hunks: {skipped}"
    )


if __name__ == "__main__":
    main()
