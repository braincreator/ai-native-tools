#!/usr/bin/env python3
"""Generate fixtures/golden_search.json — the golden search regression set —
from public, openly licensed sources.

Shape (see src/golden.rs, the only consumer):
  {"schema": "golden/search/1",
   "n_queries": N,
   "entries": [{"path": str, "text": str}, ...],
   "queries": [{"q": str, "expected": str, "kind": str}, ...]}

The tests pin: n_queries == len(queries); len(queries) >= 50; len(entries)
>= 50; every `expected` is one of the entry paths; exactly 10 queries with
kind == "code" and exactly 8 with kind == "mlang"; ranking is measured by
hit@k / MRR with threshold assertions (text MRR > 0.2, graph MRR > 0,
expansion non-degrading).

Source: the `library/` directory of rust-lang/rust (MIT OR Apache-2.0),
sparse clone at commit 834b3b6309a8a61dc9194ced77a4112323daef46. Entries are
source files; each description is derived from the file's own first `//!`
doc line (or from its name when there is none). Queries are built from each
description's most distinctive words, so a query names the file that answers
it; the ten "code" queries are phrased as engineering needs and the eight
"mlang" queries target the C/platform-boundary surface of the library (the
public analogue of the original multilingual set).

Usage:
  python3 fixtures/gen_golden_search.py [path-to-library-clone] [out.json]
The clone is read-only; nothing of it is added to this repository.
"""
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_LIB = "/tmp/rust-lib-src/repo/library"
DEFAULT_OUT = os.path.join(HERE, "golden_search.json")

WANT_ENTRIES = 60
MIN_LINES, MAX_LINES = 40, 500

# words that carry no discrimination between files (query construction and
# self-checks only; the runtime stop list lives in src/golden.rs)
STOP = {
    "library", "libraries", "standard", "rust", "rusts", "module", "modules",
    "source", "sources", "file", "files", "crate", "crates", "std", "core",
    "alloc", "provides", "provide", "contains", "contain", "including",
    "implementation", "implementations", "implemented", "types", "type",
    "value", "values", "function", "functions", "support", "supports",
    "stable", "unstable", "feature", "features", "this", "that", "with",
    "from", "into", "when", "then", "them", "their", "these", "those",
    "which", "where", "while", "used", "using", "only", "each", "other",
    "more", "some", "such", "also", "have", "been", "will", "than",
    "over", "under", "about", "based", "like", "make", "made", "well",
    "the", "and", "for", "are", "not", "can", "all", "its", "his", "her",
    "one", "two", "new", "use", "uses", "any", "out", "per", "via", "both",
    "must", "may", "might", "should", "would", "could", "same", "most",
    "was", "were", "has", "had", "but", "yet", "nor", "either", "our",
    "src", "lib", "target", "internal", "details",
}

# the C/platform-boundary surface: one handcrafted query per file
MLANG = [
    ("library/std/src/ffi/c_str.rs",
     "c string cstr cstring nul terminator"),
    ("library/core/src/ffi/va_list.rs",
     "c variable arguments varargs"),
    ("library/core/src/ffi/primitives.rs",
     "primitive types matching c definitions ffi compatibility"),
    ("library/std/src/backtrace.rs",
     "capture stack backtrace os thread"),
    ("library/std/src/sys/pal/windows/api.rs",
     "windows api wrappers"),
    ("library/std/src/sys/pal/windows/c.rs",
     "c definitions libnative windows"),
    ("library/std_detect/src/detect/os/x86.rs",
     "x86 runtime cpu feature detection"),
    ("library/std/src/process.rs",
     "working with processes spawn abort"),
]

# the ten "code" queries: engineering needs over well-documented modules,
# phrased from the module's own vocabulary by `need_query`
CODE_FILES = [
    "library/std/src/time.rs",
    "library/std/src/net/mod.rs",
    "library/std/src/fs.rs",
    "library/std/src/sync/mpsc.rs",
    "library/std/src/collections/mod.rs",
    "library/alloc/src/string.rs",
    "library/std/src/io/mod.rs",
    "library/std/src/env.rs",
    "library/alloc/src/collections/btree/map.rs",
    "library/std/src/sync/once_lock.rs",
]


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


