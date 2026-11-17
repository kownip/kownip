"""Data-check fixtures (plan section 6), produced by the Go oracle.

(a) A SQLite database filled by Go moss, plus the exact browse and search
    answers it gives on that database. The answers are stored raw, so ids and
    timestamps line up with the file.
(b) argon2id hashes written by Go's own password code, with the passwords that
    verify and the ones that must not.
(c) The folded form of every Unicode scalar value, from Go's search folding.
(d) Signed-link and session-token-hash vectors.
"""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path
from typing import Any

GOTOOLS = [
    ("pwcheck", "passwords.json"),
    ("folddump", "search-fold.txt"),
    ("linkvectors", "signed-links.json"),
]

# Queries whose answers the Rust data check compares byte for byte on the
# fixture database. No normalisation: the database fixes every value.
FIXTURE_QUERIES = [
    "/healthz",
    "/api/v1/server",
    "/api/v1/libraries",
    "/api/v1/titles",
    "/api/v1/titles?sort=title",
    "/api/v1/titles?kind=movie&year=1989",
    "/api/v1/titles?genre=Action",
    "/api/v1/titles?cursor=broken",
    "/api/v1/rows",
    "/api/v1/rows/just_added",
    "/api/v1/rows/top_rated",
    "/api/v1/collections",
    "/api/v1/search?q=batman",
    "/api/v1/search?q=am%C3%A9lie",
    "/api/v1/search?q=amelie",
    "/api/v1/search?q=ocean%27s",
    "/api/v1/search?q=dune&limit=1",
    "/api/v1/search?q=zzz-no-such-title",
    "/api/v1/search?q=%E6%9D%B1%E4%BA%AC",
    "/api/v1/continue-watching",
    "/api/v1/admin/search?q=batman",
    "/api/v1/libraries/{lib_movies}/titles",
    "/api/v1/libraries/{lib_shows}/collections",
]


def module_root() -> Path:
    return Path(__file__).resolve().parents[3]


def write_data_fixture(env, client, *, out_dir: Path, variables: dict[str, str]) -> list[Path]:
    if env.db != "sqlite":
        raise RuntimeError("the data fixture is built on SQLite only")
    sqlite_dir = out_dir / "sqlite"
    sqlite_dir.mkdir(parents=True, exist_ok=True)
    db = env.data_dir / "moss.db"
    if not db.is_file():
        raise RuntimeError(f"fixtures: {db} is missing")
    # Fold the WAL into the main file so the copy is self-contained.
    import sqlite3

    with sqlite3.connect(db) as conn:
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    shutil.copyfile(db, sqlite_dir / "moss.db")

    token = variables.get("admin_token", "")
    auth = {"Authorization": f"Bearer {token}"} if token else {}

    def get(path: str):
        return client.request("GET", path, headers=auth)

    series_id = variables.get("series_breaking_bad", "")
    series = get(f"/api/v1/series/{series_id}")
    season_id = ""
    episode_id = ""
    if series.status == 200:
        detail = json.loads(series.body)
        if detail.get("seasons"):
            season_id = detail["seasons"][0]["id"]
            episodes = get(f"/api/v1/seasons/{season_id}/episodes")
            if episodes.status == 200 and json.loads(episodes.body).get("items"):
                episode_id = json.loads(episodes.body)["items"][0]["id"]

    paths = list(FIXTURE_QUERIES)
    paths += [
        f"/api/v1/series/{series_id}",
        f"/api/v1/seasons/{season_id}/episodes",
        f"/api/v1/episodes/{episode_id}",
    ]
    answers: list[dict[str, Any]] = []
    for query in paths:
        path = query.format(
            lib_movies=variables.get("lib_movies", ""), lib_shows=variables.get("lib_shows", "")
        )
        resp = get(path)
        answers.append(
            {
                "path": path,
                "status": resp.status,
                "content_type": resp.header("Content-Type"),
                "body": resp.body.decode("utf-8") if resp.body else "",
            }
        )
    (sqlite_dir / "browse-search.json").write_text(
        json.dumps(
            {
                "note": "raw answers from Go moss on the moss.db beside this file",
                "ids": {
                    "library_movies": variables.get("lib_movies", ""),
                    "library_shows": variables.get("lib_shows", ""),
                    "series": series_id,
                    "season": season_id,
                    "episode": episode_id,
                },
                "queries": answers,
            },
            indent=1,
            ensure_ascii=False,
        )
        + "\n"
    )
    return [sqlite_dir / "moss.db", sqlite_dir / "browse-search.json"]


def write_code_fixtures(out_dir: Path) -> list[Path]:
    """Run the Go helpers (they call moss's own internal functions)."""
    root = module_root()
    out_dir.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    for tool, filename in GOTOOLS:
        target = out_dir / filename
        if target.exists():
            target.unlink()
        result = subprocess.run(
            ["go", "run", f"./parity/gotools/{tool}", str(target)],
            cwd=root,
            capture_output=True,
            text=True,
        )
        if result.returncode != 0:
            raise RuntimeError(f"gotools/{tool} failed: {result.stderr.strip()}")
        written.append(target)
    return written
