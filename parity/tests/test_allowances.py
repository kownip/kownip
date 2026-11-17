"""The allowances file: every entry relaxes exactly what it names."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from moss_parity.allowances import Allowance, AllowanceError, Allowances, load
from moss_parity.record import compare

ROOT = Path(__file__).resolve().parents[1]


def step(
    name: str,
    *,
    status: int = 200,
    headers: dict[str, str] | None = None,
    text: str | None = None,
    path: str = "/api/v1/libraries/id#1",
) -> dict:
    body = {"kind": "text", "text": text} if text is not None else {"kind": "hash", "sha256": "x", "size": 1}
    return {
        "name": name,
        "method": "GET",
        "request": {"path": path},
        "status": status,
        "headers": dict(headers or {}),
        "body": body,
    }


def recording(*steps: dict) -> dict:
    return {"version": 1, "meta": {}, "steps": list(steps)}


def error_body(code: str = "invalid_json", message: str = "json: unknown field") -> str:
    return json.dumps({"error": {"code": code, "message": message}}, separators=(",", ":"))


SUBSTITUTION = Allowance(
    id="o12",
    relaxes="substitute-sqlite",
    database="postgres",
    reason="handoff O12",
    steps=("library detail",),
)
MESSAGES = Allowance(
    id="invalid-json",
    relaxes="ignore-error-message",
    database="any",
    reason="handoff section 2",
    error_code="invalid_json",
)
CONTENT_LENGTH = Allowance(
    id="o25",
    relaxes="header-may-be-added",
    database="any",
    reason="handoff O25",
    header="Content-Length",
)


# --- the substitution ------------------------------------------------------


def test_substitution_compares_against_the_sqlite_recording() -> None:
    postgres = recording(step("library detail", status=500, text="internal error"))
    sqlite = recording(step("library detail", status=200, text='{"id":"id#1"}'))
    replayed = recording(step("library detail", status=200, text='{"id":"id#1"}'))
    allowances = Allowances(entries=[SUBSTITUTION], database="postgres")

    report = compare(postgres, replayed, allowances=allowances, sqlite=sqlite)
    assert report.ok, report.failures[0].lines if report.failures else report.structural
    assert report.applied == ["o12"]


def test_substitution_still_requires_the_sqlite_answer() -> None:
    postgres = recording(step("library detail", status=500, text="internal error"))
    sqlite = recording(step("library detail", status=200, text='{"id":"id#1"}'))
    # A body that differs from the SQLite recording is a diff, not a skip.
    replayed = recording(step("library detail", status=200, text='{"id":"id#2"}'))
    report = compare(
        postgres,
        replayed,
        allowances=Allowances(entries=[SUBSTITUTION], database="postgres"),
        sqlite=sqlite,
    )
    assert not report.ok
    assert "body differs" in "".join(report.failures[0].lines)


def test_substitution_is_only_for_its_database() -> None:
    postgres = recording(step("library detail", status=500, text="internal error"))
    sqlite = recording(step("library detail", status=200, text='{"id":"id#1"}'))
    replayed = recording(step("library detail", status=200, text='{"id":"id#1"}'))
    report = compare(
        postgres,
        replayed,
        allowances=Allowances(entries=[SUBSTITUTION], database="sqlite"),
        sqlite=sqlite,
    )
    assert not report.ok
    assert "status: recorded 500, replayed 200" in "".join(report.failures[0].lines)


def test_substitution_does_not_touch_a_step_it_does_not_name() -> None:
    postgres = recording(
        step("library detail", status=500, text="internal error"),
        step("library list", status=500, text="internal error"),
    )
    sqlite = recording(
        step("library detail", status=200, text='{"id":"id#1"}'),
        step("library list", status=200, text="[]"),
    )
    replayed = recording(
        step("library detail", status=200, text='{"id":"id#1"}'),
        step("library list", status=200, text="[]"),
    )
    report = compare(
        postgres,
        replayed,
        allowances=Allowances(entries=[SUBSTITUTION], database="postgres"),
        sqlite=sqlite,
    )
    assert not report.ok
    assert [failure.name for failure in report.failures] == ["library list"]


def test_substitution_without_a_sqlite_recording_is_a_structural_error() -> None:
    postgres = recording(step("library detail", status=500, text="internal error"))
    replayed = recording(step("library detail", status=200, text='{"id":"id#1"}'))
    report = compare(
        postgres,
        replayed,
        allowances=Allowances(entries=[SUBSTITUTION], database="postgres"),
    )
    assert not report.ok
    assert any("needs a SQLite recording" in line for line in report.structural)


# --- the invalid_json message ---------------------------------------------


def test_invalid_json_message_is_relaxed_with_its_length() -> None:
    recorded = recording(
        step(
            "create library bad json",
            status=400,
            headers={"Content-Length": "80", "Content-Type": "application/json"},
            text=error_body(message="invalid JSON body: unexpected EOF"),
        )
    )
    replayed = recording(
        step(
            "create library bad json",
            status=400,
            headers={"Content-Length": "112", "Content-Type": "application/json"},
            text=error_body(message="invalid JSON body: EOF while parsing an object"),
        )
    )
    report = compare(
        recorded,
        replayed,
        allowances=Allowances(entries=[MESSAGES], database="sqlite"),
    )
    assert report.ok, report.failures[0].lines if report.failures else report.structural
    assert report.applied == ["invalid-json"]


def test_invalid_json_message_relaxation_keeps_the_code_and_the_rest() -> None:
    recorded = recording(
        step("bad json", status=400, text=error_body(message="go text"))
    )
    # The code still has to match.
    wrong_code = recording(
        step("bad json", status=400, text=error_body(code="invalid_value", message="go text"))
    )
    report = compare(
        recorded,
        wrong_code,
        allowances=Allowances(entries=[MESSAGES], database="sqlite"),
    )
    assert not report.ok

    # So does any other key.
    other_key = recording(
        step(
            "bad json",
            status=400,
            text=json.dumps(
                {"error": {"code": "invalid_json", "message": "go text", "details": {"x": 1}}}
            ),
        )
    )
    report = compare(
        recorded,
        other_key,
        allowances=Allowances(entries=[MESSAGES], database="sqlite"),
    )
    assert not report.ok


def test_a_different_error_code_is_not_relaxed() -> None:
    recorded = recording(step("conflict", status=409, text=error_body(code="library_busy")))
    replayed = recording(
        step("conflict", status=409, text=error_body(code="library_busy", message="other text"))
    )
    report = compare(
        recorded,
        replayed,
        allowances=Allowances(entries=[MESSAGES], database="sqlite"),
    )
    assert not report.ok
    assert report.applied == []


# --- Content-Length --------------------------------------------------------


def test_content_length_may_be_added_but_must_match_when_both_have_it() -> None:
    recorded = recording(step("metrics scrape", headers={}, text="a"))
    replayed = recording(step("metrics scrape", headers={"Content-Length": "1"}, text="a"))
    report = compare(
        recorded,
        replayed,
        allowances=Allowances(entries=[CONTENT_LENGTH], database="sqlite"),
    )
    assert report.ok
    assert report.applied == ["o25"]

    both = recording(step("metrics scrape", headers={"Content-Length": "1"}, text="a"))
    replayed_both = recording(
        step("metrics scrape", headers={"Content-Length": "2"}, text="a")
    )
    report = compare(
        both,
        replayed_both,
        allowances=Allowances(entries=[CONTENT_LENGTH], database="sqlite"),
    )
    assert not report.ok
    assert "Content-Length" in "".join(report.failures[0].lines)


def test_o25_allowance_from_yaml_is_limited_to_buffered_api_and_control_paths() -> None:
    allowances = Allowances(entries=load(ROOT / "allowances.yaml"), database="sqlite")

    accepted = (
        "/api/v1",
        "/api/v1/titles",
        "/metrics",
        "/openapi.yaml",
        "/openapi.json",
    )
    rejected = (
        "/metrics/foo",
        "/openapi.yaml/extra",
        "/app/index.html",
        "/video/local/hls/content/example/seg-0.ts",
    )
    for path in (*accepted, *rejected):
        recorded = recording(step("response", headers={}, text="a", path=path))
        replayed = recording(step("response", headers={"Content-Length": "1"}, text="a", path=path))
        report = compare(recorded, replayed, allowances=allowances)
        assert report.ok is (path in accepted), path

    for path in accepted:
        recorded = recording(
            step("response", headers={"Content-Length": "1"}, text="a", path=path)
        )
        replayed = recording(
            step("response", headers={"Content-Length": "2"}, text="a", path=path)
        )
        report = compare(recorded, replayed, allowances=allowances)
        assert not report.ok, path
        assert "Content-Length" in "".join(report.failures[0].lines), path


def test_an_allowance_relaxes_only_its_own_header() -> None:
    recorded = recording(step("titles", headers={}, text="a"))
    replayed = recording(
        step("titles", headers={"Content-Length": "1", "Vary": "Accept"}, text="a")
    )
    report = compare(
        recorded,
        replayed,
        allowances=Allowances(entries=[CONTENT_LENGTH], database="sqlite"),
    )
    assert not report.ok
    assert "header Vary" in "".join(report.failures[0].lines)


def test_a_named_step_allowance_leaves_other_steps_alone() -> None:
    named = Allowance(
        id="o25-titles",
        relaxes="header-may-be-added",
        database="any",
        reason="handoff O25",
        steps=("titles",),
        header="Content-Length",
    )
    recorded = recording(step("titles", headers={}), step("rows", headers={}))
    replayed = recording(
        step("titles", headers={"Content-Length": "1"}),
        step("rows", headers={"Content-Length": "1"}),
    )
    report = compare(
        recorded,
        replayed,
        allowances=Allowances(entries=[named], database="sqlite"),
    )
    assert not report.ok
    assert [failure.name for failure in report.failures] == ["rows"]


# --- the file itself -------------------------------------------------------


def test_the_shipped_file_loads() -> None:
    entries = load(ROOT / "allowances.yaml")
    assert {entry.relaxes for entry in entries} == {
        "substitute-sqlite",
        "ignore-error-message",
        "header-may-be-added",
    }
    for entry in entries:
        assert entry.reason


def test_an_entry_without_a_handoff_citation_is_refused(tmp_path: Path) -> None:
    path = tmp_path / "allowances.yaml"
    path.write_text(
        """
version: 1
allowances:
  - id: vague
    relaxes: header-may-be-added
    database: any
    match: {header: Content-Length}
    reason: it is fine
"""
    )
    with pytest.raises(AllowanceError, match="cite the handoff decision"):
        load(path)


def test_an_unknown_relaxation_is_refused(tmp_path: Path) -> None:
    path = tmp_path / "allowances.yaml"
    path.write_text(
        """
version: 1
allowances:
  - id: skip-everything
    relaxes: skip
    database: any
    match: {}
    reason: handoff O25
"""
    )
    with pytest.raises(AllowanceError, match="relaxes"):
        load(path)
