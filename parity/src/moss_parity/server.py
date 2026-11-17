"""Run state: fixture tree, ports, environment, and process lifecycle.

Everything that a run needs to start a moss binary from nothing lives here.
The fixture library is always *copied* out of the vod corpus (the corpus is
read-only for parity) so a run can never write into another repository.
"""

from __future__ import annotations

import os
import shutil
import socket
import subprocess
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

CORPUS = Path("/Users/littlerandom/development/kownip/vod/tests/corpus/files")

# Fixture library. Every entry is (corpus file, destination relative to the
# movies or shows root). Chosen so the scan sees a plain MP4, an MKV, one file
# with a subtitle track, one with two audio tracks, a PGS subtitle file and a
# short file.
MOVIE_FILES = [
    ("avc_aac_2audio.mp4", "Batman (1989)/Batman (1989).mp4"),
    ("avc_aac_subs.mkv", "Amélie (2001).mkv"),
    ("avc_aac.mp4", "Ocean's Eleven (2001).mp4"),
    ("tiny_3s.mp4", "Dune (2021)/Dune (2021).mp4"),
    ("avc_aac_vfr.mp4", "Batman Returns (1992).mp4"),
    ("avc_flac.mkv", "Unknown Film (2020).mkv"),
    # Not a video file at all: the probe fails, which is how the unprobed and
    # failed-probe listings get something to show.
    ("subs_en.vtt", "Broken Film (2019).mp4"),
]
SHOW_FILES = [
    ("avc_aac.mkv", "Breaking Bad (2008)/Season 01/Breaking Bad - S01E01 - Pilot.mkv"),
    ("avc_aac_pgs.mkv", "Breaking Bad (2008)/Season 01/Breaking Bad - S01E02 - Cats in the Bag.mkv"),
]
# A folder the import endpoints offer and import, then delete.
IMPORT_FILES = [
    ("tiny_3s.mp4", "Extra Movies/Arrow (2012).mp4"),
]

INDEX_HTML = (
    "<!doctype html>\n"
    "<html><head><meta charset=\"utf-8\"><title>moss parity fixture</title></head>\n"
    "<body><div id=\"app\"></div><script src=\"assets/x.js\"></script></body></html>\n"
)
ASSET_JS = "console.log('moss parity fixture');\n"

# Fixed secrets: the same in every run, so tokens only differ by their random
# payload and the recordings stay comparable.
SIGNING_KEY = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
SETUP_CODE = "moss-parity-setup-code"
TMDB_KEY = "moss-parity-tmdb-key"

