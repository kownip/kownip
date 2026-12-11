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
# `use` imports, glob imports and `type` aliases, and resolves type paths the
# way rustc does for workspace types. Crate names come from each package's
# Cargo dependencies, renames (`x = { package = "moss-y" }`) included. For each
# `impl Trait for T` where T is a workspace type, and each method `fn n` of it,
# it finds calls in that method's own body of the forms `self.n(..)`,
# `Self::n`, `<path to T>::n` (turbofish arguments allowed), `<T>::n` and
# `<T as Trait>::n`. A call through the impl's own trait is the trait method
# itself and fails. Any other such call must reach an inherent method `n` of T
# (from any `impl T` block) whose visibility includes the impl's module: `pub`
# from anywhere; `pub(crate)` from the same crate; `pub(super)`, `pub(in ..)`
# and private from inside their module (a scope that does not resolve counts
# as not visible). If none does, the call reaches the trait method: it fails
# and prints the call, the inherent methods found and their visibility.
#
# It fails closed: a `mod x;` whose file is missing is an error unless a
# platform `cfg` guards it, and so is an impl whose type does not resolve to
# an item: a workspace path (`crate::..`, `moss_x::..`), a module, or a bare
# name that is not an item, an import, a generic parameter or a std name.
# Types a macro defines under a literal name count as items of the module
# that holds the macro call (see below for macro_rules! bodies). Items in const and static initializers are walked
# like fn bodies. Trait impls in `macro_rules!` bodies and in macro calls are
# not resolved: one whose method calls a method of its own name fails, the
# others are listed on stderr as not checked. A qualified call through a
# trait path into the workspace that does not resolve is an error; through a
# trait outside the workspace, or a bare name that cannot be placed, it is
# listed on stderr; through a path that resolves to a module, it is an error.
#
# Types from outside the workspace (std, sqlx, ..) are listed on stderr as not
# checked, and blanket impls over a generic parameter are skipped: their
# inherent methods are not in the tree. A type path that resolves to any
# other kind of name, or that starts with a local name (an import, alias,
# item or module) and does not resolve, is an error. A type a macro_rules!
# body defines under a literal name counts only if the macro is invoked in
# its own module, and a macro def that collides with another def is an error.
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
        self.aliases = {}  # `type` alias name -> target segs


MODULES = {}  # (crate, path) -> Module
INHERENT = []  # (crate, modpath, type segs, method, vis, file, line)
TRAIT_IMPLS = []  # dict
ERRORS = []  # what the parser could not check: each fails the run
MACRO_IMPLS = []  # trait impls inside macro_rules! bodies (not resolved)
MACRO_DEFS = []  # types a macro defines under a literal name (placed after parsing)
INVOKED = set()  # (crate, modpath, macro name) of each item-position macro call


def module(crate, path, file):
    key = (crate, path)
    if key not in MODULES:
        MODULES[key] = Module(crate, path, file)
    return MODULES[key]


