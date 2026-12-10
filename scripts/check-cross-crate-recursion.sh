#!/usr/bin/env bash
# The cross-crate self-recursion check (M-L2 crate split).
#
# A trait impl often forwards to an inherent method of the same name:
#
#     impl OwnerLibraries for moss_catalog::Store {
#         async fn owner_library_id_on(&self, ..) {
#             moss_catalog::Store::owner_library_id_on(self, ..).await
#         }
#     }
#
# The call means the inherent method only while that method is visible from the
# impl. When the impl and the type are in different crates and the inherent
# method is `pub(crate)` (or narrower), the call resolves to the trait method
# itself and recurses until the stack overflows. rustc and clippy do not report
# this for async fns, so this check does.
#
# How it works: it parses every crate of the workspace from its roots
# (src/lib.rs, src/main.rs, src/bin/*, tests/*, benches/*, examples/*) by
# following `mod` declarations (with `#[path]`), builds each module's items,
# `use` imports and glob imports, and resolves type paths the way rustc does
# for workspace types. For each `impl Trait for T` where T is a workspace type,
# and each method `fn n` of it, it finds calls in that method's own body of the
# forms `self.n(..)`, `Self::n` and `<path to T>::n`. Such a call must reach an
# inherent method `n` of T (from any `impl T` block) whose visibility includes
# the impl's module: `pub` from anywhere; `pub(crate)` from the same crate;
# `pub(super)`, `pub(in ..)` and private from inside their module. If none
# does, the call reaches the trait method: it fails and prints the call, the
# inherent methods found and their visibility.
#
# Types from outside the workspace (std, vod, ..) and blanket impls over a
# generic parameter are skipped: their inherent methods are not in the tree.
# Trait default methods are not impl methods and are not checked.
#
# Usage: scripts/check-cross-crate-recursion.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
exec python3 - "$root" <<'PY'
import os
import re
import sys

ROOT = sys.argv[1] if len(sys.argv) > 1 else "."
os.chdir(ROOT)

# ---------------------------------------------------------------- lexer

IDENT_START = re.compile(r"[A-Za-z_]")
IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
NUM_RE = re.compile(r"[0-9][0-9A-Za-z_]*(?:\.[0-9][0-9A-Za-z_]*)?")


class Tok:
    __slots__ = ("kind", "text", "line")

    def __init__(self, kind, text, line):
        self.kind = kind  # "id", "str", "lt", "num", "p"
        self.text = text
        self.line = line

    def __repr__(self):
        return f"{self.text}@{self.line}"


