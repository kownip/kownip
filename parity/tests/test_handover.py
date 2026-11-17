"""Plan 9.2.3: a data directory written by one server is read by the other.

For each direction — Rust writes then Go reads, Go writes then Rust reads — a
fresh data directory gets the first half of a real session (setup, users, a
library and its scan, a progress write) from one server, and the other server
then reads it back: libraries, titles, progress, the session cookie and a
fresh sign-in with the password the first server stored. The `schema_migrations`
rows are compared before and after the second server starts, which must apply
none.

Run it with:

    MOSS_PARITY_GO_BIN=/tmp/moss-go \\
    MOSS_PARITY_MOSS_BIN=../target/release/moss \\
    uv run pytest tests/test_handover.py -q

The Postgres half needs `MOSS_PARITY_HANDOVER_PG=1` and the parity container
(`uv run moss-parity pg up`); it creates a throwaway database per direction.
"""

from __future__ import annotations

import os
import shutil
import sqlite3
import subprocess
import tempfile
from pathlib import Path

import pytest

from moss_parity.datacheck import (
    PASSWORD,
    SETUP_CODE,
    USERNAME,
    Server,
    wait_for_job,
)

ROOT = Path(__file__).resolve().parents[2]
# The same corpus convention as the crate's scan and playback parity tests: the
# media comes from the vod tree's generated corpus, which the caller names.
CORPUS_CANDIDATES = [
    ROOT.parent / "vod" / "tests" / "corpus" / "files",
]
CORPUS = Path(
    os.environ.get("MOSS_TEST_CORPUS")
    or next((path for path in CORPUS_CANDIDATES if path.is_dir()), CORPUS_CANDIDATES[0])
)
PG_CONTAINER = os.environ.get("MOSS_PARITY_PG_CONTAINER", "moss-parity-pg")
PG_DSN_BASE = os.environ.get(
    "MOSS_PARITY_PG_DSN_BASE", "postgres://postgres:moss@127.0.0.1:55433"
)
POSITION_MS = 123_456


def _rust_bin() -> Path:
    return Path(
        os.environ.get("MOSS_PARITY_MOSS_BIN", str(ROOT / "target" / "release" / "moss"))
    ).resolve()


def _go_bin() -> Path:
    return Path(os.environ.get("MOSS_PARITY_GO_BIN", "")).resolve()


def _binaries() -> tuple[Path, Path]:
    go, rust = _go_bin(), _rust_bin()
    if not go.is_file():
        pytest.skip("MOSS_PARITY_GO_BIN is not a binary")
    if not rust.is_file():
        pytest.skip(f"the Rust binary is not built: {rust}")
    return go, rust


def _library_files(work: Path) -> Path:
    """Two corpus files in a directory of their own."""
    if not CORPUS.is_dir():
        pytest.skip(f"no corpus at {CORPUS} (set MOSS_TEST_CORPUS)")
    library = work / "library"
    library.mkdir(parents=True)
    # Two distinct names, so the scan makes two titles: the walk names a movie
    # after its file.
    for source_name, wanted in (("avc_aac.mp4", "Alpha.mp4"), ("avc_aac.mkv", "Beta.mkv")):
        source = CORPUS / source_name
        if not source.is_file():
            pytest.skip(f"corpus file missing: {source}")
        shutil.copyfile(source, library / wanted)
    return library


