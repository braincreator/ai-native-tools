#!/usr/bin/env python3
"""Regenerate fixtures/diffbench/corpus.json — the fastapply bench corpus —
from public, openly licensed sources.

The corpus holds 50 pairs «старый файл → новый файл» with the two
`replace_block` programs (`plain` по индексам, `anchored` с якорем старых
строк) that edit-bench replays in six scenarios. Source: the `library/`
directory of rust-lang/rust (MIT OR Apache-2.0), sparse clone at commit
834b3b6309a8a61dc9194ced77a4112323daef46; the «новый» файл получается из
«старого» одним маленьким реалистичным изменением (строка комментария
дополняется замечанием либо добавляется строка-комментарий), а программы
правки воспроизводят его бит-в-бит.

The clone is read-only and outside this repository; only the generated
JSON lands in `fixtures/`.

Usage:
  python3 fixtures/diffbench/gen_corpus.py [path-to-library-clone] [out.json]
"""
import hashlib
import json
import os
import sys

DEFAULT_LIB = "/tmp/rust-lib-src/repo/library"
HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_OUT = os.path.join(HERE, "corpus.json")
WANT = 50
MIN_LINES, MAX_LINES = 60, 900


def split_keepends(text):
    out, cur = [], []
    for ch in text:
        cur.append(ch)
        if ch == "\n":
            out.append("".join(cur))
            cur = []
    if cur:
        out.append("".join(cur))
    return out


def collect(lib):
    rows = []
    for root, dirs, files in os.walk(lib):
        dirs[:] = [d for d in sorted(dirs) if d not in ("tests", "benches")]
        for f in sorted(files):
            if not f.endswith(".rs"):
                continue
            p = os.path.join(root, f)
            rel = os.path.relpath(p, lib)
            rows.append(rel)
    return sorted(rows)


def edit(text):
    """Return (old, new, plain_args, anchored_args) or None."""
    lines = split_keepends(text)
    n = len(lines)
    if n < MIN_LINES:
        return None
    # block of 3 lines in the middle third; every line must end with \n
    i = max(10, n // 3)
    while i < n - 4 and not all(lines[k].endswith("\n") for k in range(i, i + 3)):
        i += 1
    if i >= n - 4:
        return None
    block = lines[i : i + 3]
    new_block = list(block)
    changed = False
    for k, ln in enumerate(block):
        stripped = ln.lstrip()
        if stripped.startswith("//"):
            indent = ln[: len(ln) - len(stripped)]
            bare = ln.rstrip("\n").rstrip("\r")
            new_block[k] = f"{indent}{bare} См. также заметки сопровождения.\n"
            changed = True
            break
    if not changed:
        new_block.append("// note: уточнено сопровождением (diff-bench sample edit)\n")
    new = "".join(lines[:i] + new_block + lines[i + 3 :])
    old = "".join(lines)
    plain = [{"op": "replace_block", "args": [i, i + 3, new_block]}]
    anchored = [{"op": "replace_block", "args": [i, i + 3, new_block, block]}]
    return old, new, plain, anchored


def main():
    lib = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_LIB
    out = sys.argv[2] if len(sys.argv) > 2 else DEFAULT_OUT

    # eligible files, then a deterministic stride across them so the 50
    # cases span the whole tree instead of clustering at the top
    eligible = []
    for rel in collect(lib):
        try:
            text = open(os.path.join(lib, rel), encoding="utf-8").read()
        except (UnicodeDecodeError, OSError):
            continue
        n = len(split_keepends(text))
        if MIN_LINES <= n <= MAX_LINES and edit(text) is not None:
            eligible.append(rel)
    step = max(1, len(eligible) // WANT)
    picked = eligible[::step][:WANT]

    cases = []
    for rel in picked:
        text = open(os.path.join(lib, rel), encoding="utf-8").read()
        old, new, plain, anchored = edit(text)
        short = hashlib.sha256(old.encode()).hexdigest()[:8]
        cases.append(
            {
                "name": f"{rel}@{short}",
                "path": rel,
                "old": old,
                "new": new,
                "plain": plain,
                "anchored": anchored,
            }
        )
    doc = {"schema": "diffbench/1", "cases": cases}
    with open(out, "w", encoding="utf-8") as fh:
        json.dump(doc, fh, ensure_ascii=False, indent=1, sort_keys=True)
        fh.write("\n")
    print("cases:", len(cases))
    assert len(cases) == WANT


main()