PLATFORM_CFG = re.compile(r"\b(target_os|target_family|target_arch|target_env|target_vendor|unix|windows)\b")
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
        self.last_cfg = []  # the `cfg(..)` attributes of the item that follows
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
            if body and body[0].text == "cfg":
                self.last_cfg.append(" ".join(t.text for t in body))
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
                    self.load_mod(modpath + (name,), dirpath, name, path_attr,
                                  self.toks[q].line, list(self.last_cfg))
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
                name = self.t(q + 1)
                mod.defs[name] = "type"
                j = q + 2
                if self.is_p(j, "<"):
                    j = self.skip_angle(j)
                if self.is_p(j, "="):
                    target, _ = self.path_tokens(j + 1)
                    if target:
                        mod.aliases[name] = target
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
                    self.macro_impls(j + 1, self.match[j], f"macro_rules! {self.t(q + 2)}", mod,
                                     rules=self.t(q + 2))
                    k = self.match[j] + 1
                else:
                    k = j
            elif word in ("const", "static"):
                # The initializer may hold items (`const _: () = { impl .. };`):
                # walk its blocks the way fn bodies are walked.
                e = self.skip_to_semi(q, end)
                j = q + 1
                while j < e - 1:
                    if self.is_p(j, "{"):
                        self.items(j + 1, self.match[j], modpath, dirpath, block=True)
                        j = self.match[j]
                    elif self.is_p(j, "(") or self.is_p(j, "["):
                        self.items(j + 1, self.match[j], modpath, dirpath, block=True)
                        j = self.match[j]
                    j += 1
                k = e
            elif q > k and word is None:
                k = self.skip_to_semi(q, end)
            elif self.is_id(q) and self.is_p(q + 1, "!") and (
                self.is_p(q + 2, "{") or self.is_p(q + 2, "(") or self.is_p(q + 2, "[")
            ):
                INVOKED.add((self.crate, modpath, self.t(q)))
                self.macro_impls(q + 3, self.match[q + 2], f"the {self.t(q)}! call", mod)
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

    def macro_impls(self, k, end, macro, mod=None, rules=None):
        """Records the trait impls in a macro_rules! body or a macro call's
        tokens. Their types may be metavariables or the macro's own output, so
        they are not resolved: a method that calls a method
        of its own name (`self.n(..)`, `X::n`) is a finding, the rest are
        listed as not checked.

        A type the tokens define under a literal name (`pub enum ErrorCode`,
        not `$name`) becomes a def of `mod` after parsing (place_macro_defs),
        so impls written for it outside the macro resolve: for a macro call,
        `mod` is the call's module; for a `macro_rules!` body (`rules` is its
        name), `mod` holds the macro, and the def is placed only if the macro
        is invoked in that same module. A macro invoked only elsewhere puts
        the type there instead; an impl for it then does not resolve and is an
        error, never a skip."""
        if mod is not None:
            for i in range(k, end - 1):
                if (self.t(i) in ("struct", "enum", "union", "trait") and self.is_id(i + 1)
                        and not self.is_p(i - 1, "$")):
                    MACRO_DEFS.append(dict(mod=mod, name=self.t(i + 1), kind=self.t(i), rules=rules,
                                           macro=macro, file=self.file, line=self.toks[i].line))
        def name_at(i):
            if self.is_p(i, "$") and self.is_id(i + 1):
                return "$" + self.t(i + 1), i + 2
            if self.is_id(i):
                return self.t(i), i + 1
            return None, i

        def calls(a, b, name):
            for i in range(a, b):
                n, after = (None, i)
                if self.is_p(i, ".") or self.is_p(i, "::"):
                    n, after = name_at(i + 1)
                if n == name and (self.is_p(after, "(") or self.is_p(after, "::")):
                    if self.is_p(i, "::") or (self.is_id(i - 1, "self") and not self.is_p(i - 2, ".")):
                        return True
            return False

        while k < end:
            if self.is_id(k, "impl") and not self.is_p(k - 1, "$"):
                j = k + 1
                while j < end and not self.is_p(j, "{") and not self.is_p(j, ";"):
                    if self.is_p(j, "(") or self.is_p(j, "["):
                        j = self.match[j]
                    j += 1
                if not self.is_p(j, "{"):
                    k = j + 1
                    continue
                header = " ".join(t.text for t in self.toks[k + 1 : j])
                body_end = self.match[j]
                if any(self.is_id(x, "for") for x in range(k + 1, j)):
                    forwards = []
                    i = j + 1
                    while i < body_end:
                        if self.is_id(i, "fn"):
                            n, after = name_at(i + 1)
                            b = after
                            while b < body_end and not self.is_p(b, "{") and not self.is_p(b, ";"):
                                if self.is_p(b, "(") or self.is_p(b, "["):
                                    b = self.match[b]
                                b += 1
                            if n and self.is_p(b, "{"):
                                if calls(b + 1, self.match[b], n):
                                    forwards.append(n)
                                i = self.match[b] + 1
                                continue
                        i += 1
                    MACRO_IMPLS.append(dict(file=self.file, line=self.toks[k].line, macro=macro,
                                            header=header, forwards=forwards))
                k = body_end + 1
                continue
            k += 1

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
                if q + 2 in self.match:
                    self.macro_impls(q + 3, self.match[q + 2], f"the {self.t(q)}! call")
                k = self.match[q + 2] + 1 if q + 2 in self.match else q + 2
            else:
                k = self.skip_to_semi(q, end)
        return out

    def load_mod(self, modpath, dirpath, name, path_attr, line, cfgs):
        if path_attr:
            f = os.path.normpath(os.path.join(os.path.dirname(self.file), path_attr))
            sub_dir = os.path.dirname(f) if os.path.basename(f) == "mod.rs" else os.path.splitext(f)[0]
        else:
            f = os.path.join(dirpath, name + ".rs")
            sub_dir = os.path.join(dirpath, name)
            if not os.path.exists(f):
                f = os.path.join(dirpath, name, "mod.rs")
        if not os.path.exists(f):
            # A module for another platform may have no file here; any other
            # missing module would leave its subtree unchecked.
            if not any(PLATFORM_CFG.search(c) for c in cfgs):
                ERRORS.append(f"{self.file}:{line}: `mod {name};` has no file (looked for {f}); "
                              f"its code cannot be checked")
            return
        FileParser(self.crate, os.path.normpath(f), modpath, sub_dir)


