#!/usr/bin/env python3
"""Plan 9.5: Go moss against Rust moss on one seeded 110k-title catalog.

Both servers run over copies of one database written by
`parity/gotools/seedcatalog`, with one real 12 s file scanned in through the API
so playback, the master playlist and a segment exist. Each measurement is 2000
requests through `ab` at concurrency 1, 16 and 64 with the session cookie, and
the moss process's peak RSS is sampled throughout. The default `GET /titles`
sort is the one line whose request count differs per server: Go still runs the
pre-O30 plan (a correlated EXISTS planned from `video_files_owner(owner_kind)`,
which scans all 100k episode rows once per series and takes seconds), so it gets
20 requests at concurrency 1 only — at 16 and 64 its answers exceed `ab`'s
socket timeout — while Rust after O30 is measured at the full 2000 on all three.

    uv run python perf_check.py --go-bin /tmp/moss-go --rust-bin ../target/release/moss

The seeded database is built once (see the docstring of seedcatalog) and reused:

    go build -o /tmp/seedcatalog ./parity/gotools/seedcatalog
    /tmp/seedcatalog -db /tmp/perf/seed/moss.db

Nothing here changes moss; it only speaks HTTP to a binary given on the command
line.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))

from moss_parity.client import Client  # noqa: E402

AB = "/usr/sbin/ab"
CORPUS = Path("/Users/littlerandom/development/kownip/vod/tests/corpus/files/avc_aac.mp4")
REQUESTS = 2000
CONCURRENCIES = (1, 16, 64)
SIGNING_KEY = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
SETUP_CODE = "perf-setup-code"
PASSWORD = "perf-admin-password"
PROFILE = {"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}


def free_port() -> int:
    import socket

    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, label: str, binary: Path, data_dir: Path, media_dir: Path, web_dir: Path, log: Path):
        self.label = label
        self.binary = binary
        self.data_dir = data_dir
        self.media_dir = media_dir
        self.web_dir = web_dir
        self.log = log
        self.port = free_port()
        self.proc: subprocess.Popen | None = None
        self.peak_rss_kb = 0
        self._poll = False
        self.client = Client("127.0.0.1", self.port, timeout=60.0)
        self.cookie = ""

    def start(self) -> None:
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": os.environ.get("HOME", ""),
            "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
            "MOSS_HTTP_ADDR": f"127.0.0.1:{self.port}",
            "MOSS_DATA_DIR": str(self.data_dir),
            "MOSS_WEB_DIR": str(self.web_dir),
            "MOSS_DB_DRIVER": "sqlite",
            "MOSS_LOG_LEVEL": "error",
            "MOSS_SIGNING_KEY": SIGNING_KEY,
            "MOSS_SETUP_CODE": SETUP_CODE,
            # Remux only: the playback line measures the server, not ffmpeg.
            "MOSS_FFMPEG_PATH": "",
            "MOSS_TASK_WORKERS": "2",
            "MOSS_SESSION_IDLE": "24h",
            "MOSS_SESSION_DROP": "72h",
        }
        self.proc = subprocess.Popen(
            [str(self.binary)], env=env, stdout=self.log.open("wb"), stderr=subprocess.STDOUT
        )
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            try:
                if self.client.request("GET", "/healthz").status == 200:
                    return
            except OSError:
                pass
            if self.proc.poll() is not None:
                raise SystemExit(f"{self.label}: moss exited {self.proc.returncode}: {self.log.read_text()[-2000:]}")
            time.sleep(0.05)
        raise SystemExit(f"{self.label}: moss did not start")

    def sample_rss(self) -> None:
        """Peak RSS of the moss process (its children are ffmpeg, not measured)."""
        self._poll = True

        def loop() -> None:
            while self._poll and self.proc is not None and self.proc.poll() is None:
                out = subprocess.run(
                    ["ps", "-o", "rss=", "-p", str(self.proc.pid)], capture_output=True, text=True
                ).stdout.strip()
                if out.isdigit():
                    self.peak_rss_kb = max(self.peak_rss_kb, int(out))
                time.sleep(0.05)

        self._thread = threading.Thread(target=loop, daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._poll = False
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)


def api(client: Client, method: str, path: str, token: str, body: dict | None = None):
    headers = {"Authorization": f"Bearer {token}"}
    data = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    return client.request(method, path, headers=headers, body=data)


def prepare(server: Server) -> dict:
    """Setup, a real library, its scan, and the URLs the benchmarks need."""
    setup = server.client.request(
        "POST",
        "/api/v1/auth/setup",
        headers={"Content-Type": "application/json"},
        body=json.dumps(
            {"setup_code": SETUP_CODE, "username": "admin", "display_name": "Admin", "password": PASSWORD}
        ).encode(),
    )
    if setup.status != 200:
        raise SystemExit(f"{server.label}: setup {setup.status}: {setup.body[:300]!r}")
    token = json.loads(setup.body)["token"]
    cookie = setup.header("Set-Cookie") or ""
    server.cookie = cookie.split(";", 1)[0]

    library = json.loads(
        api(
            server.client,
            "POST",
            "/api/v1/libraries",
            token,
            {"name": "Real", "kind": "movies", "root_path": str(server.media_dir), "scan_interval_s": 0},
        ).body
    )["id"]
    scan = api(server.client, "POST", f"/api/v1/libraries/{library}/scan", token)
    if scan.status != 202:
        raise SystemExit(f"{server.label}: scan {scan.status}: {scan.body[:300]!r}")
    job = json.loads(scan.body)["id"]
    for _ in range(1200):
        if json.loads(api(server.client, "GET", f"/api/v1/jobs/{job}", token).body)["state"] in {
            "completed",
            "failed",
            "canceled",
        }:
            break
        time.sleep(0.05)
    else:
        raise SystemExit(f"{server.label}: the scan did not finish")

    # The scan hands the new file to a metadata refresh, which updates that
    # title's row. A titles page that changes length mid-run makes `ab` report
    # every request after the change as a length failure (its latencies stay
    # right, but a clean run is worth the wait). Both servers run that refresh,
    # so both wait.
    for _ in range(1200):
        jobs = json.loads(api(server.client, "GET", "/api/v1/jobs", token).body)["items"]
        if not any(job["state"] in {"pending", "running"} for job in jobs):
            break
        time.sleep(0.05)
    else:
        raise SystemExit(f"{server.label}: the jobs did not settle")

    titles = json.loads(api(server.client, "GET", f"/api/v1/titles?library_id={library}&limit=50", token).body)[
        "items"
    ]
    real = next(item for item in titles if item["kind"] == "movie")
    playback = api(
        server.client,
        "POST",
        f"/api/v1/items/{real['id']}/playback",
        token,
        {"profile": PROFILE},
    )
    if playback.status != 200:
        raise SystemExit(f"{server.label}: playback {playback.status}: {playback.body[:300]!r}")
    body = json.loads(playback.body)
    master = body["url"]
    master_text = server.client.request("GET", master).body.decode()
    variant_uri = next(line.strip() for line in master_text.splitlines() if line.strip() and not line.startswith("#"))
    variant = master.rstrip("/").rsplit("/", 1)[0] + "/" + variant_uri
    variant_text = server.client.request("GET", variant).body.decode()
    segment_uri = next(line.strip() for line in variant_text.splitlines() if line.strip() and not line.startswith("#"))
    segment = variant.rsplit("/", 1)[0] + "/" + segment_uri
    return {
        "token": token,
        "library": library,
        "movie_id": real["id"],
        "seeded_movie": "00000000-0000-4000-8000-000000000003",
        "playback_body": {"profile": PROFILE},
        "master": master,
        "segment": segment,
        "mode": body.get("mode"),
    }


def run_ab(server: Server, name: str, path: str, concurrency: int, body: dict | None = None,
           requests: int = REQUESTS) -> dict:
    cmd = [AB, "-k", "-n", str(requests), "-c", str(concurrency), "-s", "120", "-H", f"Cookie: {server.cookie}"]
    payload = None
    if body is not None:
        payload = Path(f"/tmp/perf-body-{server.label}-{name}.json")
        payload.write_text(json.dumps(body))
        cmd += ["-p", str(payload), "-T", "application/json"]
    cmd.append(f"http://127.0.0.1:{server.port}{path}")
    out = subprocess.run(cmd, capture_output=True, text=True, timeout=1800)
    text = out.stdout + out.stderr
    if out.returncode != 0:
        raise SystemExit(f"{server.label} {name} c{concurrency}: ab failed: {text[-800:]}")
    def grab(pattern: str) -> float:
        found = re.search(pattern, text)
        if not found:
            raise SystemExit(f"{server.label} {name} c{concurrency}: no {pattern!r} in ab output")
        return float(found.group(1))
    return {
        "endpoint": name,
        "requests": requests,
        "concurrency": concurrency,
        "rps": grab(r"Requests per second:\s+([0-9.]+)"),
        "p50_ms": grab(r"\n\s+50%\s+([0-9.]+)"),
        "p99_ms": grab(r"\n\s+99%\s+([0-9.]+)"),
        "failed": int(grab(r"Failed requests:\s+(\d+)")),
    }


def bench(server: Server, urls: dict) -> dict:
    # `titles` is the default sort: until O30 its correlated EXISTS was planned
    # from video_files_owner(owner_kind) on both servers, so it scanned all
    # 100k episode rows once per series and took seconds per request (11.5 s on
    # Go, 4.6 s on Rust, and a c16 batch of 32 did not finish in 120 s on Go).
    # The port now writes a nested EXISTS and answers in milliseconds; Go still
    # runs the old plan, so its share of this line is a few requests at
    # concurrency 1 — at 16 and 64 its answers exceed ab's socket timeout. Every
    # other line is identical for both servers.
    endpoints = [
        ("titles", "/api/v1/titles?limit=50", None,
         {1: {"go": 20, "rust": 2000}, 16: {"rust": 2000}, 64: {"rust": 2000}}),
        ("library_titles", f"/api/v1/libraries/{urls['library']}/titles?limit=50", None, {1: 2000, 16: 2000, 64: 2000}),
        ("search", "/api/v1/search?q=the", None, {1: 2000, 16: 2000, 64: 2000}),
        ("movie", f"/api/v1/movies/{urls['seeded_movie']}", None, {1: 2000, 16: 2000, 64: 2000}),
        ("playback", f"/api/v1/items/{urls['movie_id']}/playback", urls["playback_body"], {1: 2000, 16: 2000, 64: 2000}),
        ("master", urls["master"], None, {1: 2000, 16: 2000, 64: 2000}),
        ("segment", urls["segment"], None, {1: 2000, 16: 2000, 64: 2000}),
    ]
    rows = []
    for name, path, body, counts in endpoints:
        for concurrency, requests in counts.items():
            if isinstance(requests, dict):
                if server.label not in requests:
                    continue
                requests = requests[server.label]
            rows.append(run_ab(server, name, path, concurrency, body, requests))
            print(f"  {name:14} c{concurrency:<2} {rows[-1]['rps']:9.1f} rps  p50 {rows[-1]['p50_ms']:7.2f} ms  "
                  f"p99 {rows[-1]['p99_ms']:7.2f} ms  failed {rows[-1]['failed']}")
    return {"rows": rows, "peak_rss_kb": server.peak_rss_kb}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--go-bin", type=Path, required=True)
    parser.add_argument("--rust-bin", type=Path, required=True)
    parser.add_argument("--seed", type=Path, default=Path("/tmp/perf/seed/moss.db"))
    parser.add_argument("--out", type=Path, default=Path("/tmp/perf/results.json"))
    parser.add_argument("--only", choices=["go", "rust"], default=None)
    args = parser.parse_args()
    if not args.seed.is_file():
        raise SystemExit(f"perf_check: {args.seed} is missing; build it with parity/gotools/seedcatalog")
    if not os.access(AB, os.X_OK):
        raise SystemExit(f"perf_check: {AB} is not executable")

    root = Path("/tmp/perf")
    media = root / "media" / "Batman (1989)"
    media.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(CORPUS, media / "Batman (1989).mp4")
    web = root / "web"
    web.mkdir(parents=True, exist_ok=True)
    (web / "index.html").write_text("<!doctype html><title>perf</title>\n")

    results: dict = {}
    for label, binary in (("go", args.go_bin), ("rust", args.rust_bin)):
        if args.only and args.only != label:
            continue
        data = root / label / "data"
        if data.exists():
            shutil.rmtree(data)
        data.mkdir(parents=True)
        shutil.copyfile(args.seed, data / "moss.db")
        server = Server(label, binary, data, media, web, root / label / "moss.log")
        server.start()
        try:
            urls = prepare(server)
            server.sample_rss()
            print(f"{label}: catalog ready (playback mode {urls['mode']}), measuring")
            results[label] = bench(server, urls)
        finally:
            server.stop()
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(results, indent=2))
    print(f"results: {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