def lex(src):
    toks = []
    i, n, line = 0, len(src), 1

    def skip_string(j):
        # j at the opening quote of a normal string; returns index after the closing quote
        nonlocal line
        j += 1
        while j < n:
            c = src[j]
            if c == "\\":
                if src[j + 1] == "\n":
                    line += 1
                j += 2
                continue
            if c == "\n":
                line += 1
            if c == '"':
                return j + 1
            j += 1
        return j

    def skip_raw(j):
        # j at 'r'; r#*"..."#*
        nonlocal line
        j += 1
        hashes = 0
        while src[j] == "#":
            hashes += 1
            j += 1
        assert src[j] == '"'
        end = '"' + "#" * hashes
        k = src.index(end, j + 1)
        line += src.count("\n", j, k)
        return k + len(end)

    while i < n:
        c = src[i]
        if c == "\n":
            line += 1
            i += 1
        elif c.isspace():
            i += 1
        elif src.startswith("//", i):
            k = src.find("\n", i)
            i = n if k < 0 else k
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while depth and j < n:
                if src.startswith("/*", j):
                    depth += 1
                    j += 2
                elif src.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    if src[j] == "\n":
                        line += 1
                    j += 1
            i = j
        elif c == '"':
            l0 = line
            j = skip_string(i)
            toks.append(Tok("str", src[i + 1 : j - 1], l0))
            i = j
        elif c in "bcr" and re.match(r"(?:b|c)?r#*\"", src[i:i + 40]):
            l0 = line
            j = i + 1 if c in "bc" else i
            k = skip_raw(j)
            toks.append(Tok("str", "", l0))
            i = k
        elif c in "bc" and src.startswith('"', i + 1):
            l0 = line
            j = skip_string(i + 1)
            toks.append(Tok("str", src[i + 2 : j - 1], l0))
            i = j
        elif c == "b" and src.startswith("'", i + 1):
            j = i + 2
            if src[j] == "\\":
                j += 2
            j = src.index("'", j)
            toks.append(Tok("str", "", line))
            i = j + 1
        elif c == "'":
            if src[i + 1] == "\\":
                j = src.index("'", i + 3)
                toks.append(Tok("str", "", line))
                i = j + 1
            elif i + 2 < n and src[i + 2] == "'":
                toks.append(Tok("str", "", line))
                i += 3
            else:
                m = IDENT_RE.match(src, i + 1)
                if m:
                    toks.append(Tok("lt", "'" + m.group(0), line))
                    i = m.end()
                else:
                    # a non-ASCII char literal
                    j = src.index("'", i + 1)
                    toks.append(Tok("str", "", line))
                    i = j + 1
        elif c == "r" and src.startswith("r#", i) and IDENT_START.match(src, i + 2):
            m = IDENT_RE.match(src, i + 2)
            toks.append(Tok("id", m.group(0), line))
            i = m.end()
        elif IDENT_START.match(c):
            m = IDENT_RE.match(src, i)
            toks.append(Tok("id", m.group(0), line))
            i = m.end()
        elif c.isdigit():
            m = NUM_RE.match(src, i)
            toks.append(Tok("num", m.group(0), line))
            i = m.end()
        elif src.startswith("::", i) or src.startswith("->", i) or src.startswith("=>", i):
            toks.append(Tok("p", src[i : i + 2], line))
            i += 2
        else:
            toks.append(Tok("p", c, line))
            i += 1
    return toks


def match_brackets(toks):
    pairs = {"(": ")", "[": "]", "{": "}"}
    stack, m = [], {}
    for k, t in enumerate(toks):
        if t.kind != "p":
            continue
        if t.text in pairs:
            stack.append(k)
        elif t.text in (")", "]", "}"):
            o = stack.pop()
            if pairs[toks[o].text] != t.text:
                raise SyntaxError(f"bracket mismatch at line {t.line}")
            m[o] = k
    if stack:
        raise SyntaxError("unclosed bracket")
    return m


# ---------------------------------------------------------------- model


class Module:
    def __init__(self, crate, path, file):
        self.crate = crate
        self.path = path  # tuple of names
        self.file = file
        self.defs = {}  # type/trait name -> kind
        self.submods = set()
        self.uses = {}  # name -> segs
        self.globs = []  # segs


MODULES = {}  # (crate, path) -> Module
INHERENT = []  # (crate, modpath, type segs, method, vis, file, line)
TRAIT_IMPLS = []  # dict


def module(crate, path, file):
    key = (crate, path)
    if key not in MODULES:
        MODULES[key] = Module(crate, path, file)
    return MODULES[key]


QUALIFIERS = {"const", "async", "unsafe", "default", "extern"}