# ---------------------------------------------------------------- crates

EXTERN = {}  # package dir -> {extern name: lib crate id} (its dependencies and its own lib)
OUTSIDE = {}  # package dir -> extern names of its dependencies outside the workspace, and std
PKG_OF = {}  # crate id -> package dir
ROOTS = []  # (crate id, root file)


def toml_deps(text, sections):
    """{dependency key: package name} of the dependency tables named by
    `sections` (a predicate on the table header), from a Cargo manifest.
    Enough TOML for moss's manifests: `key = ..` lines with inline tables,
    and dotted `key.workspace = true`."""
    deps, cur = {}, None
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip() if not raw.strip().startswith("#") else ""
        if not line:
            continue
        m = re.match(r"^\[(.+)\]$", line)
        if m:
            cur = m.group(1).strip()
            continue
        if cur is None or not sections(cur):
            continue
        m = re.match(r'^([A-Za-z0-9_-]+)(\.[A-Za-z0-9_.-]+)?\s*=\s*(.*)$', line)
        if not m:
            continue
        key, rest = m.group(1), m.group(3)
        pm = re.search(r'\bpackage\s*=\s*"([^"]+)"', rest)
        deps[key] = dict(package=pm.group(1) if pm else None,
                         workspace=bool(m.group(2) == ".workspace" or re.search(r"\bworkspace\s*=\s*true", rest)))
    return deps


def package_name(pkg):
    m = re.search(r'^\[package\][^\[]*?^name\s*=\s*"([^"]+)"', open(os.path.join(pkg, "Cargo.toml")).read(), re.M | re.S)
    return m.group(1)


packages = ["."] + sorted(os.path.join("crates", d) for d in os.listdir("crates")
                          if os.path.exists(os.path.join("crates", d, "Cargo.toml")))
LIB_OF_PACKAGE = {}  # package name -> lib crate id
for pkg in packages:
    if os.path.exists(os.path.join(pkg, "src", "lib.rs")):
        LIB_OF_PACKAGE[package_name(pkg)] = package_name(pkg).replace("-", "_")
WORKSPACE_DEPS = toml_deps(open("Cargo.toml").read(), lambda h: h == "workspace.dependencies")
DEP_TABLE = re.compile(r"^(target\..+\.)?(dev-|build-)?dependencies$")
for pkg in packages:
    pname = package_name(pkg)
    name = pname.replace("-", "_")
    ext = {}
    outside = {"std", "core", "alloc"}
    if name in LIB_OF_PACKAGE.values():
        ext[name] = name  # bins, tests, benches and examples name their own lib
    for key, dep in toml_deps(open(os.path.join(pkg, "Cargo.toml")).read(), DEP_TABLE.match).items():
        package = dep["package"]
        if package is None and dep["workspace"] and key in WORKSPACE_DEPS:
            package = WORKSPACE_DEPS[key]["package"]
        package = package or key
        if package in LIB_OF_PACKAGE:
            ext[key.replace("-", "_")] = LIB_OF_PACKAGE[package]
        else:
            outside.add(key.replace("-", "_"))
    EXTERN[pkg] = ext
    OUTSIDE[pkg] = outside
    lib = os.path.normpath(os.path.join(pkg, "src", "lib.rs"))
    if os.path.exists(lib):
        ROOTS.append((name, lib))
        PKG_OF[name] = pkg
    main = os.path.normpath(os.path.join(pkg, "src", "main.rs"))
    if os.path.exists(main):
        ROOTS.append((f"{name}[bin]", main))
        PKG_OF[f"{name}[bin]"] = pkg
    for sub in ("src/bin", "tests", "benches", "examples"):
        d = os.path.join(pkg, sub)
        if not os.path.isdir(d):
            continue
        for f in sorted(os.listdir(d)):
            p = os.path.normpath(os.path.join(d, f))
            if f.endswith(".rs"):
                ROOTS.append((f"{name}[{sub}/{f}]", p))
                PKG_OF[f"{name}[{sub}/{f}]"] = pkg
            elif os.path.exists(os.path.join(p, "main.rs")):
                ROOTS.append((f"{name}[{sub}/{f}]", os.path.join(p, "main.rs")))
                PKG_OF[f"{name}[{sub}/{f}]"] = pkg

