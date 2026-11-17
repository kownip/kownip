"""End-to-end check: the recorded responses must replay cleanly against Go.

Set MOSS_PARITY_GO_BIN and MOSS_PARITY_STUB_BIN (the Go oracle binaries built
per docs/rust-port-handoff.md section 4) to run this. It is skipped otherwise,
so the unit tests still pass without a build.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
RECORDING = ROOT / "recordings" / "sqlite"

needs_oracle = pytest.mark.skipif(
    not (os.environ.get("MOSS_PARITY_GO_BIN") and os.environ.get("MOSS_PARITY_STUB_BIN")),
    reason="MOSS_PARITY_GO_BIN and MOSS_PARITY_STUB_BIN are not set",
)


def run_cli(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-m", "moss_parity.cli", *args],
        cwd=ROOT,
        capture_output=True,
        text=True,
        env={
            **os.environ,
            "PYTHONPATH": str(ROOT / "src"),
        },
    )


@needs_oracle
def test_go_replays_its_own_recording_twice(tmp_path: Path) -> None:
    for attempt in (1, 2):
        out = tmp_path / f"replay-{attempt}"
        result = run_cli(
            "replay",
            "--moss-bin", os.environ["MOSS_PARITY_GO_BIN"],
            "--stub-bin", os.environ["MOSS_PARITY_STUB_BIN"],
            "--recording", str(RECORDING),
            "--out", str(out),
        )
        assert result.returncode == 0, result.stdout + result.stderr
        assert "clean:" in result.stdout
        shutil.rmtree(out, ignore_errors=True)


def test_recording_is_present() -> None:
    assert (RECORDING / "recording.json").is_file(), (
        "no recording; run `uv run moss-parity record ...` first"
    )