def _psql(database: str, sql: str) -> str:
    done = subprocess.run(
        [
            "docker",
            "exec",
            PG_CONTAINER,
            "psql",
            "-U",
            "postgres",
            "-d",
            database,
            "-v",
            "ON_ERROR_STOP=1",
            "-Atc",
            sql,
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 0, f"psql {sql}: {done.stderr}"
    return done.stdout.strip()


def _rows(server: Server) -> list[tuple[str, str]]:
    """The schema_migrations rows of the data the server is using."""
    if server.dsn.startswith("postgres"):
        database = server.dsn.rsplit("/", 1)[-1]
        out = _psql(database, "SELECT version, applied_at FROM schema_migrations ORDER BY version")
        return [tuple(line.split("|")) for line in out.splitlines() if line]
    with sqlite3.connect(server.dsn) as db:
        return list(db.execute("SELECT version, applied_at FROM schema_migrations ORDER BY version"))


def write_half(server: Server, library: Path) -> dict:
    """Setup, a user, a library and its scan, and a progress write."""
    state = server.get("/api/v1/auth/setup")
    assert state.status == 200 and state.json() == {"needs_setup": True}, state.text

    setup = server.request(
        "POST",
        "/api/v1/auth/setup",
        body={
            "setup_code": SETUP_CODE,
            "username": USERNAME,
            "display_name": "Hand-over",
            "password": PASSWORD,
        },
    )
    assert setup.status == 200, f"setup: {setup.status} {setup.text[:400]}"
    token = setup.json()["token"]
    assert setup.json()["user"]["is_admin"] is True

    created = server.request(
        "POST",
        "/api/v1/libraries",
        token=token,
        body={
            "name": "Hand-over",
            "kind": "movies",
            "root_path": str(library),
            "scan_interval_s": 0,
        },
    )
    assert created.status == 201, f"create library: {created.status} {created.text[:400]}"
    library_id = created.json()["id"]

    scan = server.request("POST", f"/api/v1/libraries/{library_id}/scan", token=token)
    assert scan.status == 202, f"scan: {scan.status} {scan.text[:400]}"
    job = wait_for_job(server, token, kind="scan", key=library_id)
    assert job["state"] == "completed", f"scan job: {job}"
    assert job["result"]["added"] == 2, job["result"]

    titles = server.get(f"/api/v1/libraries/{library_id}/titles?sort=title&limit=10", token=token)
    assert titles.status == 200, titles.text[:400]
    items = titles.json()["items"]
    assert len(items) == 2, items
    movie_id = items[0]["id"]

    progress = server.request(
        "PUT",
        f"/api/v1/items/{movie_id}/progress",
        token=token,
        body={"position_ms": POSITION_MS, "duration_ms": 7_200_000},
    )
    assert progress.status == 200, f"progress: {progress.status} {progress.text[:400]}"

    return {
        "token": token,
        "library_id": library_id,
        "movie_id": movie_id,
        "title": items[0]["title"],
    }


def read_half(server: Server, state: dict) -> None:
    """The reads that must work on a database the other server wrote."""
    token = state["token"]

    me = server.get("/api/v1/auth/me", token=token)
    assert me.status == 200, f"me with the other server's cookie: {me.status} {me.text[:300]}"
    assert me.json()["username"] == USERNAME
    assert me.json()["is_admin"] is True

    libraries = server.get("/api/v1/libraries", token=token)
    assert libraries.status == 200, libraries.text[:300]
    listed = {library["id"]: library for library in libraries.json()["items"]}
    assert state["library_id"] in listed, "the library the other server created is missing"
    assert listed[state["library_id"]]["counts"]["movies"] == 2

    titles = server.get(
        f"/api/v1/libraries/{state['library_id']}/titles?sort=title&limit=10", token=token
    )
    assert titles.status == 200, titles.text[:300]
    items = titles.json()["items"]
    assert len(items) == 2, items
    assert state["movie_id"] in {item["id"] for item in items}

    detail = server.get(f"/api/v1/movies/{state['movie_id']}", token=token)
    assert detail.status == 200, f"movie detail: {detail.status} {detail.text[:300]}"

    progress = server.get(f"/api/v1/items/{state['movie_id']}/progress", token=token)
    assert progress.status == 200, f"progress read: {progress.status} {progress.text[:300]}"
    assert progress.json()["position_ms"] == POSITION_MS, progress.text[:300]

    watching = server.get("/api/v1/continue-watching", token=token)
    assert watching.status == 200, watching.text[:300]
    assert state["movie_id"] in {item["item_id"] for item in watching.json()["items"]}

    login = server.request(
        "POST",
        "/api/v1/auth/login",
        body={"username": USERNAME, "password": PASSWORD},
    )
    assert login.status == 200, f"sign-in with the other server's password: {login.text[:300]}"
    fresh = login.json()["token"]
    me_again = server.get("/api/v1/auth/me", token=fresh)
    assert me_again.status == 200 and me_again.json()["username"] == USERNAME


def _direction(work: Path, writer: Server, reader: Server, library: Path) -> None:
    writer.start()
    try:
        state = write_half(writer, library)
    finally:
        writer.stop()

    before = _rows(writer)
    assert before, "the first server applied the migrations"

    reader.start()
    try:
        read_half(reader, state)
        after = _rows(reader)
    finally:
        reader.stop()
    assert after == before, "the second server re-ran a migration"


def _sqlite_test(work: Path) -> None:
    go_bin, rust_bin = _binaries()
    library = _library_files(work)
    for direction, writer_bin, reader_bin in (
        ("rust writes, go reads", rust_bin, go_bin),
        ("go writes, rust reads", go_bin, rust_bin),
    ):
        data = work / direction.replace(" ", "-").replace(",", "")
        writer = Server("writer", writer_bin, data / "run", log_dir=work / "logs")
        reader = Server("reader", reader_bin, data / "run", log_dir=work / "logs")
        _direction(work, writer, reader, library)
        shutil.rmtree(data / "run", ignore_errors=True)
        shutil.rmtree(data / "run" / "logs", ignore_errors=True)


def test_sqlite_hand_over_in_both_directions() -> None:
    work = Path(tempfile.mkdtemp(prefix="moss-handover-"))
    try:
        _sqlite_test(work)
    finally:
        shutil.rmtree(work, ignore_errors=True)


@pytest.mark.skipif(
    os.environ.get("MOSS_PARITY_HANDOVER_PG") != "1",
    reason="MOSS_PARITY_HANDOVER_PG is not 1 (the parity Postgres container)",
)
def test_postgres_hand_over_in_both_directions() -> None:
    go_bin, rust_bin = _binaries()
    work = Path(tempfile.mkdtemp(prefix="moss-handover-pg-"))
    try:
        library = _library_files(work)
        for index, (writer_bin, reader_bin) in enumerate(
            ((rust_bin, go_bin), (go_bin, rust_bin)), start=1
        ):
            database = f"moss_handover_{os.getpid()}_{index}"
            _psql("postgres", f'DROP DATABASE IF EXISTS "{database}"')
            _psql("postgres", f'CREATE DATABASE "{database}"')
            try:
                dsn = f"{PG_DSN_BASE}/{database}"
                writer = Server("writer", writer_bin, work / f"pg{index}", dsn=dsn)
                reader = Server("reader", reader_bin, work / f"pg{index}", dsn=dsn)
                _direction(work, writer, reader, library)
            finally:
                _psql("postgres", f'DROP DATABASE IF EXISTS "{database}"')
    finally:
        shutil.rmtree(work, ignore_errors=True)
