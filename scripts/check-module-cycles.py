#!/usr/bin/env python3
"""Fails when the top-level modules of the moss library import each other in a cycle.

Each module must be able to become its own crate later, and crates cannot
depend on each other in a cycle. So the import graph between the modules
declared in src/lib.rs must stay acyclic.

Each top-level module of src/lib.rs (and `root` for lib.rs itself) is a node.
An edge A -> B means code in A names B through `crate::B`, `$crate::B`, a
`use crate::{.., B, ..}` group, or a `super::` path that climbs out of A.
Test code is left out: files declared under `#[cfg(test)]`, files named
`tests.rs` or `*_tests.rs`, and any item behind a `cfg` that names `test`.
`make check` runs this default mode. With --include-tests the test code is
counted too; it shows the cycles that tests add, which a crate split must
solve with dev-dependencies or by moving the tests. That mode is a report,
not a gate.

Usage: scripts/check-module-cycles.py [--edges] [--evidence A B] [--include-tests]
  --edges          list every edge with its number of references (* = in a cycle)
  --evidence A B   list the lines that make the edge A -> B
  --include-tests  also count test code (files and items behind cfg(test))
"""
import os
import re
import sys
from collections import defaultdict

IDENT = r"[A-Za-z_][A-Za-z0-9_]*"


def strip_comments_and_strings(src):
    out = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            i = j
            continue
        if src.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth:
                if src.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif src.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    if src[i] == "\n":
                        out.append("\n")
                    i += 1
            continue
        m = re.match(r'b?r(#*)"', src[i:i + 300])
        if m and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            end = '"' + m.group(1)
            j = src.find(end, i + m.end())
            j = n if j < 0 else j + len(end)
            out.append('""' + "\n" * src.count("\n", i, j))
            i = j
            continue
        if c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            out.append('""' + "\n" * src.count("\n", i, j))
            i = j + 1
            continue
        if c == "'":
            m = re.match(r"'(\\.[^']*|[^\\'])'", src[i:i + 12])
            if m:
                out.append("' '")
                i += m.end()
                continue
        out.append(c)
        i += 1
    return "".join(out)


def skip_item(src, i):
    """Index just past the item that starts at i (after its attributes)."""
    n, depth = len(src), 0
    while i < n:
        c = src[i]
        if c in "{([":
            depth += 1
        elif c in "})]":
            depth -= 1
            if depth == 0 and c == "}":
                return i + 1
            if depth < 0:
                return i
        elif c == ";" and depth == 0:
            return i + 1
        i += 1
    return n


ATTR = re.compile(r"#\[")


def attr_end(src, i):
    depth = 0
    while i < len(src):
        if src[i] == "[":
            depth += 1
        elif src[i] == "]":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return len(src)


TEST_CFG = re.compile(r"^#\[\s*cfg\s*\((.*)\)\s*\]$", re.S)


def is_test_cfg(attr):
    m = TEST_CFG.match(attr)
    if not m:
        return False
    body = m.group(1)
    # cfg(test), cfg(all(test, ..)), cfg(any(test, ..)) and cfg(any(test, feature = "mock"))
    return re.search(r"\btest\b", body) is not None and "not(test" not in body.replace(" ", "")


def strip_test_items(src, test_mod_names):
    """Blank out items gated on a test cfg; collect `mod x;` names so gated."""
    out, i, n = [], 0, len(src)
    while i < n:
        m = ATTR.search(src, i)
        if not m:
            out.append(src[i:])
            break
        out.append(src[i:m.start()])
        j = attr_end(src, m.start())
        attr = src[m.start():j]
        if not is_test_cfg(attr):
            out.append(attr)
            i = j
            continue
        # skip further attributes, then the item
        k = j
        while True:
            ws = re.match(r"\s*", src[k:]).end()
            if src.startswith("#[", k + ws):
                k = attr_end(src, k + ws)
            else:
                break
        end = skip_item(src, k)
        item = src[k:end]
        mm = re.match(r"\s*(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(" + IDENT + r")\s*;", item)
        if mm:
            test_mod_names.add(mm.group(1))
        out.append("\n" * src.count("\n", m.start(), end))
        i = end
    return "".join(out)


def file_module_path(rel):
    """src/a/b/c.rs -> [a, b, c]; src/a/b/mod.rs -> [a, b]; src/lib.rs -> []."""
    parts = rel[len("src/"):-3].split("/")
    if parts[-1] in ("mod", "lib"):
        parts = parts[:-1]
    return parts


def use_group_heads(text):
    """Top-level names inside the braces of `use crate::{...}`."""
    heads, depth, cur = [], 0, ""
    for c in text:
        if c == "{":
            depth += 1
            if depth == 1:
                continue
        elif c == "}":
            depth -= 1
        if depth == 1 and c == ",":
            heads.append(cur)
            cur = ""
            continue
        if depth >= 1:
            cur += c
    heads.append(cur)
    names = []
    for h in heads:
        m = re.match(r"\s*(" + IDENT + r")", h)
        if m:
            names.append(m.group(1))
    return names


