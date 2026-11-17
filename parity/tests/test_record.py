"""The recorder's comparison must catch status, header and body changes."""

from __future__ import annotations

from moss_parity.record import compare, format_report


def recording(*steps: dict) -> dict:
    return {"version": 1, "meta": {}, "steps": list(steps)}


def step(**overrides) -> dict:
    base = {
        "name": "get something",
        "method": "GET",
        "request": {"path": "/api/v1/something"},
        "status": 200,
        "headers": {"Content-Type": "application/json"},
        "body": {"kind": "text", "text": '{"a":1}\n'},
    }
    base.update(overrides)
    return base


def test_equal_recordings_are_clean() -> None:
    report = compare(recording(step()), recording(step()))
    assert report.ok
    assert "clean" in format_report(report)


def test_a_different_status_is_a_failure() -> None:
    report = compare(recording(step()), recording(step(status=500)))
    assert not report.ok
    assert "status" in report.failures[0].lines[0]


def test_a_missing_header_is_a_failure() -> None:
    report = compare(recording(step()), recording(step(headers={})))
    assert not report.ok
    assert "Content-Type" in report.failures[0].lines[0]


def test_a_different_body_shows_a_diff() -> None:
    report = compare(
        recording(step()),
        recording(step(body={"kind": "text", "text": '{"a":2}\n'})),
    )
    assert not report.ok
    text = "\n".join(report.failures[0].lines)
    assert '-{"a":1}' in text and '+{"a":2}' in text


def test_a_binary_hash_mismatch_is_a_failure() -> None:
    a = step(body={"kind": "hash", "sha256": "a" * 64, "size": 3})
    b = step(body={"kind": "hash", "sha256": "b" * 64, "size": 3})
    report = compare(recording(a), recording(b))
    assert not report.ok
    assert "body hash" in report.failures[0].lines[0]


def test_a_missing_step_is_structural() -> None:
    report = compare(recording(step()), recording())
    assert not report.ok
    assert report.structural
