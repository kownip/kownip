"""Recording files, comparison and the readable diff."""

from __future__ import annotations

import difflib
import json
from collections import Counter
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path
from typing import Any

from .allowances import Allowances

RECORDING_FILE = "recording.json"
RECORDING_VERSION = 1


def save_recording(path: Path, result, *, meta: dict[str, Any]) -> Path:
    path.mkdir(parents=True, exist_ok=True)
    doc = {
        "version": RECORDING_VERSION,
        "meta": {
            "started_at": result.started_at.isoformat(),
            "finished_at": result.finished_at.isoformat(),
            "requests": len(result.steps),
            **meta,
        },
        "steps": result.steps,
    }
    out = path / RECORDING_FILE
    out.write_text(json.dumps(doc, indent=1, ensure_ascii=False) + "\n")
    return out


def load_recording(path: Path) -> dict[str, Any]:
    file = path / RECORDING_FILE if path.is_dir() else path
    return json.loads(file.read_text())


@dataclass
class StepDiff:
    index: int
    name: str
    lines: list[str] = field(default_factory=list)

    @property
    def ok(self) -> bool:
        return not self.lines


@dataclass
class DiffReport:
    steps: list[StepDiff]
    structural: list[str] = field(default_factory=list)
    applied: list[str] = field(default_factory=list)

    @property
    def failures(self) -> list[StepDiff]:
        return [step for step in self.steps if not step.ok]

    @property
    def ok(self) -> bool:
        return not self.structural and not self.failures


def _relaxed_error_message(
    want: dict[str, Any], got: dict[str, Any]
) -> tuple[dict[str, Any], dict[str, Any]] | None:
    """Blanks `error.message` in both bodies, when both are that error.

    Returns the two rewritten bodies, or `None` when the relaxation does not
    apply (which leaves the bodies to be compared as they are).
    """
    if want.get("kind") != "text" or got.get("kind") != "text":
        return None
    try:
        want_value = json.loads(want.get("text", ""))
        got_value = json.loads(got.get("text", ""))
    except json.JSONDecodeError:
        return None
    want_error = want_value.get("error") if isinstance(want_value, dict) else None
    got_error = got_value.get("error") if isinstance(got_value, dict) else None
    if not isinstance(want_error, dict) or not isinstance(got_error, dict):
        return None
    if want_error.get("code") != "invalid_json" or got_error.get("code") != "invalid_json":
        return None
    want_error["message"] = "<invalid_json message>"
    got_error["message"] = "<invalid_json message>"
    return (
        {**want, "text": json.dumps(want_value, separators=(",", ":"), ensure_ascii=False)},
        {**got, "text": json.dumps(got_value, separators=(",", ":"), ensure_ascii=False)},
    )


def _body_lines(want: dict[str, Any], got: dict[str, Any], name: str) -> list[str]:
    if want.get("kind") != got.get("kind"):
        return [f"  body kind: recorded {want.get('kind')}, replayed {got.get('kind')}"]
    if want["kind"] == "text":
        a = want.get("text", "").splitlines(keepends=True)
        b = got.get("text", "").splitlines(keepends=True)
        if a == b:
            return []
        diff = list(
            difflib.unified_diff(a, b, fromfile=f"recorded {name}", tofile=f"replayed {name}", n=2)
        )
        if len(diff) > 160:
            diff = diff[:160] + ["  ... diff truncated ...\n"]
        return ["  body differs:"] + ["    " + line.rstrip("\n") + "\n" for line in diff]
    a_hash, b_hash = want.get("sha256"), got.get("sha256")
    if a_hash == b_hash and want.get("size") == got.get("size"):
        return []
    return [
        f"  body hash: recorded {a_hash} ({want.get('size')} bytes), "
        f"replayed {b_hash} ({got.get('size')} bytes)"
    ]