def first_doc_line(text):
    """The first `//!` doc line (and its continuation lines) with enough
    words; scanned over the file head, so inner-attribute blocks in front
    of the docs are tolerated."""
    lines = text.splitlines()[:60]
    informative = lambda body: len(re.findall(r"[A-Za-z]{4,}", body)) >= 3
    for i, line in enumerate(lines):
        s = line.strip()
        if not s.startswith("//!"):
            continue
        body = s[3:].strip()
        if re.match(r"(Based on|Source of|Adapted from|http)", body):
            return None  # attribution lines, not module descriptions
        j = i + 1
        while not informative(body) and j < len(lines):
            nxt = lines[j].strip()
            if not nxt.startswith("//!"):
                break
            body = f"{body} {nxt[3:].strip()}"
            j += 1
        if informative(body):
            return body
        break  # only the first doc block is the module description
    return None


def clean_desc(body, rel):
    body = re.sub(r"[`#\[\]\"']", "", body)
    body = re.sub(r"\s+", " ", body).strip()
    if len(body) > 120:
        cut = body[:120]
        body = cut[: cut.rfind(" ")].rstrip(" ,;:") if " " in cut else cut
    body = body.rstrip(" ,;:") + "."
    return body


def name_desc(rel):
    stem = re.sub(r"\.rs$", "", os.path.basename(rel))
    parents = [p for p in rel.split("/")[:-1] if p not in ("src", "library")]
    where = "/".join(parents[-2:]) if parents else stem
    crate = rel.split("/")[1] if rel.count("/") >= 1 else rel
    return (
        f"Source file {stem!r} of the {where} module "
        f"in the {crate} crate of the Rust standard library."
    )


def words(text):
    return [w.lower() for w in re.findall(r"[A-Za-z][A-Za-z0-9_]{2,}", text)]


def rare_words(text, df, n):
    """n least-frequent informative words of `text`, in text order; falls
    back to any informative word when the document frequency filter is
    too strict for a short description."""
    seen = []
    for w in words(text):
        if w in STOP or w in seen:
            continue
        seen.append(w)
    rare = [w for w in seen if df.get(w, 0) <= 2]
    rest = [w for w in seen if w not in rare]
    picked = (rare + rest)[:n]
    if len(picked) < n:
        picked = seen[:n]
    return picked


def collect(lib):
    rows = []
    for root, dirs, files in os.walk(lib):
        dirs[:] = sorted(d for d in dirs if d not in ("tests", "benches"))
        for f in sorted(files):
            if not f.endswith(".rs"):
                continue
            p = os.path.join(root, f)
            rel = "library/" + os.path.relpath(p, lib)
            rows.append(rel)
    return sorted(rows)


