#!/usr/bin/env python3
"""The c1 halves of plan 9.5 / step 10, measured the 9.5 way.

`perf_check.py` runs each line once, which is fine at c16/c64 (2000 requests
through 16 or 64 connections) but noisy at concurrency 1, where a playback
answer is under half a millisecond and `ab`'s percentiles are whole
milliseconds. 9.5 measured the c1 lines with five interleaved passes instead:
both servers stay up and every endpoint is measured once per round, so machine
drift lands on both.

    uv run python perf_c1.py --go-bin /tmp/moss-go --rust-bin ../target/release/moss

Prints, per endpoint, the median requests per second of each server and the
Rust/Go ratio, then every sample. The default titles sort gets a request count
Go can answer (one answer is ~12 s); everything else gets the full 2000.
"""

from __future__ import annotations

import argparse
import json
import shutil
import statistics
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))

from perf_check import REQUESTS, Server, prepare, run_ab, CORPUS  # noqa: E402

ROUNDS = 5

# name -> (path, body, requests per label)
ENDPOINTS = [
    ("titles", lambda u: ("/api/v1/titles?limit=50", None), {"go": 5, "rust": 1000}),
    (
        "library_titles",
        lambda u: (f"/api/v1/libraries/{u['library']}/titles?limit=50", None),
        {"go": REQUESTS, "rust": REQUESTS},
    ),
    ("search", lambda u: ("/api/v1/search?q=the", None), {"go": REQUESTS, "rust": REQUESTS}),
    ("movie", lambda u: (f"/api/v1/movies/{u['seeded_movie']}", None), {"go": REQUESTS, "rust": REQUESTS}),
    (
        "playback",
        lambda u: (f"/api/v1/items/{u['movie_id']}/playback", u["playback_body"]),
        {"go": REQUESTS, "rust": REQUESTS},
    ),
    ("master", lambda u: (u["master"], None), {"go": REQUESTS, "rust": REQUESTS}),
    ("segment", lambda u: (u["segment"], None), {"go": REQUESTS, "rust": REQUESTS}),
]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--go-bin", type=Path, required=True)
    parser.add_argument("--rust-bin", type=Path, required=True)
    parser.add_argument("--seed", type=Path, default=Path("/tmp/perf/seed/moss.db"))
    parser.add_argument("--out", type=Path, default=Path("/tmp/perf/results-c1.json"))
    args = parser.parse_args()
    if not args.seed.is_file():
        raise SystemExit(f"perf_c1: {args.seed} is missing; build it with parity/gotools/seedcatalog")

    root = Path("/tmp/perf")
    media = root / "media" / "Batman (1989)"
    media.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(CORPUS, media / "Batman (1989).mp4")
    web = root / "web"
    web.mkdir(parents=True, exist_ok=True)
    (web / "index.html").write_text("<!doctype html><title>perf</title>\n")

    servers: dict[str, tuple[Server, dict]] = {}
    try:
        for label, binary in (("go", args.go_bin), ("rust", args.rust_bin)):
            data = root / "c1" / label / "data"
            if data.exists():
                shutil.rmtree(data)
            data.mkdir(parents=True)
            shutil.copyfile(args.seed, data / "moss.db")
            server = Server(label, binary, data, media, web, root / "c1" / label / "moss.log")
            server.start()
            servers[label] = (server, prepare(server))

        samples: dict[tuple[str, str], list[float]] = {
            (label, name): [] for label in servers for name, _, _ in ENDPOINTS
        }
        for _ in range(ROUNDS):
            for label, (server, urls) in servers.items():
                for name, pick, counts in ENDPOINTS:
                    path, body = pick(urls)
                    row = run_ab(server, name, path, 1, body, counts[label])
                    samples[(label, name)].append(row["rps"])
            print(f"round {len(samples[('go', 'movie')])} done", flush=True)
    finally:
        for server, _ in servers.values():
            server.stop()

    results: dict[str, dict[str, list[float]]] = {"go": {}, "rust": {}}
    print(f"{'endpoint':16} {'go rps (median)':>18} {'rust rps (median)':>18} {'rust/go':>8}")
    for name, _, _ in ENDPOINTS:
        go = samples[("go", name)]
        rust = samples[("rust", name)]
        results["go"][name] = go
        results["rust"][name] = rust
        g, r = statistics.median(go), statistics.median(rust)
        print(f"{name:16} {g:18.1f} {r:18.1f} {r / g:8.3f}")
        print(f"   go   {[round(x) for x in go]}")
        print(f"   rust {[round(x) for x in rust]}")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(results, indent=2))
    print(f"results: {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
