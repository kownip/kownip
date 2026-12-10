#!/usr/bin/env python3
"""The manifest half of the InfiniDysk fence (scripts/check-usenet-boundary.sh).

The boundary script passes the InfiniDysk file list and the test files that
name `infinidysk_testkit` on stdin, one path per line, as `listed <path>` or
`testkit <path>`. This script parses the root Cargo.toml and every
crates/*/Cargo.toml with `tomllib` and fails when:

  - a manifest depends on an InfiniDysk crate (`infinidysk-*`, by its key or
    its `package`) and its crate owns no listed file; for
    `infinidysk-testkit`, owning a test file that names it is enough;
  - `infinidysk-testkit` is a dependency other than a dev-dependency or an
    optional dependency that the crate's `testing` feature turns on;
  - a dependency is renamed from an InfiniDysk crate
    (`nntp = { package = "infinidysk-nntp" }`), so the source scan, which
    looks for `infinidysk_`, would not see its uses (also in the root's
    `[workspace.dependencies]`);
  - a normal dependency (`[dependencies]`, `[build-dependencies]`, their
    `target.*` forms, or `[workspace.dependencies]`) turns on a crate's
    `testing` feature, or a feature other than `testing` turns one on: the
    `testing` APIs (GrabStore::put_state, UsenetHealth::hold_for_test) must
    not reach a product build;
  - a feature other than `testing` names an InfiniDysk crate, or `testing`
    names one other than infinidysk-testkit;
  - a `[patch.<registry>]` entry's `package`, `path` or `git` names an
    InfiniDysk crate and its key does not, or its key names an InfiniDysk
    crate that is neither in `[workspace.dependencies]` nor, as a dependency
    of one, in Cargo.lock;
  - an InfiniDysk name appears anywhere else in a manifest's data, outside
    the root's `[workspace.dependencies]` and `[patch.*]` (fail closed);
  - a manifest does not parse, or a table this script walks has another
    shape than Cargo's (`features` not a list, `[workspace.dependencies]` or
    `target` not a table, ..): an "unknown structure" error.

Needs Python 3.11 or later (`tomllib`); check-usenet-boundary.sh picks such a
python3.

Usage: scripts/check-usenet-manifests.py < list   (from the repo root)
"""

import glob
import os
import re
import sys

try:
    import tomllib
except ModuleNotFoundError:
    print(f"usenet manifests: {sys.executable} has no tomllib (Python 3.11 or later is needed)")
    sys.exit(1)

NAME = re.compile(r"infinidysk[-_]")
TESTKIT = re.compile(r"^infinidysk[-_]testkit$")
DEP_KINDS = ("dependencies", "dev-dependencies", "build-dependencies")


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
    try:
        with open("Cargo.lock", "rb") as f:
            locked = {p.get("name") for p in tomllib.load(f).get("package", []) if isinstance(p, dict)}
    except (tomllib.TOMLDecodeError, OSError) as e:
        print(f"usenet manifests: Cargo.lock does not parse: {e}")
        return 1
    for manifest in manifests:
        if not os.path.isfile(manifest):
            continue
        try:
            with open(manifest, "rb") as f:
                data = tomllib.load(f)
        except (tomllib.TOMLDecodeError, OSError) as e:
            errors.append(f"{manifest}: does not parse: {e}")
            continue
        shape = shape_errors(manifest, data)
        if shape:
            errors += shape
            continue
        errors += check(manifest, data, manifest in listed, manifest in listed or manifest in testkit, locked)
    for e in errors:
        print(f"usenet manifests: {e}")
    return 1 if errors else 0


def dep_tables(data):
    """(where, kind, table) for every dependency table of the package."""
    for kind in DEP_KINDS:
        if isinstance(data.get(kind), dict):
            yield f"[{kind}]", kind, data[kind]
    for target, tdata in (data.get("target") or {}).items():
        for kind in DEP_KINDS:
            if isinstance(tdata, dict) and isinstance(tdata.get(kind), dict):
                yield f"[target.{target!r}.{kind}]", kind, tdata[kind]


def package_of(key, spec):
    """The crate a dependency entry names: its `package`, else its key."""
    if isinstance(spec, dict) and isinstance(spec.get("package"), str):
        return spec["package"]
    return key


def turns_on_testing(spec):
    return isinstance(spec, dict) and "testing" in (spec.get("features") or [])


def strings(value, path=""):
    """(path, text) of every key and string value under `value`."""
    if isinstance(value, dict):
        for k, v in value.items():
            p = f"{path}.{k}" if path else k
            yield p, k
            yield from strings(v, p)
    elif isinstance(value, list):
        for i, v in enumerate(value):
            yield from strings(v, f"{path}[{i}]")
    elif isinstance(value, str):
        yield path, value