for crate, root in ROOTS:
    FileParser(crate, root, (), os.path.dirname(root))


def place_macro_defs():
    """Adds the macro-defined types (FileParser.macro_impls) to their modules,
    once every real def is known. A macro def with the name of a real def of
    the same module, or of a def from another macro, is an error: one of the
    two would hide the other from resolution."""
    placed = {}  # (crate, modpath, name) -> the def that placed it
    for d in MACRO_DEFS:
        mod = d["mod"]
        if d["rules"] is not None and (mod.crate, mod.path, d["rules"]) not in INVOKED:
            continue  # its type lands where the macro is invoked
        key = (mod.crate, mod.path, d["name"])
        where = f"{d['file']}:{d['line']}: `{d['kind']} {d['name']}` in {d['macro']}"
        prev = placed.get(key)
        if prev is not None:
            if (prev["file"], prev["line"]) != (d["file"], d["line"]):
                ERRORS.append(f"{where}: the macro def collides with another macro def at "
                              f"{prev['file']}:{prev['line']}, so impls for it cannot be placed")
            continue
        if d["name"] in mod.defs:
            ERRORS.append(f"{where}: the macro def collides with a real def of the same name in "
                          f"{'::'.join((mod.crate,) + mod.path)}, so impls for it cannot be placed")
            continue
        placed[key] = d
        mod.defs[d["name"]] = d["kind"]


place_macro_defs()

# ---------------------------------------------------------------- resolution


def lookup(crate, path, name, seen):
    """`name` as seen inside module (crate, path): ('item', crate, path, name) or ('mod', crate, path).

    `seen` holds the answers of one query. A name that is still being looked up
    counts as not found there, so modules that glob-import each other end, and
    a name that none of them has costs one visit per module."""
    key = (crate, path, name)
    if key not in seen:
        seen[key] = None
        seen[key] = find(crate, path, name, seen)
    return seen[key]


def find(crate, path, name, seen):
    m = MODULES.get((crate, path))
    if m is None:
        return None
    if name in m.defs:
        if name in m.aliases:
            # `type S = Store;`: S is Store (None when the target is not a
            # workspace type).
            return resolve(crate, path, m.aliases[name], seen)
        return ("item", crate, path, name)
    if name in m.submods:
        return ("mod", crate, path + (name,))
    if name in m.uses:
        return resolve(crate, path, m.uses[name], seen)
    for g in m.globs:
        base = resolve(crate, path, g, seen)
        if base and base[0] == "mod":
            r = lookup(base[1], base[2], name, seen)
            if r:
                return r
    return None


def resolve(crate, path, segs, seen=None):
    if not segs:
        return None
    if seen is None:
        seen = {}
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
        cur = lookup(crate, path, first, seen)
        ext = EXTERN[PKG_OF[crate]]
        if cur is None and first in ext and ext[first] != crate:
            cur = ("mod", ext[first], ())
        if cur is None and first in OUTSIDE[PKG_OF[crate]]:
            return ("extern", first)  # a type of a crate outside the workspace
    for s in rest:
        if cur is None or cur[0] != "mod":
            return None
        cur = lookup(cur[1], cur[2], s, seen)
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
            return False  # a scope that cannot be resolved counts as not visible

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

def path_before(p, j, a):
    """The path that ends at token j (an identifier, or the `>` of turbofish
    arguments): (segs, index of its first token)."""
    segs = []
    while j >= a:
        if p.is_p(j, ">"):
            # `Store::<T>`: skip the generic arguments.
            depth, o = 0, j
            while o >= a:
                if p.is_p(o, ">"):
                    depth += 1
                elif p.is_p(o, "<"):
                    depth -= 1
                    if depth == 0:
                        break
                o -= 1
            if o < a or not p.is_p(o - 1, "::"):
                return None, j
            j = o - 2
            continue
        if p.toks[j].kind != "id":
            break
        segs.insert(0, p.toks[j].text)
        if p.is_p(j - 1, "::"):
            j -= 2
            continue
        return segs, j
    return (segs or None), j + 1


