"""Running a moss binary on a data directory, for the data-compatibility checks.

The parity replay drives a server through the recorded scenario; the data
checks (plan 9.2.2 and 9.2.3) instead start two servers over the same data and
compare their answers, so they need a small runner of their own. Nothing here
is part of moss: it starts a binary, speaks HTTP to it and stops it.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import socket
import subprocess
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .normalise import Normaliser

# Both servers get the same key, so a signed link or session cookie minted by
# one is accepted by the other when the database travels with it.
SIGNING_KEY = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
SETUP_CODE = "hand-over-setup-code"
PASSWORD = "hand-over-password"
USERNAME = "handover"


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


@dataclass
class Reply:
    """One HTTP answer."""

    status: int
    headers: dict[str, str]
    body: bytes

    @property
    def text(self) -> str:
        return self.body.decode("utf-8", "replace")

    def json(self) -> Any:
        return json.loads(self.body)


class Server:
    """A moss binary serving one data directory."""

    def __init__(
        self,
        name: str,
        binary: Path,
        data_dir: Path,
        *,
        dsn: str | None = None,
        log_dir: Path | None = None,
        extra_env: dict[str, str] | None = None,
    ) -> None:
        self.name = name
        self.binary = binary
        self.data_dir = data_dir
        self.dsn = dsn or str(data_dir / "moss.db")
        self.log_dir = log_dir or data_dir / "logs"
        self.log_dir.mkdir(parents=True, exist_ok=True)
        self.port = free_port()
        self.extra_env = extra_env or {}
        self.proc: subprocess.Popen[bytes] | None = None

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def env(self) -> dict[str, str]:
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": os.environ.get("HOME", ""),
            "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
            "MOSS_HTTP_ADDR": f"127.0.0.1:{self.port}",
            "MOSS_DATA_DIR": str(self.data_dir),
            "MOSS_DB_DRIVER": "postgres" if self.dsn.startswith("postgres") else "sqlite",
            "MOSS_DB_DSN": self.dsn,
            "MOSS_LOG_LEVEL": "error",
            "MOSS_SIGNING_KEY": SIGNING_KEY,
            "MOSS_SETUP_CODE": SETUP_CODE,
            # Offline: no metadata provider is configured, so no background
            # TMDB call can change either server's answers.
            "MOSS_TMDB_API_KEY": "",
            "MOSS_FFMPEG_PATH": "",
            "MOSS_TASK_WORKERS": "1",
            "MOSS_SESSION_IDLE": "720h",
            "MOSS_SESSION_DROP": "2160h",
        }
        env.update(self.extra_env)
        return env

    def start(self, timeout: float = 60.0) -> None:
        self.data_dir.mkdir(parents=True, exist_ok=True)
        log = (self.log_dir / f"{self.name}.log").open("wb")
        self.proc = subprocess.Popen(
            [str(self.binary)], env=self.env(), stdout=log, stderr=subprocess.STDOUT
        )
        deadline = time.monotonic() + timeout
        last = "no attempt"
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"{self.name} exited with {self.proc.returncode}: {self.log_tail()}"
                )
            try:
                with urllib.request.urlopen(self.url + "/healthz", timeout=1) as resp:
                    if resp.status == 200:
                        return
            except (urllib.error.URLError, TimeoutError, ConnectionError) as exc:
                last = str(exc)
            time.sleep(0.05)
        raise RuntimeError(f"{self.name} did not start: {last}: {self.log_tail()}")

    def log_tail(self, lines: int = 20) -> str:
        path = self.log_dir / f"{self.name}.log"
        if not path.is_file():
            return "no log"
        return "\n".join(path.read_text(errors="replace").strip().splitlines()[-lines:])

    def stop(self) -> None:
        if self.proc is None:
            return
        proc = self.proc
        self.proc = None
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            try:
                proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=10)

    def request(
        self,
        method: str,
        path: str,
        *,
        token: str | None = None,
        body: Any = None,
        raw: bytes | None = None,
    ) -> Reply:
        data = raw
        headers: dict[str, str] = {"Accept": "application/json"}
        if body is not None:
            data = json.dumps(body, separators=(",", ":")).encode()
            headers["Content-Type"] = "application/json"
        if token:
            headers["Cookie"] = f"moss_session={token}"
        request = urllib.request.Request(
            self.url + path, data=data, headers=headers, method=method
        )
        try:
            with urllib.request.urlopen(request, timeout=30) as resp:
                return Reply(
                    status=resp.status,
                    headers={key.lower(): value for key, value in resp.headers.items()},
                    body=resp.read(),
                )
        except urllib.error.HTTPError as exc:
            return Reply(
                status=exc.code,
                headers={key.lower(): value for key, value in exc.headers.items()},
                body=exc.read(),
            )

    def get(self, path: str, *, token: str | None = None) -> Reply:
        return self.request("GET", path, token=token)


def wait_for_job(
    server: Server,
    token: str,
    *,
    kind: str | None = None,
    key: str | None = None,
    timeout: float = 120.0,
) -> dict[str, Any]:
    """Polls the job list until a matching job is finished, and returns it."""
    deadline = time.monotonic() + timeout
    last: Any = None
    while time.monotonic() < deadline:
        reply = server.get("/api/v1/jobs", token=token)
        if reply.status != 200:
            raise RuntimeError(f"jobs list: {reply.status} {reply.text[:300]}")
        for job in reply.json().get("items", []):
            if kind and job.get("kind") != kind:
                continue
            if key and job.get("key") != key:
                continue
            last = job
            if job.get("state") in {"completed", "failed", "canceled"}:
                return job
        time.sleep(0.05)
    raise RuntimeError(f"job {kind}/{key} did not finish: {last}")


@dataclass
class Comparison:
    """Normalised answers from two servers, compared one request at a time."""

    left: Normaliser
    right: Normaliser
    checked: int = 0
    diffs: list[str] = field(default_factory=list)

    def compare(
        self,
        what: str,
        left: Reply,
        right: Reply,
        *,
        numbers: list[str] | None = None,
        drop: tuple[str, ...] = (),
        normalise: bool = True,
    ) -> None:
        self.checked += 1
        if left.status != right.status:
            self.diffs.append(f"{what}: status {left.status} vs {right.status}")
            return
        left_text = left.text
        right_text = right.text
        if drop:
            left_text = _drop_keys(left_text, drop)
            right_text = _drop_keys(right_text, drop)
        if normalise:
            left_text = self.left.text(left_text)
            right_text = self.right.text(right_text)
        if normalise and numbers:
            left_text = _number_keys(left_text, numbers)
            right_text = _number_keys(right_text, numbers)
        if left_text != right_text:
            self.diffs.append(f"{what}: bodies differ\n{_first_difference(left_text, right_text)}")

    def assert_clean(self) -> None:
        assert not self.diffs, (
            f"{len(self.diffs)} of {self.checked} answers differ:\n"
            + "\n".join(self.diffs[:20])
        )


def _drop_keys(text: str, keys: tuple[str, ...]) -> str:
    try:
        value = json.loads(text)
    except json.JSONDecodeError:
        return text
    if not isinstance(value, dict):
        return text
    for key in keys:
        value.pop(key, None)
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def _number_keys(text: str, keys: list[str]) -> str:
    """Replaces the value of the named JSON keys with `<num>`."""
    import re

    for key in keys:
        pattern = re.compile(
            r'("' + re.escape(key) + r'"\s*:\s*)(?:-?(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?)'
        )
        text = pattern.sub(r"\1<num>", text)
    return text


def _first_difference(left: str, right: str, width: int = 160) -> str:
    for index, (a, b) in enumerate(zip(left, right)):
        if a != b:
            start = max(0, index - width // 2)
            return (
                f"  at byte {index}:\n"
                f"  left:  ...{left[start:index + width]}...\n"
                f"  right: ...{right[start:index + width]}..."
            )
    if len(left) != len(right):
        shorter, longer = (left, right) if len(left) < len(right) else (right, left)
        return f"  one is longer: {len(left)} vs {len(right)} bytes, tail {longer[len(shorter):][:width]!r}"
    return "  no byte differs?"


def copy_database(source: Path, target: Path) -> None:
    """Copies a SQLite database and its images directory to `target`.

    A live database may have a WAL beside it; copying it too keeps the copy
    consistent without opening the original.
    """
    target.mkdir(parents=True, exist_ok=True)
    for name in ("moss.db", "moss.db-wal", "moss.db-shm"):
        path = source / name
        if path.is_file():
            shutil.copyfile(path, target / name)
    images = source / "images"
    if images.is_dir():
        shutil.copytree(images, target / "images", dirs_exist_ok=True)