def compare(
    recorded: dict[str, Any],
    replayed: dict[str, Any],
    *,
    allowances: "Allowances | None" = None,
    sqlite: dict[str, Any] | None = None,
) -> DiffReport:
    structural: list[str] = []
    applied: list[str] = []
    want_steps = recorded.get("steps", [])
    got_steps = replayed.get("steps", [])
    if len(want_steps) != len(got_steps):
        structural.append(f"step count: recorded {len(want_steps)}, replayed {len(got_steps)}")
    sqlite_steps = {step.get("name"): step for step in (sqlite or {}).get("steps", [])}
    steps: list[StepDiff] = []
    for index in range(min(len(want_steps), len(got_steps))):
        want = want_steps[index]
        got = got_steps[index]
        diff = StepDiff(index + 1, want.get("name", f"#{index + 1}"))
        if want.get("name") != got.get("name"):
            diff.lines.append(f"  step name: recorded {want.get('name')!r}, replayed {got.get('name')!r}")
        if allowances is not None:
            substitution = allowances.substitution(want)
            if substitution is not None:
                replacement = sqlite_steps.get(want.get("name"))
                if replacement is None:
                    structural.append(
                        f"#{diff.index} {diff.name}: allowance {substitution.id} needs a "
                        "SQLite recording of that step"
                    )
                else:
                    want = replacement
                    applied.append(substitution.id)
        if want.get("status") != got.get("status"):
            diff.lines.append(f"  status: recorded {want.get('status')}, replayed {got.get('status')}")
        want_headers = want.get("headers", {})
        got_headers = got.get("headers", {})
        want_body = want.get("body", {})
        got_body = got.get("body", {})
        message_allowance = (
            allowances.ignores_error_message(want) if allowances is not None else None
        )
        relaxed_message = False
        if message_allowance is not None:
            relaxed = _relaxed_error_message(want_body, got_body)
            if relaxed is not None:
                want_body, got_body = relaxed
                relaxed_message = True
                applied.append(message_allowance.id)
        for key in sorted(set(want_headers) | set(got_headers)):
            a, b = want_headers.get(key), got_headers.get(key)
            if a == b:
                continue
            if key == "Content-Length" and relaxed_message:
                # The length is the length of the relaxed message.
                continue
            if allowances is not None and a is None:
                header_allowance = allowances.header_allowance(want, key)
                if header_allowance is not None:
                    applied.append(header_allowance.id)
                    continue
            diff.lines.append(f"  header {key}: recorded {a!r}, replayed {b!r}")
        if want.get("request", {}).get("path") != got.get("request", {}).get("path"):
            diff.lines.append(
                f"  request path: recorded {want.get('request', {}).get('path')!r}, "
                f"replayed {got.get('request', {}).get('path')!r}"
            )
        diff.lines.extend(_body_lines(want_body, got_body, diff.name))
        steps.append(diff)
    return DiffReport(steps=steps, structural=structural, applied=applied)


def format_report(report: DiffReport, *, max_failures: int = 40) -> str:
    out: list[str] = []
    total = len(report.steps)
    failed = report.failures
    if report.structural:
        out.append("STRUCTURAL DIFFERENCES")
        out.extend("  " + line for line in report.structural)
    if report.applied:
        counts = Counter(report.applied)
        out.append(
            "allowances applied: "
            + ", ".join(f"{count}× {name}" for name, count in sorted(counts.items()))
        )
    if failed:
        out.append(f"{len(failed)} of {total} requests differ")
        for step in failed[:max_failures]:
            out.append(f"#{step.index} {step.name}")
            out.extend(step.lines)
        if len(failed) > max_failures:
            out.append(f"... {len(failed) - max_failures} more differing requests not shown")
    else:
        out.append(f"clean: {total} requests match")
    return "\n".join(out)


def diff_files(
    recorded_path: Path,
    replayed_path: Path,
    *,
    allowances: Allowances | None = None,
    sqlite_path: Path | None = None,
) -> DiffReport:
    return compare(
        load_recording(recorded_path),
        load_recording(replayed_path),
        allowances=allowances,
        sqlite=load_recording(sqlite_path) if sqlite_path is not None else None,
    )


def now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")
