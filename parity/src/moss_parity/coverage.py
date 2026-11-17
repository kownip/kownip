"""Coverage: which spec operations and documented status codes a run reached."""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml

METHODS = ("get", "post", "put", "patch", "delete", "head", "options")


@dataclass(frozen=True)
class Operation:
    method: str
    path: str
    operation_id: str
    responses: frozenset[int]


@dataclass
class Coverage:
    reached: dict[tuple[str, str], list[int]] = field(default_factory=dict)
    unknown: list[tuple[str, str, int]] = field(default_factory=list)
    total_ops: int = 0


def load_spec(path: Path) -> list[Operation]:
    spec = yaml.safe_load(path.read_text())
    ops: list[Operation] = []
    for pattern, item in spec["paths"].items():
        for method in METHODS:
            op = item.get(method)
            if not op:
                continue
            codes = frozenset(
                int(code) for code in op.get("responses", {}) if str(code).isdigit()
            )
            ops.append(Operation(method.upper(), pattern, op.get("operationId", ""), codes))
    return ops


def _pattern_regex(pattern: str) -> re.Pattern[str]:
    out = "^"
    for part in pattern.split("/"):
        if not part:
            continue
        if part.startswith("{") and part.endswith("}"):
            name = part[1:-1]
            out += "/" + (".+" if name == "path" else "[^/]+")
        else:
            out += "/" + re.escape(part)
    return re.compile(out + "/?$")


_PATTERNS: dict[tuple[str, str], re.Pattern[str]] = {}


def classify(ops: list[Operation], method: str, path: str) -> Operation | None:
    path = path.split("?", 1)[0]
    if not _PATTERNS:
        for op in ops:
            _PATTERNS[(op.method, op.path)] = _pattern_regex(op.path)
    for op in ops:
        if op.method == method and _PATTERNS[(op.method, op.path)].match(path):
            return op
    return None


def severity(code: int) -> str:
    if code < 400:
        return "success"
    if code in (401, 403):
        return "auth"
    if code == 400:
        return "bad request"
    if code == 404:
        return "not found"
    if code == 409:
        return "conflict"
    if code == 429:
        return "rate limit"
    return "other"


def format_report(spec_ops: list[Operation], steps: list[dict[str, Any]], *, details: bool = False) -> str:
    reached: dict[tuple[str, str], list[int]] = {}
    unknown: list[tuple[str, str, int]] = []
    for step in steps:
        method = step["method"]
        path = step["request"]["path"]
        op = classify(spec_ops, method, path)
        if op is None:
            unknown.append((method, path.split("?", 1)[0], step["status"]))
            continue
        reached.setdefault((op.method, op.path), []).append(step["status"])

    lines: list[str] = []
    missing = [op for op in spec_ops if (op.method, op.path) not in reached]
    lines.append(f"operations reached: {len(spec_ops) - len(missing)}/{len(spec_ops)}")
    for op in missing:
        lines.append(f"  MISSING {op.method:6} {op.path:52} {op.operation_id}")

    no_success = []
    for op in spec_ops:
        got = reached.get((op.method, op.path), [])
        if got and not any(code < 400 for code in got):
            no_success.append((op, sorted(got)))
    if no_success:
        lines.append("operations with no success (2xx/3xx) response:")
        for op, got in no_success:
            lines.append(f"  {op.method:6} {op.path:52} only {got}")

    documented = {(op.method, op.path, code) for op in spec_ops for code in op.responses}
    hit = {
        (op.method, op.path, code)
        for op in spec_ops
        for code in reached.get((op.method, op.path), [])
        if code in op.responses
    }
    lines.append(f"documented status codes reached: {len(hit)}/{len(documented)}")
    by_class: dict[str, list[int]] = {}
    for _method, _path, code in documented - hit:
        by_class.setdefault(severity(code), []).append(code)
    for name in ("auth", "bad request", "not found", "conflict", "rate limit", "other", "success"):
        codes = by_class.get(name)
        if codes:
            lines.append(f"  not reached ({name}): {sorted(set(codes))}")

    if unknown:
        lines.append(f"requests outside the spec: {len(unknown)}")
        for method, path, status in unknown:
            lines.append(f"  {method:6} {path:52} {status}")

    if details:
        lines.append("")
        lines.append(f"{'operation':62} {'reached':28} documented")
        for op in spec_ops:
            got = sorted(set(reached.get((op.method, op.path), [])))
            key = f"{op.method} {op.path}"
            lines.append(
                f"{key:62} {','.join(str(code) for code in got):28} "
                f"{','.join(str(code) for code in sorted(op.responses))}"
            )
    return "\n".join(lines)