PG_CONTAINER = "moss-parity-pg"
PG_DSN = "postgres://postgres:moss@127.0.0.1:55433/moss_parity?sslmode=disable"


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@dataclass
class RunEnv:
    """One run's directories and processes."""

    root: Path
    db: str
    moss_bin: Path
    stub_bin: Path | None
    dsn: str | None = None
    keep_data: bool = False
    # A non-empty path turns transcoding on (transcode_check.py); the replay
    # keeps it empty so remux-only segment bytes stay stable.
    ffmpeg_path: str = ""

    data_dir: Path = field(init=False)
    web_dir: Path = field(init=False)
    movies_dir: Path = field(init=False)
    shows_dir: Path = field(init=False)
    log_dir: Path = field(init=False)
    moss_port: int = field(init=False)
    stub_port: int = field(init=False)
    _moss: subprocess.Popen | None = field(default=None, init=False, repr=False)
    _stub: subprocess.Popen | None = field(default=None, init=False, repr=False)

    import_dir: Path = field(init=False)

    def __post_init__(self) -> None:
        self.data_dir = self.root / "data"
        self.web_dir = self.root / "web"
        self.movies_dir = self.root / "lib" / "movies"
        self.shows_dir = self.root / "lib" / "shows"
        self.import_dir = self.root / "import"
        self.log_dir = self.root / "logs"
        self.moss_port = free_port()
        self.stub_port = free_port()

    # -- fixture tree -----------------------------------------------------

    def build_fixtures(self) -> None:
        if self.root.exists():
            shutil.rmtree(self.root)
        self.data_dir.mkdir(parents=True)
        self.log_dir.mkdir(parents=True)
        self._copy_tree(MOVIE_FILES, self.movies_dir)
        self._copy_tree(SHOW_FILES, self.shows_dir)
        self._copy_tree(IMPORT_FILES, self.import_dir)
        (self.web_dir / "assets").mkdir(parents=True)
        (self.web_dir / "index.html").write_text(INDEX_HTML)
        (self.web_dir / "assets" / "x.js").write_text(ASSET_JS)

    def _copy_tree(self, files: list[tuple[str, str]], dest: Path) -> None:
        for src_name, rel in files:
            src = CORPUS / src_name
            if not src.is_file():
                raise SystemExit(f"parity: corpus file missing: {src}")
            out = dest / rel
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, out)

    # -- environment ------------------------------------------------------

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.moss_port}"

    @property
    def stub_url(self) -> str:
        return f"http://127.0.0.1:{self.stub_port}"

    def moss_env(self) -> dict[str, str]:
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": os.environ.get("HOME", ""),
            "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
            "MOSS_HTTP_ADDR": f"127.0.0.1:{self.moss_port}",
            "MOSS_DATA_DIR": str(self.data_dir),
            "MOSS_WEB_DIR": str(self.web_dir),
            "MOSS_DB_DRIVER": self.db,
            "MOSS_LOG_LEVEL": os.environ.get("MOSS_PARITY_LOG_LEVEL", "error"),
            "MOSS_SIGNING_KEY": SIGNING_KEY,
            "MOSS_SETUP_CODE": SETUP_CODE,
            "MOSS_TMDB_BASE_URL": self.stub_url,
            "MOSS_TMDB_API_KEY": TMDB_KEY,
            # Empty means transcoding is off on purpose (config.defaultFFmpeg
            # treats a set-but-empty value as "no ffmpeg"). Remux-only playback
            # keeps segment bytes deterministic.
            "MOSS_FFMPEG_PATH": self.ffmpeg_path,
            # One worker: the scan and metadata tasks then run in a fixed
            # order, so job and task listings are stable between runs.
            "MOSS_TASK_WORKERS": "1",
            # Playback sessions stay listed for the whole run, so the streams
            # and dashboard counts do not flip with timing.
            "MOSS_SESSION_IDLE": "24h",
            "MOSS_SESSION_DROP": "72h",
        }
        if self.db == "postgres":
            env["MOSS_DB_DSN"] = self.dsn or PG_DSN
        return env

    # -- processes --------------------------------------------------------

    def start(self, timeout: float = 30.0) -> None:
        if self.stub_bin is not None:
            self._stub = subprocess.Popen(
                [str(self.stub_bin), "-addr", f"127.0.0.1:{self.stub_port}"],
                stdout=(self.log_dir / "tmdb-stub.log").open("wb"),
                stderr=subprocess.STDOUT,
            )
            self._wait_http(self.stub_url + "/3/configuration", timeout, "tmdb-stub")
        self._moss = subprocess.Popen(
            [str(self.moss_bin)],
            env=self.moss_env(),
            stdout=(self.log_dir / "moss.log").open("wb"),
            stderr=subprocess.STDOUT,
        )
        self._wait_http(self.base_url + "/healthz", timeout, "moss")

    @staticmethod
    def _wait_http(url: str, timeout: float, what: str) -> None:
        deadline = time.monotonic() + timeout
        last: Exception | str = "no attempt"
        while time.monotonic() < deadline:
            try:
                with urllib.request.urlopen(url, timeout=1) as resp:
                    if resp.status < 500:
                        return
            except (urllib.error.URLError, OSError) as exc:  # not up yet
                last = exc
            time.sleep(0.05)
        raise SystemExit(f"parity: {what} did not start within {timeout}s: {last}")

    def stop(self) -> None:
        for proc in (self._moss, self._stub):
            if proc is None or proc.poll() is not None:
                continue
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        self._moss = self._stub = None

    def cleanup(self) -> None:
        self.stop()
        if not self.keep_data and self.root.exists():
            shutil.rmtree(self.root, ignore_errors=True)

    # -- database ---------------------------------------------------------

    def reset_database(self) -> None:
        if self.db != "postgres":
            return
        dsn = self.dsn or PG_DSN
        if "moss_parity" not in dsn:
            raise SystemExit("parity: --pg-dsn must name the moss_parity database")
        for statement in (
            "DROP DATABASE IF EXISTS moss_parity WITH (FORCE)",
            "CREATE DATABASE moss_parity",
        ):
            subprocess.run(
                ["docker", "exec", PG_CONTAINER, "psql", "-U", "postgres", "-v", "ON_ERROR_STOP=1", "-c", statement],
                check=True,
                capture_output=True,
            )


def default_root(db: str) -> Path:
    tmp = os.environ.get("TMPDIR", "/tmp").rstrip("/")
    return Path(tmp) / "moss-parity" / db