class FileParser:
    def __init__(self, crate, file, modpath, dirpath):
        self.crate = crate
        self.file = file
        src = open(file, encoding="utf-8").read()
        self.toks = lex(src)
        self.match = match_brackets(self.toks)
        self.dirpath = dirpath  # where `mod x;` files of this file's module live
        self.items(0, len(self.toks), modpath, dirpath, block=False)

    def t(self, k):
        return self.toks[k].text if k < len(self.toks) else ""

    def is_p(self, k, text):
        return k < len(self.toks) and self.toks[k].kind == "p" and self.toks[k].text == text

    def is_id(self, k, text=None):
        return k < len(self.toks) and self.toks[k].kind == "id" and (text is None or self.toks[k].text == text)

    def skip_to_semi(self, k, end):
        while k < end and not self.is_p(k, ";"):
            if self.is_p(k, "(") or self.is_p(k, "[") or self.is_p(k, "{"):
                k = self.match[k]
            k += 1
        return k + 1

    def skip_angle(self, k):
        # k at '<'; returns index after the matching '>'
        depth = 0
        while True:
            if self.is_p(k, "<"):
                depth += 1
            elif self.is_p(k, ">"):
                depth -= 1
                if depth == 0:
                    return k + 1
            elif self.is_p(k, "(") or self.is_p(k, "["):
                k = self.match[k]
            k += 1

    def visibility(self, k):
        """Returns (vis, next index). vis: None (private), 'pub', 'crate', ('super',), ('in', segs)."""
        if not self.is_id(k, "pub"):
            return None, k
        if self.is_p(k + 1, "("):
            e = self.match[k + 1]
            inner = [t.text for t in self.toks[k + 2 : e]]
            if inner == ["crate"]:
                vis = "crate"
            elif inner == ["super"]:
                vis = ("in", ["super"])
            elif inner == ["self"]:
                vis = None
            elif inner and inner[0] == "in":
                vis = ("in", [x for x in inner[1:] if x != "::"])
            else:
                vis = "pub"  # not a visibility group: `pub (A, B)` tuple field
                return vis, k + 1
            return vis, e + 1
        return "pub", k + 1

    def attrs(self, k, end):
        path_attr = None
        while k < end and self.is_p(k, "#"):
            j = k + 1
            if self.is_p(j, "!"):
                j += 1
            if not self.is_p(j, "["):
                break
            e = self.match[j]
            body = self.toks[j + 1 : e]
            if len(body) == 3 and body[0].text == "path" and body[1].text == "=" and body[2].kind == "str":
                path_attr = body[2].text
            k = e + 1
        return path_attr, k

    def path_tokens(self, k):
        """Reads a type path starting at k (skipping & 'a mut dyn). Returns (segs, next)."""
        while self.is_p(k, "&") or self.toks[k].kind == "lt" or self.is_id(k, "mut") or self.is_id(k, "dyn"):
            k += 1
        segs = []
        if self.is_p(k, "::"):
            k += 1
        while self.is_id(k):
            segs.append(self.t(k))
            k += 1
            if self.is_p(k, "<"):
                k = self.skip_angle(k)
            if self.is_p(k, "::"):
                k += 1
                continue
            break
        return segs, k

    def items(self, k, end, modpath, dirpath, block):
        mod = module(self.crate, modpath, self.file)
        while k < end:
            path_attr, k = self.attrs(k, end)
            if k >= end:
                break
            vis, k = self.visibility(k)
            q = k
            while self.is_id(q) and self.t(q) in QUALIFIERS:
                q += 1
                if self.toks[q].kind == "str":
                    q += 1  # extern "C"
            word = self.t(q) if self.is_id(q) else None
            if word == "mod" and self.is_id(q + 1):
                name = self.t(q + 1)
                mod.submods.add(name)
                if self.is_p(q + 2, ";"):
                    self.load_mod(modpath + (name,), dirpath, name, path_attr)
                    k = q + 3
                elif self.is_p(q + 2, "{"):
                    e = self.match[q + 2]
                    module(self.crate, modpath + (name,), self.file)
                    sub_dir = os.path.join(dirpath, path_attr or name)
                    self.items(q + 3, e, modpath + (name,), sub_dir, block=False)
                    k = e + 1
                else:
                    k = q + 1
            elif word == "use":
                e = self.skip_to_semi(q + 1, end)
                self.use_tree(mod, self.toks[q + 1 : e - 1])
                k = e
            elif word in ("struct", "enum", "union", "trait") and self.is_id(q + 1):
                mod.defs[self.t(q + 1)] = word
                j = q + 2
                while j < end and not self.is_p(j, ";") and not self.is_p(j, "{"):
                    if self.is_p(j, "(") or self.is_p(j, "["):
                        j = self.match[j]
                    j += 1
                k = (self.match[j] + 1) if self.is_p(j, "{") else j + 1
            elif word == "type" and self.is_id(q + 1):
                mod.defs[self.t(q + 1)] = "type"
                k = self.skip_to_semi(q + 1, end)
            elif word == "impl":
                k = self.impl(q, end, mod, modpath)
            elif word == "fn":
                j = q + 1
                while j < end and not self.is_p(j, "{") and not self.is_p(j, ";"):
                    if self.is_p(j, "(") or self.is_p(j, "["):
                        j = self.match[j]
                    elif self.is_p(j, "<"):
                        j = self.skip_angle(j) - 1
                    j += 1
                if self.is_p(j, "{"):
                    e = self.match[j]
                    self.items(j + 1, e, modpath, dirpath, block=True)
                    k = e + 1
                else:
                    k = j + 1
            elif word == "macro_rules":
                j = q + 3
                if self.is_p(j, "{") or self.is_p(j, "(") or self.is_p(j, "["):
                    k = self.match[j] + 1
                else:
                    k = j
            elif word in ("const", "static") or (q > k and word is None):
                k = self.skip_to_semi(q, end)
            elif self.is_id(q) and self.is_p(q + 1, "!") and (
                self.is_p(q + 2, "{") or self.is_p(q + 2, "(") or self.is_p(q + 2, "[")
            ):
                k = self.match[q + 2] + 1
            elif block and (self.is_p(q, "{") or self.is_p(q, "(") or self.is_p(q, "[")):
                e = self.match[q]
                if self.is_p(q, "{"):
                    self.items(q + 1, e, modpath, dirpath, block=True)
                    k = e + 1
                else:
                    k = q + 1  # enter the group: closures in calls hold blocks too
            else:
                k = q + 1

    def use_tree(self, mod, toks, prefix=None):
        prefix = list(prefix or [])
        texts = [t.text for t in toks]
        i = 0
        if texts and texts[0] == "::":
            i = 1
        while i < len(texts):
            x = texts[i]
            if x == "*":
                mod.globs.append(prefix)
                return
            if x == "{":
                depth, j, start = 0, i, i + 1
                items = []
                while j < len(texts):
                    if texts[j] == "{":
                        depth += 1
                    elif texts[j] == "}":
                        depth -= 1
                        if depth == 0:
                            items.append(toks[start:j])
                            break
                    elif texts[j] == "," and depth == 1:
                        items.append(toks[start:j])
                        start = j + 1
                    j += 1
                for it in items:
                    if it:
                        self.use_tree(mod, it, prefix)
                return
            if i + 1 < len(texts) and texts[i + 1] == "::":
                prefix.append(x)
                i += 2
                continue
            # last segment
            alias = x
            if i + 2 < len(texts) and texts[i + 1] == "as":
                alias = texts[i + 2]
            if x == "self":
                full = prefix
                if alias == "self":
                    alias = prefix[-1] if prefix else None
            else:
                full = prefix + [x]
            if alias and alias != "_":
                mod.uses[alias] = full
            return

    def impl(self, q, end, mod, modpath):
        j = q + 1
        generics = set()
        if self.is_p(j, "<"):
            e = self.skip_angle(j)
            depth = 0
            for kk in range(j, e):
                tt = self.toks[kk]
                if tt.text == "<":
                    depth += 1
                elif tt.text == ">":
                    depth -= 1
                elif depth == 1 and tt.kind == "id" and (self.t(kk - 1) in ("<", ",")) and self.t(kk - 1) != "const":
                    generics.add(tt.text)
            j = e
        if self.is_p(j, "!"):
            j += 1
        first, j = self.path_tokens(j)
        trait_segs, self_segs = None, first
        if self.is_id(j, "for"):
            trait_segs = first
            self_segs, j = self.path_tokens(j + 1)
        while j < end and not self.is_p(j, "{"):
            if self.is_p(j, "(") or self.is_p(j, "["):
                j = self.match[j]
            j += 1
        if not self.is_p(j, "{"):
            return j + 1
        e = self.match[j]
        if not self_segs or (len(self_segs) == 1 and self_segs[0] in generics):
            return e + 1
        methods = self.impl_items(j + 1, e)
        line = self.toks[q].line
        if trait_segs is None:
            for name, vis, mline, _ in methods:
                INHERENT.append(dict(crate=self.crate, mod=modpath, type=self_segs, name=name,
                                     vis=vis, file=self.file, line=mline))
        else:
            TRAIT_IMPLS.append(dict(crate=self.crate, mod=modpath, type=self_segs, trait=trait_segs,
                                    file=self.file, line=line, methods=methods, parser=self))
        return e + 1

    def impl_items(self, k, end):
        out = []
        while k < end:
            _, k = self.attrs(k, end)
            if k >= end:
                break
            vis, k = self.visibility(k)
            q = k
            while self.is_id(q) and self.t(q) in QUALIFIERS:
                q += 1
                if self.toks[q].kind == "str":
                    q += 1
            if self.is_id(q, "fn") and self.is_id(q + 1):
                name, line = self.t(q + 1), self.toks[q + 1].line
                j = q + 2
                while j < end and not self.is_p(j, "{") and not self.is_p(j, ";"):
                    if self.is_p(j, "(") or self.is_p(j, "["):
                        j = self.match[j]
                    elif self.is_p(j, "<"):
                        j = self.skip_angle(j) - 1
                    j += 1
                if self.is_p(j, "{"):
                    out.append((name, vis, line, (j + 1, self.match[j])))
                    k = self.match[j] + 1
                else:
                    out.append((name, vis, line, None))
                    k = j + 1
            elif self.is_id(q) and self.is_p(q + 1, "!"):
                k = self.match[q + 2] + 1 if q + 2 in self.match else q + 2
            else:
                k = self.skip_to_semi(q, end)
        return out

    def load_mod(self, modpath, dirpath, name, path_attr):
        if path_attr:
            f = os.path.normpath(os.path.join(os.path.dirname(self.file), path_attr))
            sub_dir = os.path.dirname(f) if os.path.basename(f) == "mod.rs" else os.path.splitext(f)[0]
        else:
            f = os.path.join(dirpath, name + ".rs")
            sub_dir = os.path.join(dirpath, name)
            if not os.path.exists(f):
                f = os.path.join(dirpath, name, "mod.rs")
        if not os.path.exists(f):
            return
        FileParser(self.crate, os.path.normpath(f), modpath, sub_dir)


