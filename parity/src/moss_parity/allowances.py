"""The approved differences between the Go recording and a replayed answer.

Recordings are never edited, so a difference the orchestrator has approved is
declared here, in `allowances.yaml`, and the replay applies it in `record.py`.
An entry names what it relaxes; nothing else about the response is relaxed.

Three relaxations exist, and the handoff decision that approves each:

- ``substitute-sqlite``: on the named database the request is compared against
  the *SQLite* recording of the same step instead (status, headers and body).
  This is a substitution, not a skip: every byte must still match, just the
  recording it is compared against changes.
- ``ignore-error-message``: for a response whose error code is the named one
  (`invalid_json`), the error message text is blanked in both bodies before
  they are compared. The code, the status and every other key must still
  match, and the `Content-Length` header, which is the length of the relaxed
  message, is not compared for that one response.
- ``header-may-be-added``: the named header may be present in the replay when
  the recording has none (net/http's chunked answers). When both carry it, the
  values must be equal.
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml

RELAXES = {"substitute-sqlite", "ignore-error-message", "header-may-be-added"}
DATABASES = {"any", "sqlite", "postgres"}
MATCH_KEYS = {"steps", "method", "path", "error_code", "header"}
# A reason must cite the handoff decision it rests on.
CITATION = re.compile(r"handoff O\d+|handoff section \d")


class AllowanceError(ValueError):
    """An allowances file that cannot be trusted."""


@dataclass(frozen=True)
class Allowance:
    """One approved difference."""

    id: str
    relaxes: str
    database: str
    reason: str
    steps: tuple[str, ...] = ()
    method: str | None = None
    path: str | None = None
    error_code: str | None = None
    header: str | None = None

    def applies(self, database: str, step: dict[str, Any]) -> bool:
        """Whether this entry covers one recorded step on one database."""
        if self.database != "any" and self.database != database:
            return False
        if self.steps and step.get("name") not in self.steps:
            return False
        if self.method and step.get("method") != self.method:
            return False
        if self.path:
            path = step.get("request", {}).get("path", "")
            if not re.fullmatch(self.path, path):
                return False
        if self.error_code:
            code = _error_code(step)
            if code != self.error_code:
                return False
        return True


@dataclass
class Allowances:
    """The file's entries, and the database the replay ran against."""

    entries: list[Allowance] = field(default_factory=list)
    database: str = "sqlite"

    def substitution(self, step: dict[str, Any]) -> Allowance | None:
        """The entry that makes `step` compare against the SQLite recording."""
        for entry in self.entries:
            if entry.relaxes == "substitute-sqlite" and entry.applies(self.database, step):
                return entry
        return None

    def ignores_error_message(self, step: dict[str, Any]) -> Allowance | None:
        """The entry that blanks this response's error message."""
        for entry in self.entries:
            if entry.relaxes == "ignore-error-message" and entry.applies(
                self.database, step
            ):
                return entry
        return None

    def header_allowance(self, step: dict[str, Any], name: str) -> Allowance | None:
        """The entry that lets `name` be present in the replay and absent in Go."""
        for entry in self.entries:
            if (
                entry.relaxes == "header-may-be-added"
                and entry.header
                and entry.header.lower() == name.lower()
                and entry.applies(self.database, step)
            ):
                return entry
        return None


def _error_code(step: dict[str, Any]) -> str | None:
    body = step.get("body") or {}
    if body.get("kind") != "text":
        return None
    try:
        value = json.loads(body.get("text", ""))
    except json.JSONDecodeError:
        return None
    error = value.get("error") if isinstance(value, dict) else None
    return error.get("code") if isinstance(error, dict) else None


def load(path: Path) -> list[Allowance]:
    """Reads and validates an allowances file."""
    try:
        doc = yaml.safe_load(path.read_text()) or {}
    except OSError as exc:
        raise AllowanceError(f"cannot read {path}: {exc}") from exc
    if not isinstance(doc, dict) or doc.get("version") != 1:
        raise AllowanceError(f"{path}: expected version: 1")
    raw = doc.get("allowances")
    if not isinstance(raw, list):
        raise AllowanceError(f"{path}: allowances must be a list")
    entries: list[Allowance] = []
    seen: set[str] = set()
    for index, item in enumerate(raw, 1):
        where = f"{path}: allowance #{index}"
        if not isinstance(item, dict):
            raise AllowanceError(f"{where} must be a mapping")
        ident = item.get("id")
        if not isinstance(ident, str) or not ident:
            raise AllowanceError(f"{where}: id must be a non-empty string")
        if ident in seen:
            raise AllowanceError(f"{where}: duplicate id {ident!r}")
        seen.add(ident)
        relaxes = item.get("relaxes")
        if relaxes not in RELAXES:
            raise AllowanceError(f"{where}: relaxes must be one of {sorted(RELAXES)}")
        database = item.get("database", "any")
        if database not in DATABASES:
            raise AllowanceError(f"{where}: database must be one of {sorted(DATABASES)}")
        reason = item.get("reason")
        if not isinstance(reason, str) or not CITATION.search(reason):
            raise AllowanceError(f"{where}: reason must cite the handoff decision")
        match = item.get("match") or {}
        if not isinstance(match, dict) or set(match) - MATCH_KEYS:
            raise AllowanceError(f"{where}: match keys must be within {sorted(MATCH_KEYS)}")
        steps = match.get("steps") or ()
        if isinstance(steps, str):
            steps = (steps,)
        if not all(isinstance(step, str) and step for step in steps):
            raise AllowanceError(f"{where}: match.steps must be step names")
        if relaxes == "header-may-be-added" and not match.get("header"):
            raise AllowanceError(f"{where}: header-may-be-added needs match.header")
        if relaxes == "ignore-error-message" and not match.get("error_code"):
            raise AllowanceError(f"{where}: ignore-error-message needs match.error_code")
        entries.append(
            Allowance(
                id=ident,
                relaxes=relaxes,
                database=database,
                reason=reason,
                steps=tuple(steps),
                method=match.get("method"),
                path=match.get("path"),
                error_code=match.get("error_code"),
                header=match.get("header"),
            )
        )
    return entries


def load_for(database: str, path: Path) -> Allowances:
    """The entries for one replay's database."""
    return Allowances(entries=load(path), database=database)