def call_form(p, k, a, name):
    """How the token k (the method name) is called: ('self',), ('path', segs),
    ('qualified', type segs, trait segs or None), or None."""
    toks = p.toks
    tk = toks[k]
    if tk.kind != "id" or tk.text != name:
        return None
    nxt_call = p.is_p(k + 1, "(") or p.is_p(k + 1, "::")
    if (p.is_p(k - 1, ".") and p.is_id(k - 2, "self") and not p.is_p(k - 3, ".")
            and not p.is_p(k - 3, "::") and nxt_call):
        return ("self",)
    if not p.is_p(k - 1, "::") or p.is_p(k + 1, "!"):
        return None
    j = k - 2
    if p.is_p(j, ">"):
        # `<T>::n`, `<T as Trait>::n` (a qualified path), or `T::<A>::n`.
        depth, o = 0, j
        while o >= a:
            if p.is_p(o, ">"):
                depth += 1
            elif p.is_p(o, "<"):
                depth -= 1
                if depth == 0:
                    break
            o -= 1
        if o < a:
            return None
        if not p.is_p(o - 1, "::"):
            inner = list(range(o + 1, j))
            split = next((x for x in inner if p.is_id(x, "as")), None)
            ty_end = (split - 1) if split is not None else j - 1
            ty, start = path_before(p, ty_end, o + 1)
            if ty is None or start != o + 1:
                return None
            trait = None
            if split is not None:
                trait, tstart = path_before(p, j - 1, split + 1)
                if trait is None or tstart != split + 1:
                    return None
            return ("qualified", ty, trait)
    segs, _ = path_before(p, j, a)
    if not segs:
        return None
    return ("path", segs)


# Names a bare impl type may have without being a workspace item: primitives
# and the std prelude.
PRELUDE = {
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128",
    "isize", "f32", "f64", "String", "Vec", "Option", "Result", "Box", "Self",
}


def workspace_path(crate, segs):
    """True when `segs` starts in the workspace: `crate`, `self`, `super` or a workspace crate."""
    return segs[0] in ("crate", "self", "super") or segs[0] in EXTERN[PKG_OF[crate]]


def local_name(crate, path, name):
    """True when `name` is declared in module (crate, path): an item, alias,
    module or import, also through a glob import of a workspace module."""
    m = MODULES.get((crate, path))
    if m is None:
        return False
    if name in m.defs or name in m.submods or name in m.uses or name in m.aliases:
        return True
    return lookup(crate, path, name, {}) is not None