# ---------------------------------------------------------------- crates

LIB_NAMES = {}  # extern name -> crate id
ROOTS = []  # (crate id, root file)


def package_name(pkg):
    m = re.search(r'^\[package\][^\[]*?^name\s*=\s*"([^"]+)"', open(os.path.join(pkg, "Cargo.toml")).read(), re.M | re.S)
    return m.group(1)


packages = ["."] + sorted(os.path.join("crates", d) for d in os.listdir("crates")
                          if os.path.exists(os.path.join("crates", d, "Cargo.toml")))
for pkg in packages:
    name = package_name(pkg).replace("-", "_")
    lib = os.path.normpath(os.path.join(pkg, "src", "lib.rs"))
    if os.path.exists(lib):
        LIB_NAMES[name] = name
        ROOTS.append((name, lib))
    main = os.path.normpath(os.path.join(pkg, "src", "main.rs"))
    if os.path.exists(main):
        ROOTS.append((f"{name}[bin]", main))
    for sub in ("src/bin", "tests", "benches", "examples"):
        d = os.path.join(pkg, sub)
        if not os.path.isdir(d):
            continue
        for f in sorted(os.listdir(d)):
            p = os.path.normpath(os.path.join(d, f))
            if f.endswith(".rs"):
                ROOTS.append((f"{name}[{sub}/{f}]", p))
            elif os.path.exists(os.path.join(p, "main.rs")):
                ROOTS.append((f"{name}[{sub}/{f}]", os.path.join(p, "main.rs")))

