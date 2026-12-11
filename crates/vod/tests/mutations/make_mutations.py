#!/usr/bin/env python3
"""Materialise the malformed-MP4 corpus from cases.json using only the stdlib.

Reads the case list from tests/mutations/cases.json and applies each mutation
to a pristine copy of a seed MP4 (default tests/corpus/files/avc_aac.mp4):

    python3 tests/mutations/make_mutations.py \
        --seed tests/corpus/files/avc_aac.mp4 --out /tmp/mutants

Each reproducible case writes <CASE>.mp4 into --out plus a manifest.json with
path + size + sha256 per file and a "skipped" list (name + reason) for cases
that cannot be reproduced locally (ffmpeg re-encodes, atoms the seed lacks).

Mutation primitives mirror reference/nginx-vod-module/test/setup_test_entries.py:
applyPatch (byte patch at atom offset), truncateFile, truncateAtom (with 'padd'
filler), whole-file replacement ('x'*0x5000), and crafted atom streams.
Atom lookup mirrors mp4_utils.getAtom: dotted paths, LAST sibling wins with
fallback to earlier siblings (the reference iterates matches in reverse).
"""

import argparse
import binascii
import hashlib
import json
import os
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
CASES_JSON = os.path.join(HERE, "cases.json")


# --- atom parsing (port of reference test/mp4_utils.py, bytes version) ---

def _is_printable_atom_name(data, start, end):
    if end - start < 8:
        return False
    try:
        name = data[start + 4:start + 8].decode("ascii")
    except UnicodeDecodeError:
        return False
    if not name.isalnum():
        return False
    (size,) = struct.unpack(">L", data[start:start + 4])
    return size <= end - start


def parse_atoms(data, start, end):
    """Return {name: [(pos, header_size, end_pos, children), ...]}."""
    result = {}
    cur = start
    while cur + 8 <= end:
        (size,) = struct.unpack(">L", data[cur:cur + 4])
        try:
            name = data[cur + 4:cur + 8].decode("ascii")
        except UnicodeDecodeError:
            break
        if size == 1:
            if cur + 16 > end:
                break
            (size,) = struct.unpack(">Q", data[cur + 8:cur + 16])
            header_size = 16
        else:
            header_size = 8
            if size == 0:
                size = end - cur
        children = {}
        if _is_printable_atom_name(data, cur + header_size, cur + size):
            children = parse_atoms(data, cur + header_size,
                                   min(cur + size, end))
        result.setdefault(name, []).append(
            (cur, header_size, cur + size, children))
        if size <= 0:
            break
        cur += size
    return result


def _get_atom_internal(parts, base):
    if parts[0] not in base:
        return None
    for atom in reversed(base[parts[0]]):  # last sibling wins, like reference
        if len(parts) == 1:
            return atom
        found = _get_atom_internal(parts[1:], atom[3])
        if found is not None:
            return found
    return None


def get_atom(atoms, path):
    return _get_atom_internal(path.split("."), atoms)


def atom_pos(atoms, path):
    a = get_atom(atoms, path)
    if a is None:
        raise KeyError("atom not found: %s" % path)
    return a[0]


def atom_end(atoms, path):
    a = get_atom(atoms, path)
    if a is None:
        raise KeyError("atom not found: %s" % path)
    return a[2]


def atom_data_pos(atoms, path):
    a = get_atom(atoms, path)
    if a is None:
        raise KeyError("atom not found: %s" % path)
    return a[0] + a[1]


def timescale_offset(atoms):
    return atom_data_pos(atoms, "moov.trak.mdia.mdhd") + 12


# --- primitives (mirror setup_test_entries.py helpers) ---

def apply_patch(data, patches):
    for offset, replacement in patches:
        data = data[:offset] + replacement + data[offset + len(replacement):]
    return data


def truncate_file(data, size):
    return data[:size]


def truncate_atom(data, atoms, path, new_size):
    pos, header_size, end_pos, _ = get_atom(atoms, path)
    if header_size != 8:
        raise ValueError("only supported for atoms with 32 bit size: %s" % path)
    new_end = pos + header_size + new_size
    if new_end + 8 > end_pos:
        raise ValueError("not enough room to create padding atom: %s" % path)
    filler_size = end_pos - new_end
    return (data[:pos] + struct.pack(">L", header_size + new_size) +
            data[pos + 4:new_end] +
            struct.pack(">L", filler_size) + b"padd" +
            data[new_end + 8:])