findings = []
checked = 0
for imp in TRAIT_IMPLS:
    ident = resolve(imp["crate"], imp["mod"], imp["type"])
    if not ident or ident[0] != "item":
        segs = imp["type"]
        where = f"{imp['parser'].file}:{imp['line']}: `impl {'::'.join(imp['trait'])} for {'::'.join(segs)}`"
        if ident is not None and ident[0] == "mod":
            ERRORS.append(f"{where}: the type resolves to a module, not an item, so the impl cannot be checked")
        elif ident is not None and ident[0] == "extern":
            # A type of a crate outside the workspace (also through a
            # workspace re-export): its inherent methods are not in the tree.
            print(f"cross-crate recursion: note: not checked (type outside the workspace): {where}",
                  file=sys.stderr)
        elif ident is not None:
            ERRORS.append(f"{where}: the type resolves to a `{ident[0]}`, neither an item nor a module, so "
                          f"the impl cannot be checked")
        elif ident is None and len(segs) > 1 and local_name(imp["crate"], imp["mod"], segs[0]):
            # `use crate::a as x; impl T for x::Ty`: the first segment is a
            # local import, alias, item or module, so the path is in reach of
            # the parser; that it does not resolve means the parser missed
            # something.
            ERRORS.append(f"{where}: the type's first segment `{segs[0]}` is a local name, but the path "
                          f"does not resolve, so the impl cannot be checked")
        elif ident is None and workspace_path(imp["crate"], segs):
            # A path into the workspace that does not resolve: the parser
            # missed something, and this impl would go unchecked.
            ERRORS.append(f"{where}: the type names a workspace path that does not resolve, so the impl "
                          f"cannot be checked")
        elif ident is None and len(segs) == 1 and segs[0] not in PRELUDE:
            # Generic parameters of the impl were skipped by the parser; a bare
            # name left over should be an item of this module or an import.
            ERRORS.append(f"{where}: the type `{segs[0]}` is not an item, an import, a generic parameter "
                          f"or a std name, so the impl cannot be checked")
        continue
    trait_ident = resolve(imp["crate"], imp["mod"], imp["trait"])
    p = imp["parser"]
    toks = p.toks
    trait = "::".join(imp["trait"])
    ty = "::".join(imp["type"])

    def is_self_type(segs):
        return segs == ["Self"] or resolve(imp["crate"], imp["mod"], segs) == ident

    for name, _vis, mline, body in imp["methods"]:
        if body is None:
            continue
        a, b = body
        for k in range(a, b):
            c = call_form(p, k, a, name)
            if c is None:
                continue
            line = toks[k].line
            if c[0] == "self":
                form = f"self.{name}(..)"
            elif c[0] == "path":
                if not is_self_type(c[1]):
                    continue
                form = "::".join(c[1]) + f"::{name}"
            else:
                _, qty, qtrait = c
                if not is_self_type(qty):
                    continue
                if qtrait is not None:
                    checked += 1
                    qident = resolve(imp["crate"], imp["mod"], qtrait)
                    call = f"{p.file}:{line}: `<{'::'.join(qty)} as {'::'.join(qtrait)}>::{name}` in `impl {trait} for {ty}`"
                    unplaced = [(t, i) for t, i in ((qtrait, qident), (imp["trait"], trait_ident))
                                if i is None or i[0] != "item"]
                    if any(i is None and workspace_path(imp["crate"], t) for t, i in unplaced):
                        ERRORS.append(f"{call}: a trait path into the workspace does not resolve, so the "
                                      f"call cannot be checked")
                    elif any(i is not None and i[0] == "mod" for _, i in unplaced):
                        ERRORS.append(f"{call}: a trait path resolves to a module, not a trait, so the "
                                      f"call cannot be checked")
                    elif unplaced:
                        # Outside the workspace, or a bare name that cannot be
                        # placed: not a cross-crate question, but say so.
                        print(f"cross-crate recursion: note: not checked (trait outside the workspace or "
                              f"not placed): {call}", file=sys.stderr)
                    elif qident == trait_ident:
                        findings.append(f"{p.file}:{line}: in `impl {trait} for {ty}`, `fn {name}` calls "
                                        f"`<{'::'.join(qty)} as {'::'.join(qtrait)}>::{name}`: this same "
                                        f"trait method (unbounded recursion)")
                    continue
                form = f"<{'::'.join(qty)}>::{name}"
            checked += 1
            cands = [m for m in inherent_by_type.get(ident, []) if m["name"] == name]
            if any(visible(m["vis"], m["crate"], m["mod"], imp["crate"], imp["mod"]) for m in cands):
                continue
            if cands:
                why = "; ".join(f"the inherent method at {m['file']}:{m['line']} is {vis_text(m['vis'])}" for m in cands)
            else:
                why = f"{ty} has no inherent method `{name}`"
            findings.append(f"{p.file}:{line}: in `impl {trait} for {ty}`, `fn {name}` calls `{form}`, "
                            f"which resolves to this same trait method (unbounded recursion): {why}, "
                            f"not visible from {imp['crate']}")

for m in MACRO_IMPLS:
    where = f"{m['file']}:{m['line']}: `impl {m['header']}` in {m['macro']}"
    if m["forwards"]:
        findings.append(f"{where}: macro-generated, so a call of a method of the same name "
                        f"({', '.join(m['forwards'])}) cannot be resolved; call the inherent method by "
                        f"a path the check can follow, or name the trait")
    else:
        print(f"cross-crate recursion: note: not checked (macro-generated, forwards by no name): {where}",
              file=sys.stderr)

for f in ERRORS + findings:
    print("cross-crate recursion: " + f)
print(f"cross-crate recursion: {checked} delegating calls checked in {len(TRAIT_IMPLS)} trait impls, "
      f"{len(findings)} reach the trait method itself, {len(MACRO_IMPLS)} macro-generated impls, "
      f"{len(ERRORS)} errors", file=sys.stderr)
sys.exit(1 if findings or ERRORS else 0)
PY