for crate, root in ROOTS:
    FileParser(crate, root, (), os.path.dirname(root))

# ---------------------------------------------------------------- resolution


def lookup(crate, path, name, depth):
    """`name` as seen inside module (crate, path): ('item', crate, path, name) or ('mod', crate, path)."""
    if depth > 30:
        return None
    m = MODULES.get((crate, path))
    if m is None:
        return None
    if name in m.defs:
        return ("item", crate, path, name)
    if name in m.submods:
        return ("mod", crate, path + (name,))
    if name in m.uses:
        return resolve(crate, path, m.uses[name], depth + 1)
    for g in m.globs:
        base = resolve(crate, path, g, depth + 1)
        if base and base[0] == "mod":
            r = lookup(base[1], base[2], name, depth + 1)
            if r:
                return r
    return None


def resolve(crate, path, segs, depth=0):
    if not segs or depth > 30:
        return None
    first, rest = segs[0], list(segs[1:])
    if first == "crate":
        cur = ("mod", crate, ())
    elif first == "self":
        cur = ("mod", crate, path)
    elif first == "super":
        p = path
        while True:
            p = p[:-1]
            if rest and rest[0] == "super":
                rest.pop(0)
                continue
            break
        cur = ("mod", crate, p)
    else:
        cur = lookup(crate, path, first, depth)
        if cur is None and first in LIB_NAMES and LIB_NAMES[first] != crate:
            cur = ("mod", LIB_NAMES[first], ())
    for s in rest:
        if cur is None or cur[0] != "mod":
            return None
        cur = lookup(cur[1], cur[2], s, depth + 1)
    return cur


