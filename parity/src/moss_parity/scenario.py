"""Scenario model: YAML steps, variable expansion and value saving."""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml

VAR_RE = re.compile(r"\{([a-z0-9_]+)\}")


class ScenarioError(RuntimeError):
    pass


@dataclass
class Step:
    name: str
    method: str = "GET"
    path: str = ""
    as_: str = "admin"
    auth: str = "bearer"
    headers: dict[str, str] = field(default_factory=dict)
    json: Any = None
    raw: Any = None
    stream: dict[str, Any] | None = None
    save: dict[str, str] = field(default_factory=dict)
    expect_status: Any = None
    expect_status_db: dict[str, Any] = field(default_factory=dict)
    normalize: str | None = None
    numbers: Any = None
    wait: dict[str, Any] | None = None
    wait_jobs: dict[str, Any] | None = None
    sleep: float | None = None
    canonical_sort: str | None = None
    check: list[dict[str, Any]] = field(default_factory=list)
    note: str | None = None

    @classmethod
    def from_dict(cls, raw: dict[str, Any], index: int) -> "Step":
        if not isinstance(raw, dict):
            raise ScenarioError(f"step {index}: not a mapping")
        name = raw.get("name")
        if not name:
            raise ScenarioError(f"step {index}: a name is required")
        known = {
            "name", "method", "path", "as", "auth", "headers", "json", "raw",
            "stream", "save", "expect_status", "expect_status_db", "normalize", "numbers", "wait",
            "wait_jobs", "sleep", "canonical_sort", "check", "note",
        }
        unknown = set(raw) - known
        if unknown:
            raise ScenarioError(f"step {name!r}: unknown keys {sorted(unknown)}")
        return cls(
            name=name,
            method=str(raw.get("method", "GET")).upper(),
            path=raw.get("path", ""),
            as_=raw.get("as", "admin"),
            auth=raw.get("auth", "bearer"),
            headers={str(k): str(v) for k, v in (raw.get("headers") or {}).items()},
            json=raw.get("json"),
            raw=raw.get("raw"),
            stream=raw.get("stream"),
            save={str(k): str(v) for k, v in (raw.get("save") or {}).items()},
            expect_status=raw.get("expect_status"),
            expect_status_db={str(k): v for k, v in (raw.get("expect_status_db") or {}).items()},
            normalize=raw.get("normalize"),
            numbers=raw.get("numbers"),
            wait=raw.get("wait"),
            wait_jobs=raw.get("wait_jobs"),
            sleep=raw.get("sleep"),
            canonical_sort=raw.get("canonical_sort"),
            check=list(raw.get("check") or []),
            note=raw.get("note"),
        )


@dataclass
class Scenario:
    steps: list[Step]
    source: Path | None = None

    @classmethod
    def load(cls, path: Path) -> "Scenario":
        data = yaml.safe_load(path.read_text())
        if not isinstance(data, dict) or "steps" not in data:
            raise ScenarioError(f"{path}: expected a mapping with a steps list")
        steps = [Step.from_dict(item, i) for i, item in enumerate(data["steps"])]
        names = [s.name for s in steps]
        dupes = {n for n in names if names.count(n) > 1}
        if dupes:
            raise ScenarioError(f"{path}: duplicate step names {sorted(dupes)}")
        return cls(steps=steps, source=path)


def expand(value: Any, variables: dict[str, str]) -> Any:
    """Replace {name} in strings, recursively. A bare {name} keeps its type."""
    if isinstance(value, str):
        def repl(match: re.Match[str]) -> str:
            key = match.group(1)
            if key not in variables:
                raise ScenarioError(f"unknown variable {{{key}}}")
            return variables[key]

        return VAR_RE.sub(repl, value)
    if isinstance(value, list):
        return [expand(item, variables) for item in value]
    if isinstance(value, dict):
        return {key: expand(item, variables) for key, item in value.items()}
    return value


def lookup(body: bytes, path: str, *, null_safe: bool = False) -> Any:
    """Resolve a dotted/indexed path into a JSON body, returning the raw node.

    With ``null_safe``, a path through a null node resolves to null instead of
    failing: a wait polls a value that may not be there yet.
    """
    try:
        node = json.loads(body)
    except json.JSONDecodeError as exc:
        raise ScenarioError(f"path {path!r}: body is not JSON: {exc}") from exc
    for part in path.split("."):
        if not part:
            continue
        match = re.fullmatch(r"([^\[]+)((?:\[\d+\])*)", part)
        if not match:
            raise ScenarioError(f"path {path!r}: bad path part {part!r}")
        key, indexes = match.group(1), match.group(2)
        if isinstance(node, list):
            node = node[int(key)]
        elif isinstance(node, dict):
            if key not in node:
                raise ScenarioError(f"path {path!r}: {key!r} missing")
            node = node[key]
        else:
            if null_safe and node is None:
                return None
            raise ScenarioError(f"path {path!r}: {key!r} on a scalar")
        for index in re.findall(r"\[(\d+)\]", indexes):
            node = node[int(index)]
    return node


def extract(body: bytes, source: str) -> str:
    """Read a saved value: ``json:...``, ``header:...``, ``text``, ``lines.first``."""
    if source.startswith("url:dir:"):
        return extract(body, source[len("url:dir:"):]).rsplit("/", 1)[0]
    if source.startswith("url:file:"):
        return extract(body, source[len("url:file:"):]).rsplit("/", 1)[-1]
    if source.startswith("json:"):
        path = source[len("json:"):]
        node = lookup(body, path)
        if node is None:
            raise ScenarioError(f"save {source}: value is null")
        if isinstance(node, bool):
            return "true" if node else "false"
        if isinstance(node, (int, float)):
            return str(node)
        if not isinstance(node, str):
            raise ScenarioError(f"save {source}: value is {type(node).__name__}, not a string")
        return node
    if source == "text":
        return body.decode("utf-8")
    if source == "lines.first":
        for line in body.decode("utf-8").splitlines():
            if line and not line.startswith("#"):
                return line
        raise ScenarioError("save lines.first: no line")
    raise ScenarioError(f"save: unknown source {source!r}")
