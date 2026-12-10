#!/usr/bin/env python3
"""The manifest half of the InfiniDysk fence (scripts/check-usenet-boundary.sh).

The boundary script passes the InfiniDysk file list and the test files that
name `infinidysk_testkit` on stdin, one path per line, as `listed <path>` or
`testkit <path>`. This script reads the root Cargo.toml and every
crates/*/Cargo.toml and fails when:

  - a manifest names an `infinidysk-*` crate (or `infinidysk_*`) and its crate
    owns no listed file; for `infinidysk-testkit`, owning a test file that
    names it is enough;
  - `infinidysk-testkit` is a dependency other than a dev-dependency or an
    optional dependency that only the crate's `testing` feature turns on;
  - a dependency is renamed from an InfiniDysk crate
    (`nntp = { package = "infinidysk-nntp" }`), so the source scan, which
    looks for `infinidysk_`, would not see its uses;
  - a normal dependency (`[dependencies]`, `[build-dependencies]`, their
    `target.*` forms, or `[workspace.dependencies]`) turns on a crate's
    `testing` feature, or a feature other than `testing` turns one on: the
    `testing` APIs (GrabStore::put_state, UsenetHealth::hold_for_test) must
    not reach a product build;
  - an InfiniDysk name appears anywhere else in a manifest, outside the
    root's `[workspace.dependencies]` and `[patch.*]` (fail closed).

Not a TOML parser: it reads the manifests line by line (joining a value whose
brackets span lines), which the workspace's manifests follow.

Usage: scripts/check-usenet-manifests.py < list   (from the repo root)
"""

import glob
import os
import re
import sys

NAME = re.compile(r"infinidysk[-_]")
TESTKIT = re.compile(r"infinidysk[-_]testkit")
# `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, and the same
# under `target.'cfg(..)'.`, with an optional `.name` table suffix.
DEP_SECTION = re.compile(
    r"^(?:target\.(?:'[^']*'|\"[^\"]*\"|[^.\]]+)\.)?"
    r"(dependencies|dev-dependencies|build-dependencies)(?:\.(.+))?$"
)


def logical_lines(path):
    """(line number, text) with comments stripped and multi-line values joined."""
    buf, start = "", 0
    with open(path, encoding="utf-8") as f:
        for n, raw in enumerate(f, 1):
            line = re.sub(r"\s#.*$|^#.*$", "", raw.rstrip("\n"))
            if not buf:
                start = n
            buf = f"{buf} {line.strip()}" if buf else line.strip()
            opens = buf.count("[") + buf.count("{")
            closes = buf.count("]") + buf.count("}")
            if opens <= closes or buf.startswith("["):
                if buf:
                    yield start, buf
                buf = ""
    if buf:
        yield start, buf


def owner(path):
    """The manifest of the crate that holds `path`."""
    m = re.match(r"(crates/[^/]+)/", path)
    return f"{m.group(1)}/Cargo.toml" if m else "Cargo.toml"


def main():
    listed, testkit = set(), set()
    for line in sys.stdin:
        kind, _, path = line.strip().partition(" ")
        if kind == "listed":
            listed.add(owner(path))
        elif kind == "testkit":
            testkit.add(owner(path))
        elif line.strip():
            print(f"usenet manifests: bad input line: {line.strip()}")
            return 1

    manifests = ["Cargo.toml"] + sorted(glob.glob("crates/*/Cargo.toml"))
    errors = []
    for manifest in manifests:
        if not os.path.isfile(manifest):
            continue
        errors += check(manifest, manifest in listed, manifest in listed or manifest in testkit)
    for e in errors:
        print(f"usenet manifests: {e}")
    return 1 if errors else 0


def check(manifest, owns_listed, owns_testkit):
    errors = []
    section = ""
    features = {}  # feature name -> (line, value)
    testkit_optional = None  # line of an optional normal testkit dependency
    for n, text in logical_lines(manifest):
        where = f"{manifest}:{n}"
        header = re.match(r"^\[\[?\s*([^\]]+?)\s*\]\]?$", text)
        if header:
            section = header.group(1)
            if NAME.search(section) and not section.startswith("patch."):
                errors.append(f"{where}: InfiniDysk in a section name: {text}")
            continue
        key, eq, value = text.partition("=")
        key, value = key.strip(), value.strip()
        if not eq:
            if NAME.search(text):
                errors.append(f"{where}: InfiniDysk outside a dependency entry: {text}")
            continue

        if re.search(r"package\s*=\s*\"infinidysk[-_]", text):
            errors.append(f"{where}: a renamed InfiniDysk dependency hides it from the source scan: {text}")

        dep = DEP_SECTION.match(section)
        workspace_deps = section == "workspace.dependencies"
        normal = workspace_deps or (dep and dep.group(1) != "dev-dependencies")
        # `name.workspace = true` / `name = {..}`, or a `[dependencies.name]` table.
        dep_name = (dep.group(2) if dep and dep.group(2) else key.split(".")[0]).strip("\"'")

        if (dep or workspace_deps) and normal and re.search(r"\bfeatures\b[^=]*=\s*\[[^\]]*\"testing\"", text):
            errors.append(f"{where}: a normal dependency turns on `testing`; enable it only from [dev-dependencies]: {text}")

        if section == "features":
            features[key] = (n, value)
            if key != "testing" and re.search(r"\"(?:[\w-]+\??/)?testing\"", value):
                errors.append(f"{where}: only the `testing` feature may turn on a `testing` feature: {text}")
            if NAME.search(value) and (key != "testing" or NAME.search(TESTKIT.sub("", value))):
                errors.append(f"{where}: only `testing` may turn on an InfiniDysk crate, and only infinidysk-testkit: {text}")
            continue

        if workspace_deps or section.startswith("patch."):
            continue  # declarations; a crate's own entries are checked below
        if not NAME.search(text):
            continue
        if not dep:
            errors.append(f"{where}: InfiniDysk outside a dependency entry: {text}")
            continue
        if TESTKIT.search(dep_name):
            if not owns_testkit:
                errors.append(f"{where}: no file of this crate may use infinidysk_testkit: {text}")
            if dep.group(1) == "dev-dependencies":
                continue
            if dep.group(1) == "dependencies" and re.search(r"\boptional\s*=\s*true\b", text):
                testkit_optional = n
                continue
            errors.append(f"{where}: infinidysk-testkit is a dev-dependency, or optional behind `testing`: {text}")
        elif not NAME.search(dep_name):
            errors.append(f"{where}: InfiniDysk named by a dependency of another name: {text}")
        elif not owns_listed:
            errors.append(f"{where}: no file of this crate is on the InfiniDysk list: {text}")

    if testkit_optional is not None:
        testing = features.get("testing", (0, ""))[1]
        if not TESTKIT.search(testing):
            errors.append(f"{manifest}:{testkit_optional}: optional infinidysk-testkit must be turned on by the `testing` feature")
    return errors


if __name__ == "__main__":
    sys.exit(main())