def visible(vis, def_crate, def_mod, from_crate, from_mod):
    if vis == "pub":
        return True
    if def_crate != from_crate:
        return False
    if vis == "crate":
        return True
    if vis is None:
        scope = def_mod
    else:
        r = resolve(def_crate, def_mod, vis[1])
        if r is None or r[0] != "mod":
            return True  # unknown scope: do not guess
        scope = r[2]
    return from_mod[: len(scope)] == scope


def vis_text(vis):
    if vis is None:
        return "private"
    if vis in ("pub", "crate"):
        return {"pub": "pub", "crate": "pub(crate)"}[vis]
    return "pub(in " + "::".join(vis[1]) + ")"


inherent_by_type = {}
for m in INHERENT:
    r = resolve(m["crate"], m["mod"], m["type"])
    if r and r[0] == "item":
        inherent_by_type.setdefault(r, []).append(m)

findings = []
checked = 0
for imp in TRAIT_IMPLS:
    ident = resolve(imp["crate"], imp["mod"], imp["type"])
    if not ident or ident[0] != "item":
        continue
    p = imp["parser"]
    toks = p.toks
    for name, _vis, mline, body in imp["methods"]:
        if body is None:
            continue
        a, b = body
        for k in range(a, b):
            tk = toks[k]
            form = None
            if (tk.kind == "id" and tk.text == "self" and toks[k - 1].text not in (".", "::")
                    and p.is_p(k + 1, ".") and p.is_id(k + 2, name) and (p.is_p(k + 3, "(") or p.is_p(k + 3, "::"))):
                form = f"self.{name}(..)"
            elif tk.kind == "id" and tk.text == name and p.is_p(k - 1, "::") and not p.is_p(k + 1, "!"):
                segs, j = [], k - 2
                while j >= a and toks[j].kind == "id":
                    segs.insert(0, toks[j].text)
                    if p.is_p(j - 1, "::"):
                        j -= 2
                        continue
                    break
                if not segs or p.is_p(j - 1, ">") or p.is_p(j, ">"):
                    continue
                if segs == ["Self"]:
                    form = f"Self::{name}"
                elif resolve(imp["crate"], imp["mod"], segs) == ident:
                    form = "::".join(segs) + f"::{name}"
            if not form:
                continue
            checked += 1
            cands = [m for m in inherent_by_type.get(ident, []) if m["name"] == name]
            if any(visible(m["vis"], m["crate"], m["mod"], imp["crate"], imp["mod"]) for m in cands):
                continue
            trait = "::".join(imp["trait"])
            ty = "::".join(imp["type"])
            if cands:
                why = "; ".join(f"the inherent method at {m['file']}:{m['line']} is {vis_text(m['vis'])}" for m in cands)
            else:
                why = f"{ty} has no inherent method `{name}`"
            findings.append(f"{p.file}:{tk.line}: in `impl {trait} for {ty}`, `fn {name}` calls `{form}`, "
                            f"which resolves to this same trait method (unbounded recursion): {why}, "
                            f"not visible from {imp['crate']}")

for f in findings:
    print("cross-crate recursion: " + f)
print(f"cross-crate recursion: {checked} delegating calls checked in {len(TRAIT_IMPLS)} trait impls, "
      f"{len(findings)} reach the trait method itself", file=sys.stderr)
sys.exit(1 if findings else 0)
PY