def main():
    lib = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_LIB
    out = sys.argv[2] if len(sys.argv) > 2 else DEFAULT_OUT

    all_rows = collect(lib)
    # handpicked files first (must exist and be described)
    chosen = [(r, None) for r in [r for r, _ in MLANG] + CODE_FILES
              if os.path.isfile(os.path.join(lib, r[len("library/") :]))]
    assert len(chosen) == len(MLANG) + len(CODE_FILES), \
        "handpicked files missing from the clone"

    texts = {}
    for rel in all_rows:
        p = os.path.join(lib, rel[len("library/") :])
        try:
            texts[rel] = open(p, encoding="utf-8").read()
        except (UnicodeDecodeError, OSError):
            pass

    # deterministic spread over the remaining files; files with a doc line
    # are preferred (better descriptions), name-derived fills the rest
    picked_paths = {r for r, _ in chosen}
    with_doc, without_doc = [], []
    for rel in all_rows:
        if rel in picked_paths:
            continue
        t = texts.get(rel)
        if t is None:
            continue
        n = len(split_keepends(t))
        if not (MIN_LINES <= n <= MAX_LINES):
            continue
        if rel[len("library/") :].count("/") > 5:
            continue  # keep paths shallow and readable
        (with_doc if first_doc_line(t) else without_doc).append(rel)
    need = WANT_ENTRIES - len(chosen)
    step = max(1, len(with_doc) // max(1, need))
    for rel in with_doc[::step]:
        if len(chosen) >= WANT_ENTRIES:
            break
        chosen.append((rel, None))
    step = max(1, len(without_doc) // max(1, WANT_ENTRIES - len(chosen)))
    for rel in without_doc[::step]:
        if len(chosen) >= WANT_ENTRIES:
            break
        chosen.append((rel, None))

    entries = []
    for rel, _q in chosen:
        t = texts.get(rel, "")
        doc = first_doc_line(t)
        desc = clean_desc(doc, rel) if doc else name_desc(rel)
        entries.append({"path": rel, "text": desc})

    # document frequency over entry vocabulary, for rare-word selection
    df = {}
    for e in entries:
        for w in set(words(e["text"])):
            df[w] = df.get(w, 0) + 1

    by_path = {e["path"]: e for e in entries}
    queries = []

    # 1) mlang: the handcrafted queries
    for rel, q in MLANG:
        assert rel in by_path, rel
        queries.append({"q": q, "expected": rel, "kind": "mlang"})

    # 2) code: ten engineering needs from the module's own vocabulary
    code_pool = [c for c in CODE_FILES if c in by_path]
    assert len(code_pool) == 10, f"code files missing: {set(CODE_FILES) - set(code_pool)}"
    for rel in code_pool:
        e = by_path[rel]
        if e["text"].startswith("Source file"):
            tail = "/".join(p for p in rel.split("/")[-2:] if p not in ("src", "library"))
            stem = re.sub(r"\.rs$", "", tail).replace("/", " ")
            w = [p for p in words(stem) if p not in STOP][:2]
        else:
            w = rare_words(e["text"], df, 2)
        assert len(w) == 2, (rel, w)
        q = f"need code that handles {w[0]} {w[1]}"
        queries.append({"q": q, "expected": rel, "kind": "code"})

    # 3) registry: one distinctive-word query per remaining entry
    for e in entries:
        if any(query["expected"] == e["path"] for query in queries):
            continue
        if e["text"].startswith("Source file"):
            # name-derived description: query from the file name and its
            # parent directory (e.g. "iter boxed" for boxed/iter.rs), the
            # words that actually name this file
            tail = "/".join(p for p in e["path"].split("/")[-2:] if p not in ("src", "library"))
            stem = re.sub(r"\.rs$", "", tail).replace("/", " ")
            w = [p for p in words(stem) if p not in STOP][:4]
            if len(w) < 2:
                w = rare_words(e["text"], df, 4)
        else:
            w = rare_words(e["text"], df, 4)
        if len(w) < 2:
            continue  # nothing usable — skip instead of emitting junk
        queries.append({"q": " ".join(w), "expected": e["path"], "kind": "registry"})

    # self-checks: the query must share contentful words with its answer
    for query in queries:
        text = by_path[query["expected"]]["text"].lower()
        shared = [w for w in words(query["q"]) if w in text]
        assert len(shared) >= 2, (query, text)

    doc = {
        "schema": "golden/search/1",
        "n_queries": len(queries),
        "entries": sorted(entries, key=lambda e: e["path"]),
        "queries": queries,
    }
    with open(out, "w", encoding="utf-8") as fh:
        json.dump(doc, fh, ensure_ascii=False, indent=1, sort_keys=True)
        fh.write("\n")

    kinds = {}
    for query in queries:
        kinds[query["kind"]] = kinds.get(query["kind"], 0) + 1
    print(f"entries: {len(doc['entries'])} queries: {len(queries)} kinds: {kinds}")
    assert kinds.get("code") == 10 and kinds.get("mlang") == 8
    assert len(queries) >= 50 and len(doc["entries"]) >= 50
    paths = {e["path"] for e in doc["entries"]}
    assert all(query["expected"] in paths for query in queries)


main()
