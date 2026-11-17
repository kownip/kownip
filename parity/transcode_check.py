#!/usr/bin/env python3
"""Plan 9.3.3: the transcode path, Go moss against Rust moss.

Both servers start on a fresh SQLite data dir with `MOSS_FFMPEG_PATH` set, get a
movies library from the parity fixture, and are asked for one movie at a forced
transcode preset (`quality: 720p`, which never falls back to a remux). The
script fetches the master playlist and the first two segments and decodes each
segment with ffprobe. Encoder bytes are not compared: ffmpeg's output is not a
contract. Status, content type, the playlist text (ids normalised), the segment
count and ffprobe's codec/geometry are.

    uv run python transcode_check.py --go-bin /tmp/moss-go --rust-bin ../target/release/moss
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urljoin

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))

from moss_parity.client import Client  # noqa: E402
from moss_parity.server import RunEnv  # noqa: E402

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
HEX = re.compile(r"\b[0-9a-f]{32,}\b")
TOKEN = re.compile(r"(?<=/video/)[A-Za-z0-9_\-.~]+")
EXTINF = re.compile(r"#EXTINF:[0-9.]+")
BYTERANGE = re.compile(r"#EXT-X-BYTERANGE:[0-9@]+")

PROFILE = {
    "protocols": ["hls"],
    "packagers": ["fmp4"],
    "video_codecs": ["h264"],
    "audio_codecs": ["aac"],
}


def normalise(text: str) -> str:
    text = UUID.sub("<id>", text)
    text = HEX.sub("<hex>", text)
    text = TOKEN.sub("<token>", text)
    text = EXTINF.sub("#EXTINF:<num>", text)
    text = BYTERANGE.sub("#EXT-X-BYTERANGE:<num>", text)
    # The media playlist may carry a byte offset in the segment URIs.
    return re.sub(r"\.m4s\?[^\s]*", ".m4s", text)


def request(client: Client, method: str, path: str, headers: dict[str, str], body: bytes | None = None):
    """One request, retried while a transcode is still warming up."""
    last = None
    for _ in range(60):
        resp = client.request(method, path, headers=headers, body=body)
        if resp.status < 500:
            return resp
        last = resp
        time.sleep(0.25)
    return last


def run_one(label: str, binary: Path, stub: Path, ffmpeg: str, root: Path) -> dict:
    env = RunEnv(root=root, db="sqlite", moss_bin=binary, stub_bin=stub, ffmpeg_path=ffmpeg)
    env.build_fixtures()
    env.start()
    client = Client("127.0.0.1", env.moss_port, timeout=60.0)
    out: dict = {"label": label}
    try:
        setup = client.request(
            "POST",
            "/api/v1/auth/setup",
            headers={"Content-Type": "application/json"},
            body=json.dumps(
                {
                    "setup_code": "moss-parity-setup-code",
                    "username": "admin",
                    "display_name": "Admin",
                    "password": "parity-admin-password",
                }
            ).encode(),
        )
        if setup.status != 200:
            raise SystemExit(f"{label}: setup answered {setup.status}: {setup.body[:300]!r}")
        token = json.loads(setup.body)["token"]
        auth = {"Authorization": f"Bearer {token}"}

        created = client.request(
            "POST",
            "/api/v1/libraries",
            headers={**auth, "Content-Type": "application/json"},
            body=json.dumps(
                {"name": "Movies", "kind": "movies", "root_path": str(env.movies_dir), "scan_interval_s": 0}
            ).encode(),
        )
        if created.status != 201:
            raise SystemExit(f"{label}: library create answered {created.status}: {created.body[:300]!r}")
        library = json.loads(created.body)["id"]
        scan = client.request("POST", f"/api/v1/libraries/{library}/scan", headers=auth)
        if scan.status != 202:
            raise SystemExit(f"{label}: scan answered {scan.status}: {scan.body[:300]!r}")
        job = json.loads(scan.body)["id"]
        for _ in range(600):
            state = json.loads(
                request(client, "GET", f"/api/v1/jobs/{job}", auth).body
            )["state"]
            if state in {"completed", "failed", "canceled"}:
                break
            time.sleep(0.05)
        else:
            raise SystemExit(f"{label}: the scan did not finish")
        for _ in range(600):
            jobs = json.loads(request(client, "GET", "/api/v1/jobs?kind=metadata", auth).body)["items"]
            mine = [j for j in jobs if j["key"] == library]
            if mine and all(j["state"] in {"completed", "failed", "canceled"} for j in mine):
                break
            time.sleep(0.05)

        titles = json.loads(request(client, "GET", "/api/v1/titles?limit=50", auth).body)["items"]
        movies = [t for t in titles if t["kind"] == "movie"]
        if not movies:
            raise SystemExit(f"{label}: the scan found no movie")
        # A 12 s file gives the transcode three segments; tiny_3s.mp4 fits in
        # one, which would make "the first two segments" impossible.
        movie = next((t for t in movies if "Ocean" in t["title"]), None) or next(
            (t for t in movies if "Dune" not in t["title"]), movies[0]
        )
        out["movie"] = movie["title"]

        playback = request(
            client,
            "POST",
            f"/api/v1/items/{movie['id']}/playback",
            {**auth, "Content-Type": "application/json"},
            json.dumps({"profile": PROFILE, "quality": "720p"}).encode(),
        )
        body = json.loads(playback.body) if playback.status == 200 else None
        out["playback"] = {
            "status": playback.status,
            "mode": body.get("mode") if body else None,
            "packager": body.get("packager") if body else None,
            "processing": body.get("processing") if body else None,
            "output": body.get("output") if body else None,
        }
        if playback.status != 200 or out["playback"]["mode"] != "transcode":
            out["error"] = playback.body[:400].decode("utf-8", "replace")
            return out

        url = body["url"]
        master = request(client, "GET", url, {})
        out["master"] = {
            "status": master.status,
            "content_type": master.header("Content-Type"),
            "body": normalise(master.body.decode("utf-8", "replace")),
        }
        variant_uri = next(
            (line.strip() for line in out["master"]["body"].splitlines() if line.strip() and not line.startswith("#")),
            None,
        )
        if variant_uri is None:
            out["error"] = "the master playlist has no variant"
            return out
        variant = request(client, "GET", urljoin(url, variant_uri), {})
        out["variant"] = {
            "status": variant.status,
            "content_type": variant.header("Content-Type"),
            "body": normalise(variant.body.decode("utf-8", "replace")),
        }
        segments = []
        for line in out["variant"]["body"].splitlines():
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            segments.append(line)
            if len(segments) == 2:
                break
        # fMP4 fragments need the init segment: an .m4s on its own has no
        # track headers, so ffprobe cannot decode it.
        init_uri = None
        match = re.search(r'#EXT-X-MAP:URI="([^"]+)"', out["variant"]["body"])
        if match:
            init_uri = match.group(1)
        init = b""
        if init_uri:
            init_resp = request(client, "GET", urljoin(urljoin(url, variant_uri), init_uri), {})
            out["init"] = {
                "status": init_resp.status,
                "content_type": init_resp.header("Content-Type"),
                "size": len(init_resp.body),
            }
            init = init_resp.body
        out["segments"] = []
        for uri in segments:
            resp = request(client, "GET", urljoin(urljoin(url, variant_uri), uri), {})
            probe = subprocess.run(
                ["ffprobe", "-v", "error", "-show_entries", "stream=codec_type,codec_name,height,width",
                 "-of", "default=noprint_wrappers=1", "-"],
                input=init + resp.body,
                capture_output=True,
                timeout=30,
            )
            out["segments"].append(
                {
                    "status": resp.status,
                    "content_type": resp.header("Content-Type"),
                    "size": len(resp.body),
                    "ffprobe_rc": probe.returncode,
                    "ffprobe": probe.stdout.decode("utf-8", "replace").replace("\n", " ").strip(),
                }
            )
        return out
    finally:
        env.cleanup()


def compare(go: dict, rust: dict) -> list[str]:
    problems = []
    if go.get("playback") != rust.get("playback"):
        problems.append(f"playback differs: {go.get('playback')} vs {rust.get('playback')}")
    if go.get("master") != rust.get("master"):
        problems.append("the master playlist differs")
    if go.get("variant") != rust.get("variant"):
        problems.append("the media playlist differs")
    if go.get("init") != rust.get("init"):
        problems.append(f"init segment: {go.get('init')} vs {rust.get('init')}")
    go_segments, rust_segments = go.get("segments") or [], rust.get("segments") or []
    if len(go_segments) != len(rust_segments) or len(go_segments) < 2:
        problems.append(f"segment count: {len(go_segments)} vs {len(rust_segments)}")
    for index, (a, b) in enumerate(zip(go_segments, rust_segments)):
        for key in ("status", "content_type", "ffprobe_rc", "ffprobe"):
            if a[key] != b[key]:
                problems.append(f"segment {index} {key}: {a[key]!r} vs {b[key]!r}")
        if a["size"] == 0 or b["size"] == 0:
            problems.append(f"segment {index} is empty")
        if a["ffprobe_rc"] != 0 or b["ffprobe_rc"] != 0:
            problems.append(f"segment {index} does not decode")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--go-bin", type=Path, required=True)
    parser.add_argument("--rust-bin", type=Path, required=True)
    parser.add_argument("--stub-bin", type=Path, default=Path("/tmp/tmdb-stub-go"))
    parser.add_argument("--out", type=Path, default=Path("/tmp/transcode-check.json"))
    args = parser.parse_args()

    ffmpeg = shutil.which("ffmpeg")
    if ffmpeg is None:
        raise SystemExit("transcode_check: ffmpeg is not installed")
    tmp = Path(tempfile.mkdtemp(prefix="moss-transcode-"))
    try:
        go = run_one("go", args.go_bin, args.stub_bin, ffmpeg, tmp / "go")
        rust = run_one("rust", args.rust_bin, args.stub_bin, ffmpeg, tmp / "rust")
        problems = compare(go, rust)
        args.out.write_text(json.dumps({"go": go, "rust": rust, "problems": problems}, indent=2))
        print(json.dumps({"go": go["playback"], "rust": rust["playback"], "problems": problems}, indent=2))
        print(f"full result: {args.out}")
        if problems:
            for problem in problems:
                print(f"DIFF: {problem}")
            return 1
        print("transcode check clean: status, playlists, segment count and ffprobe agree")
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