CRAFTED = {
    "unrecognized_format": lambda: b"x" * 0x5000,
    "moov_read_attempts": lambda: (struct.pack(">L", 0x1008) + b"mdat" +
                                   b"\0" * 0x1000) * 5,
    "no_atom_parsed": lambda: struct.pack(">L", 8) + b"ftyp" +
                              struct.pack(">L", 7) + b"moov",
    "missing_64bit_atom_size": lambda: struct.pack(">L", 8) + b"ftyp" +
                                      struct.pack(">L", 1) + b"moov" +
                                      b"\0" * 7,
    "atom_size_less_than_header": lambda: struct.pack(">L", 8) + b"ftyp" +
                                         struct.pack(">L", 16) + b"moov" +
                                         struct.pack(">L", 7) + b"trak",
    "atom_size_overflow": lambda: struct.pack(">L", 100) + b"ftyp",
}


def resolve_patch(expr, atoms):
    """Resolve an offset_expr from cases.json against the parsed seed atoms."""
    env = {
        "getAtomPos": lambda p: atom_pos(atoms, p),
        "getAtomEndPos": lambda p: atom_end(atoms, p),
        "getAtomDataPos": lambda p: atom_data_pos(atoms, p),
        "getTimeScaleOffset": lambda: timescale_offset(atoms),
    }
    return eval(expr, {"__builtins__": {}}, env)  # noqa: S307 (local tool)


def materialise(case, seed_data, seed_atoms):
    """Return mutant bytes, or raise SkipCase if not locally reproducible."""
    params = case["parameters"]
    op = params["op"]
    if op == "ffmpeg":
        raise SkipCase("requires ffmpeg re-encode (%s); needs the reference "
                       "Kaltura source flavor, not reproducible stdlib-only"
                       % params.get("args", ""))
    if op == "patch":
        patches = []
        for p in params["patches"]:
            try:
                offset = resolve_patch(p["offset_expr"], seed_atoms)
            except KeyError as e:
                raise SkipCase("seed lacks atom for %s (%s)"
                               % (p["offset_expr"], e))
            repl = p.get("replacement", "").encode("ascii")
            if "replacement_hex" in p:
                repl = binascii.unhexlify(p["replacement_hex"])
            patches.append((offset, repl))
        return apply_patch(seed_data, patches)
    if op == "truncate_file":
        try:
            size = resolve_patch(params["size_expr"], seed_atoms)
        except KeyError as e:
            raise SkipCase("seed lacks atom for %s (%s)"
                           % (params["size_expr"], e))
        return truncate_file(seed_data, size)
    if op == "truncate_atom":
        if get_atom(seed_atoms, params["atom"]) is None:
            raise SkipCase("seed lacks atom %s" % params["atom"])
        return truncate_atom(seed_data, seed_atoms, params["atom"],
                             params["new_data_size"])
    if op == "replace_all":
        out = seed_data
        for r in params["replacements"]:
            out = out.replace(r["from"].encode("ascii"),
                              r["to"].encode("ascii"))
        return out
    if op == "crafted":
        return CRAFTED[params["recipe"]]()
    raise ValueError("unknown op: %s" % op)


class SkipCase(Exception):
    pass


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--seed", required=True, help="seed MP4 path")
    ap.add_argument("--out", required=True, help="output directory")
    ap.add_argument("--cases", default=CASES_JSON, help="cases.json path")
    args = ap.parse_args()

    with open(args.cases, encoding="utf-8") as f:
        cases = json.load(f)
    with open(args.seed, "rb") as f:
        seed_data = f.read()
    seed_atoms = parse_atoms(seed_data, 0, len(seed_data))
    if get_atom(seed_atoms, "moov") is None:
        print("error: seed has no moov atom: %s" % args.seed, file=sys.stderr)
        return 1

    os.makedirs(args.out, exist_ok=True)
    produced, skipped = [], []
    for case in cases:
        name = case["name"]
        try:
            mutant = materialise(case, seed_data, seed_atoms)
        except SkipCase as e:
            reason = str(e)
            skipped.append({"name": name, "reason": reason})
            print("SKIP %s: %s" % (name, reason))
            continue
        path = os.path.join(args.out, name + ".mp4")
        with open(path, "wb") as f:
            f.write(mutant)
        produced.append({
            "name": name,
            "path": path,
            "size": len(mutant),
            "sha256": hashlib.sha256(mutant).hexdigest(),
        })
        print("WROTE %s (%d bytes)" % (path, len(mutant)))

    manifest = {
        "seed": os.path.abspath(args.seed),
        "seed_size": len(seed_data),
        "seed_sha256": hashlib.sha256(seed_data).hexdigest(),
        "produced": produced,
        "skipped": skipped,
    }
    manifest_path = os.path.join(args.out, "manifest.json")
    with open(manifest_path, "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
    print("produced %d, skipped %d -> %s"
          % (len(produced), len(skipped), manifest_path))
    return 0


if __name__ == "__main__":
    sys.exit(main())