def analyse(moss, include_tests=False):
    src_dir = os.path.join(moss, "src")
    lib = open(os.path.join(src_dir, "lib.rs")).read()
    top = re.findall(r"^\s*pub\s+mod\s+(" + IDENT + r")\s*;", strip_comments_and_strings(lib), re.M)
    top_set = set(top)

    files = []
    for dirpath, _, names in os.walk(src_dir):
        for name in names:
            if name.endswith(".rs"):
                rel = os.path.relpath(os.path.join(dirpath, name), moss)
                files.append(rel)
    files.sort()

    # Pass 1: strip tests per file and learn which child files are test-only.
    cleaned, test_children = {}, set()
    for rel in files:
        raw = open(os.path.join(moss, rel)).read()
        names = set()
        text = strip_comments_and_strings(raw)
        cleaned[rel] = text if include_tests else strip_test_items(text, names)
        modpath = file_module_path(rel)
        for nm in names:
            test_children.add(tuple(modpath + [nm]))

    def is_test_file(rel):
        base = os.path.basename(rel)
        if base == "tests.rs" or base.endswith("_tests.rs"):
            return True
        mp = file_module_path(rel)
        if "tests" in mp:
            return True
        return any(tuple(mp[:k]) in test_children for k in range(1, len(mp) + 1))

    edges = defaultdict(list)  # (a, b) -> [(rel, line, text)]
    for rel in files:
        if rel.startswith("src/bin/") or rel in ("src/main.rs", "src/main_tests.rs"):
            continue
        if not include_tests and is_test_file(rel):
            continue
        mp = file_module_path(rel)
        a = mp[0] if mp else "root"
        if a not in top_set and a != "root":
            continue
        text = cleaned[rel]
        lines = text.split("\n")

        def add(b, pos):
            if b == a or (b not in top_set):
                return
            line = text.count("\n", 0, pos) + 1
            edges[(a, b)].append((rel, line, lines[line - 1].strip()[:160]))

        for m in re.finditer(r"(?<![A-Za-z0-9_])\$?crate\s*::\s*(" + IDENT + r"|\{)", text):
            if m.group(1) == "{":
                k = skip_item(text, m.end() - 1)
                for nm in use_group_heads(text[m.end() - 1:k]):
                    add(nm, m.start())
            else:
                add(m.group(1), m.start())
        # super:: chains that climb out of the top-level module
        for m in re.finditer(r"(?<![A-Za-z0-9_:])((?:super\s*::\s*)+)(" + IDENT + r"|\{)", text):
            ups = m.group(1).count("super")
            base = mp[:-ups] if ups <= len(mp) else None
            if base is None or len(base) != 0:
                continue
            if m.group(2) == "{":
                k = skip_item(text, m.end() - 1)
                for nm in use_group_heads(text[m.end() - 1:k]):
                    add(nm, m.start())
            else:
                add(m.group(2), m.start())
    return ["root"] + top, edges


def sccs(nodes, adj):
    index, low, onstack, stack, out, counter = {}, {}, set(), [], [], [0]
    sys.setrecursionlimit(10000)

    def visit(v):
        index[v] = low[v] = counter[0]
        counter[0] += 1
        stack.append(v)
        onstack.add(v)
        for w in adj[v]:
            if w not in index:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in onstack:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            comp = []
            while True:
                w = stack.pop()
                onstack.discard(w)
                comp.append(w)
                if w == v:
                    break
            out.append(sorted(comp))

    for v in nodes:
        if v not in index:
            visit(v)
    return out


def main():
    moss = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    nodes, edges = analyse(moss, include_tests="--include-tests" in sys.argv)
    adj = defaultdict(set)
    for a, b in edges:
        adj[a].add(b)
    if "--evidence" in sys.argv:
        k = sys.argv.index("--evidence")
        a, b = sys.argv[k + 1], sys.argv[k + 2]
        for rel, line, txt in edges.get((a, b), []):
            print(f"{rel}:{line}: {txt}")
        return
    comps = [c for c in sccs(nodes, adj) if len(c) > 1]
    if "--edges" in sys.argv:
        for (a, b), ev in sorted(edges.items(), key=lambda kv: (kv[0][0], -len(kv[1]))):
            cyc = any(a in c and b in c for c in comps)
            print(f"{'*' if cyc else ' '} {a:12} -> {b:12} {len(ev):5}")
    print(f"modules: {len(nodes)}  edges: {len(edges)}")
    for c in comps:
        inner = sorted((k for k in edges if k[0] in c and k[1] in c), key=lambda k: len(edges[k]))
        print(f"module cycles: {len(c)} modules import each other: {' '.join(c)}")
        for a, b in inner:
            rel, line, _ = edges[(a, b)][0]
            print(f"  {a} -> {b} ({len(edges[(a, b)])} refs, first at {rel}:{line})")
    if comps:
        print("module cycles: move the item to the module that owns it; see --evidence A B", file=sys.stderr)
    sys.exit(1 if comps else 0)


if __name__ == "__main__":
    main()