def shape_errors(manifest, data):
    """The tables this script walks, checked for Cargo's shapes first, so a
    malformed one is an error and never a traceback or a skip."""
    errors = []

    def bad(where, want):
        errors.append(f"{manifest}: {where}: unknown structure (want {want})")

    def spec_ok(where, spec):
        if isinstance(spec, str):
            return
        if not isinstance(spec, dict):
            return bad(where, "a version string or a table")
        if "features" in spec and not (isinstance(spec["features"], list)
                                       and all(isinstance(f, str) for f in spec["features"])):
            bad(f"{where}.features", "a list of strings")
        for key in ("package", "path", "git", "version"):
            if key in spec and not isinstance(spec[key], str):
                bad(f"{where}.{key}", "a string")
        if "optional" in spec and not isinstance(spec["optional"], bool):
            bad(f"{where}.optional", "true or false")

    def table(where, value, each):
        if not isinstance(value, dict):
            return bad(where, "a table")
        for key, spec in value.items():
            each(f"{where} {key}", spec)

    workspace = data.get("workspace", {})
    if not isinstance(workspace, dict):
        bad("[workspace]", "a table")
    elif "dependencies" in workspace:
        table("[workspace.dependencies]", workspace["dependencies"], spec_ok)
    if "features" in data:
        def feature_ok(where, enables):
            if not (isinstance(enables, list) and all(isinstance(e, str) for e in enables)):
                bad(where, "a list of strings")
        table("[features]", data["features"], feature_ok)
    for kind in DEP_KINDS:
        if kind in data:
            table(f"[{kind}]", data[kind], spec_ok)
    if "target" in data:
        def target_ok(where, tdata):
            if not isinstance(tdata, dict):
                return bad(where, "a table")
            for kind in DEP_KINDS:
                if kind in tdata:
                    table(f"{where}.{kind}", tdata[kind], spec_ok)
        table("[target]", data["target"], target_ok)
    if "patch" in data:
        table("[patch]", data["patch"], lambda where, registry: table(where, registry, spec_ok))
    return errors


def check(manifest, data, owns_listed, owns_testkit, locked):
    errors = []

    workspace_deps = (data.get("workspace") or {}).get("dependencies") or {}
    for key, spec in workspace_deps.items():
        where = f"{manifest}: [workspace.dependencies] {key}"
        pkg = package_of(key, spec)
        if pkg != key and (NAME.search(pkg) or NAME.search(key)):
            errors.append(f"{where}: a renamed InfiniDysk dependency hides it from the source scan")
        if turns_on_testing(spec):
            errors.append(f"{where}: a normal dependency turns on `testing`; enable it only from "
                          f"[dev-dependencies]")

    features = data.get("features") or {}
    for name, enables in features.items():
        enables = [e for e in enables if isinstance(e, str)]
        where = f"{manifest}: [features] {name}"
        if name != "testing" and any(re.fullmatch(r"(?:[\w-]+\??/)?testing", e) for e in enables):
            errors.append(f"{where}: only the `testing` feature may turn on a `testing` feature")
        for e in enables:
            target = re.sub(r"^dep:|[?/].*$", "", e)
            if NAME.search(target) and (name != "testing" or not TESTKIT.match(target)):
                errors.append(f"{where}: only `testing` may turn on an InfiniDysk crate, and only "
                              f"infinidysk-testkit: {e}")

    testkit_optional = []
    for where_t, kind, table in dep_tables(data):
        for key, spec in table.items():
            where = f"{manifest}: {where_t} {key}"
            pkg = package_of(key, spec)
            if kind != "dev-dependencies" and turns_on_testing(spec):
                errors.append(f"{where}: a normal dependency turns on `testing`; enable it only from "
                              f"[dev-dependencies]")
            if not NAME.search(key) and not NAME.search(pkg):
                # Fail closed: no InfiniDysk text inside another entry.
                for path, text in strings(spec):
                    if NAME.search(text):
                        errors.append(f"{where}.{path}: InfiniDysk inside another dependency's entry: {text}")
                continue
            if pkg != key:
                errors.append(f"{where}: a renamed InfiniDysk dependency hides it from the source scan")
                continue
            if TESTKIT.match(pkg):
                if not owns_testkit:
                    errors.append(f"{where}: no file of this crate may use infinidysk_testkit")
                if kind == "dev-dependencies":
                    continue
                if where_t == "[dependencies]" and isinstance(spec, dict) and spec.get("optional") is True:
                    testkit_optional.append((where, key))
                    continue
                errors.append(f"{where}: infinidysk-testkit is a dev-dependency, or optional behind `testing`")
            elif not owns_listed:
                errors.append(f"{where}: no file of this crate is on the InfiniDysk list")

    testing = [e for e in features.get("testing") or [] if isinstance(e, str)]
    for where, key in testkit_optional:
        if f"dep:{key}" not in testing and key not in testing:
            errors.append(f"{where}: optional infinidysk-testkit must be turned on by the `testing` feature")

    # [patch.<registry>]: an entry must say what it patches under its own
    # name, and patch only an InfiniDysk crate that is declared, or that a
    # declared one pulls in (Cargo.lock).
    for registry, entries in (data.get("patch") or {}).items():
        for key, spec in entries.items():
            where = f"{manifest}: [patch.{registry}] {key}"
            sources = [spec.get(k, "") for k in ("package", "path", "git")] if isinstance(spec, dict) else []
            if not NAME.search(key):
                if any(re.search(r"infinidysk", v, re.IGNORECASE) for v in sources):
                    errors.append(f"{where}: patches an InfiniDysk crate under another name")
                continue
            if key not in workspace_deps and key not in locked:
                errors.append(f"{where}: patches an InfiniDysk crate that is not in "
                              f"[workspace.dependencies] or Cargo.lock")

    # Fail closed: an InfiniDysk name anywhere else. The root's workspace
    # dependency declarations (checked above) and its patches pass.
    walked = {"features", "target", "patch", *DEP_KINDS}
    for top, value in data.items():
        if top in walked:
            continue
        if top == "workspace" and isinstance(value, dict):
            value = {k: v for k, v in value.items() if k != "dependencies"}
        for path, text in strings(value, top):
            if NAME.search(text):
                errors.append(f"{manifest}: {path}: InfiniDysk outside a dependency entry: {text}")
    for target, tdata in (data.get("target") or {}).items():
        rest = {k: v for k, v in tdata.items() if k not in DEP_KINDS} if isinstance(tdata, dict) else tdata
        for path, text in strings(rest, f"target.{target}"):
            if NAME.search(text):
                errors.append(f"{manifest}: {path}: InfiniDysk outside a dependency entry: {text}")
    return errors


if __name__ == "__main__":
    sys.exit(main())
