"""Plan 9.2.2: both servers answer the same over the developer's real database.

The original database is never opened: it is copied, together with its images,
to a temporary directory, a parity administrator and session are added to the
copy (so nothing has to know a real password), and two further copies are run
by Go moss and Rust moss. Every request below is made to both servers and their
status and normalised bodies are compared.

Run it with the two binaries set:

    MOSS_PARITY_REAL_DB=/Users/littlerandom/development/kownip/.data/moss.db \\
    MOSS_PARITY_GO_BIN=/tmp/moss-go \\
    MOSS_PARITY_MOSS_BIN=../target/release/moss \\
    uv run pytest tests/test_realdb.py -q

Without `MOSS_PARITY_REAL_DB` the module skips.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import urllib.parse
from pathlib import Path

import pytest

from moss_parity.datacheck import Comparison, Server, copy_database

ROOT = Path(__file__).resolve().parents[2]
REAL = os.environ.get("MOSS_PARITY_REAL_DB")

pytestmark = pytest.mark.skipif(
    not REAL, reason="MOSS_PARITY_REAL_DB is not set (the developer's moss.db)"
)


def _rust_bin() -> Path:
    return Path(
        os.environ.get("MOSS_PARITY_MOSS_BIN", str(ROOT / "target" / "release" / "moss"))
    ).resolve()


def _go_bin() -> Path:
    value = os.environ.get("MOSS_PARITY_GO_BIN")
    return Path(value).resolve() if value else Path("")


def _seed_admin(work: Path, db: Path) -> str:
    """Adds the parity administrator and a session to a copy, through the store."""
    binary = work / "seedadmin"
    build = subprocess.run(
        ["go", "build", "-o", str(binary), "./parity/gotools/seedadmin"],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    assert build.returncode == 0, f"go build seedadmin: {build.stderr}"
    seeded = subprocess.run(
        [str(binary), "-db", str(db)], capture_output=True, text=True, check=False
    )
    assert seeded.returncode == 0, f"seedadmin: {seeded.stderr}"
    return json.loads(seeded.stdout)["token"]


@pytest.fixture(scope="module")
def servers():
    real = Path(REAL)
    source = real if real.is_dir() else real.parent
    go_bin, rust_bin = _go_bin(), _rust_bin()
    if not go_bin.is_file() or not rust_bin.is_file():
        pytest.skip(f"both binaries are needed: go={go_bin} rust={rust_bin}")
    if not (source / "moss.db").is_file():
        pytest.skip(f"{source} has no moss.db")

    work = Path(tempfile.mkdtemp(prefix="moss-realdb-"))
    original = {
        path.name: (path.stat().st_size, path.stat().st_mtime_ns)
        for path in source.glob("moss.db*")
    }
    try:
        base = work / "base"
        copy_database(source, base)
        token = _seed_admin(work, base / "moss.db")
        go_copy = work / "go"
        rust_copy = work / "rust"
        shutil.copytree(base, go_copy)
        shutil.copytree(base, rust_copy)

        go = Server("moss-go", go_bin, go_copy, log_dir=work / "logs")
        rust = Server("moss-rust", rust_bin, rust_copy, log_dir=work / "logs")
        go.start()
        rust.start()
        try:
            yield go, rust, token, work
        finally:
            go.stop()
            rust.stop()
    finally:
        shutil.rmtree(work, ignore_errors=True)
        # The check must never have written the developer's database.
        assert {
            path.name: (path.stat().st_size, path.stat().st_mtime_ns)
            for path in source.glob("moss.db*")
        } == original


def _titles(server: Server, token: str, query: str) -> list[dict]:
    reply = server.get(f"/api/v1/titles?{query}", token=token)
    assert reply.status == 200, f"titles {query}: {reply.status} {reply.text[:400]}"
    return reply.json()["items"]


def test_the_real_database_answers_identically(servers) -> None:
    go, rust, token, work = servers
    comparison = Comparison(
        left=_normaliser(),
        right=_normaliser(),
    )

    # -- the basics ---------------------------------------------------
    comparison.compare("healthz", go.get("/healthz"), rust.get("/healthz"))
    comparison.compare(
        "/api/v1/server",
        go.get("/api/v1/server"),
        rust.get("/api/v1/server"),
        numbers=["uptime_s"],
    )

    # -- libraries ----------------------------------------------------
    go_libraries = go.get("/api/v1/libraries", token=token)
    rust_libraries = rust.get("/api/v1/libraries", token=token)
    comparison.compare("libraries", go_libraries, rust_libraries)
    assert go_libraries.status == 200, go_libraries.text[:400]
    libraries = go_libraries.json()["items"]
    assert libraries, "the real database has no libraries to compare"
    pages = 0
    second_pages = 0
    for library in libraries:
        # A small page keeps the second page reachable: the developer's
        # libraries mostly hold fewer than twenty titles.
        for page in (1, 2):
            query = "sort=title&limit=2"
            if page == 2:
                first = go.get(f"/api/v1/libraries/{library['id']}/titles?{query}", token=token)
                cursor = first.json().get("next_cursor")
                if not cursor:
                    continue
                query = f"sort=title&limit=2&cursor={urllib.parse.quote(cursor)}"
                second_pages += 1
            pages += 1
            comparison.compare(
                f"library {library['name']} titles page {page}",
                go.get(f"/api/v1/libraries/{library['id']}/titles?{query}", token=token),
                rust.get(f"/api/v1/libraries/{library['id']}/titles?{query}", token=token),
            )

    # -- one movie and one series -------------------------------------
    movies = _titles(go, token, "kind=movie&sort=title&limit=5")
    assert movies, "the real database has no movies to compare"
    movie_id = movies[0]["id"]
    go_movie = go.get(f"/api/v1/movies/{movie_id}", token=token)
    assert go_movie.status == 200, f"movie detail: {go_movie.status} {go_movie.text[:300]}"
    comparison.compare(
        f"movie {movie_id}", go_movie, rust.get(f"/api/v1/movies/{movie_id}", token=token)
    )

    series = _titles(go, token, "kind=series&sort=title&limit=5")
    assert series, "the real database has no series to compare"
    with_seasons = None
    for item in series:
        detail = go.get(f"/api/v1/series/{item['id']}", token=token)
        if detail.status == 200 and detail.json().get("seasons"):
            with_seasons = item["id"]
            break
    series_id = with_seasons or series[0]["id"]
    go_series = go.get(f"/api/v1/series/{series_id}", token=token)
    assert go_series.status == 200, f"series detail: {go_series.status}"
    assert go_series.json().get("seasons"), "the series detail must carry its seasons"
    comparison.compare(
        f"series {series_id} with its seasons",
        go_series,
        rust.get(f"/api/v1/series/{series_id}", token=token),
    )

    # -- search, for three titles that exist --------------------------
    searchable = [movie["title"] for movie in movies[:2]] + [series[0]["title"]]
    for title in searchable:
        query = urllib.parse.quote(title)
        go_search = go.get(f"/api/v1/search?q={query}", token=token)
        assert go_search.status == 200, f"search {title!r}: {go_search.status}"
        assert go_search.json().get("items"), f"search {title!r} found nothing"
        comparison.compare(
            f"search {title!r}",
            go_search,
            rust.get(f"/api/v1/search?q={query}", token=token),
        )

    # -- continue watching --------------------------------------------
    go_continue = go.get("/api/v1/continue-watching", token=token)
    assert go_continue.status == 200, f"continue-watching: {go_continue.status}"
    comparison.compare(
        "continue-watching", go_continue, rust.get("/api/v1/continue-watching", token=token)
    )

    # -- the admin dashboard, without the process resources ------------
    go_dashboard = go.get("/api/v1/admin/dashboard", token=token)
    assert go_dashboard.status == 200, f"dashboard: {go_dashboard.status}"
    comparison.compare(
        "admin dashboard",
        go_dashboard,
        rust.get("/api/v1/admin/dashboard", token=token),
        drop=("resources",),
        numbers=["uptime_s", "duration_ms", "bitrate_bps"],
    )

    if comparison.diffs:
        (work / "realdb-diffs.txt").write_text("\n".join(comparison.diffs))
    comparison.assert_clean()
    assert pages >= len(libraries), "the first page of every library was compared"
    assert second_pages >= 1, "at least one library had a second page to compare"
    assert comparison.checked >= 18


def _normaliser():
    from datetime import datetime, timezone

    from moss_parity.normalise import Normaliser

    now = datetime.now(timezone.utc)
    return Normaliser(now, now, substitutions=[])
