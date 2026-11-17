"""Command line: record, replay, coverage, fixtures, postgres container."""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

from . import allowances as allowances_mod
from . import fixtures as fixtures_mod
from . import record as record_mod
from .coverage import format_report, load_spec
from .runner import RunError, run_scenario
from .scenario import Scenario, ScenarioError
from .server import PG_CONTAINER, PG_DSN, RunEnv, default_root


def _worktree_root() -> Path:
    return Path(__file__).resolve().parents[3]


def _spec_path() -> Path:
    return _worktree_root() / "api" / "openapi.yaml"


def _default_scenario() -> Path:
    return Path(__file__).resolve().parents[2] / "scenario.yaml"


def _fixtures_dir() -> Path:
    return Path(__file__).resolve().parents[2] / "fixtures"


def _run(args, *, record: bool, allowances=None) -> int:
    moss_bin = Path(args.moss_bin).resolve()
    if not moss_bin.is_file():
        print(f"moss-parity: --moss-bin is not a file: {moss_bin}", file=sys.stderr)
        return 2
    stub_bin = Path(args.stub_bin).resolve() if args.stub_bin else None
    if stub_bin is not None and not stub_bin.is_file():
        print(f"moss-parity: --stub-bin is not a file: {stub_bin}", file=sys.stderr)
        return 2
    scenario = Scenario.load(Path(args.scenario))
    root = Path(args.root) if args.root else default_root(args.db)
    env = RunEnv(
        root=root,
        db=args.db,
        moss_bin=moss_bin,
        stub_bin=stub_bin,
        dsn=args.pg_dsn,
        keep_data=args.keep,
    )
    env.reset_database()
    env.build_fixtures()
    try:
        env.start(timeout=args.start_timeout)
        result = run_scenario(env, scenario, verbose=args.verbose, allowances=allowances)
        from .client import Client

        client = Client("127.0.0.1", env.moss_port)
        spec_version = ""
        resp = client.request("GET", "/api/v1/server")
        if resp.status == 200:
            spec_version = json.loads(resp.body).get("spec_version", "")
        meta = {
            "db": args.db,
            "moss_bin": str(moss_bin),
            "stub_bin": str(stub_bin) if stub_bin else None,
            "scenario": str(Path(args.scenario).resolve()),
            "spec_version": spec_version,
        }
        out = Path(args.out)
        path = record_mod.save_recording(out, result, meta=meta)
        print(f"recorded {len(result.steps)} requests in {path}")
        print(f"run directory: {env.root}")
        return 0
    except (RunError, ScenarioError, RuntimeError) as exc:
        _show_logs(env)
        print(f"moss-parity: {exc}", file=sys.stderr)
        return 1
    finally:
        env.cleanup()


def _show_logs(env: RunEnv) -> None:
    log = env.log_dir / "moss.log"
    if log.is_file():
        tail = log.read_text(errors="replace").strip().splitlines()[-20:]
        if tail:
            print("last moss log lines:", file=sys.stderr)
            for line in tail:
                print("  " + line, file=sys.stderr)


def cmd_record(args) -> int:
    return _run(args, record=True)


def _default_allowances() -> Path:
    return Path(__file__).resolve().parents[2] / "allowances.yaml"


def _allowances_for(args) -> tuple[allowances_mod.Allowances | None, Path | None]:
    """The allowances file for a replay, and the SQLite recording it needs."""
    if args.no_allowances:
        return None, None
    path = Path(args.allowances)
    sqlite_path = None
    if path.is_file():
        allowances = allowances_mod.load_for(args.db, path)
        needs_sqlite = any(e.relaxes == "substitute-sqlite" for e in allowances.entries)
        if needs_sqlite:
            default = Path(args.recording).resolve().parent / "sqlite"
            sqlite_path = Path(args.sqlite_recording) if args.sqlite_recording else default
            if not (sqlite_path / record_mod.RECORDING_FILE).is_file():
                print(
                    f"moss-parity: --sqlite-recording is not a recording: {sqlite_path}",
                    file=sys.stderr,
                )
        return allowances, sqlite_path
    if args.allowances != str(_default_allowances()):
        print(f"moss-parity: --allowances is not a file: {path}", file=sys.stderr)
        raise SystemExit(2)
    return None, None


def cmd_replay(args) -> int:
    allowances, sqlite_path = _allowances_for(args)
    code = _run(args, record=False, allowances=allowances)
    if code != 0:
        return code
    replayed = Path(args.out)
    report = record_mod.diff_files(
        Path(args.recording),
        replayed,
        allowances=allowances,
        sqlite_path=sqlite_path,
    )
    print(record_mod.format_report(report))
    if args.keep_replay:
        print(f"replay recording kept in {replayed}")
    elif replayed.exists():
        shutil.rmtree(replayed, ignore_errors=True)
    return 0 if report.ok else 1


def cmd_fixtures(args) -> int:
    moss_bin = Path(args.moss_bin).resolve()
    stub_bin = Path(args.stub_bin).resolve() if args.stub_bin else None
    if not moss_bin.is_file():
        print(f"moss-parity: --moss-bin is not a file: {moss_bin}", file=sys.stderr)
        return 2
    scenario = Scenario.load(Path(args.scenario))
    root = Path(args.root) if args.root else default_root("fixtures")
    env = RunEnv(root=root, db="sqlite", moss_bin=moss_bin, stub_bin=stub_bin, keep_data=args.keep)
    env.build_fixtures()
    try:
        env.start(timeout=args.start_timeout)
        result = run_scenario(env, scenario, verbose=args.verbose, allowances=allowances)
        from .client import Client

        client = Client("127.0.0.1", env.moss_port)
        out_dir = Path(args.out)
        written = fixtures_mod.write_data_fixture(
            env, client, out_dir=out_dir, variables=result.variables
        )
        written += fixtures_mod.write_code_fixtures(out_dir)
        for item in written:
            print(f"fixture: {item}")
        return 0
    except (RunError, ScenarioError, RuntimeError) as exc:
        _show_logs(env)
        print(f"moss-parity: {exc}", file=sys.stderr)
        return 1
    finally:
        env.cleanup()


def cmd_coverage(args) -> int:
    spec_ops = load_spec(Path(args.spec))
    doc = record_mod.load_recording(Path(args.recording))
    print(format_report(spec_ops, doc.get("steps", []), details=args.details))
    return 0


def cmd_diff(args) -> int:
    report = record_mod.diff_files(Path(args.a), Path(args.b))
    print(record_mod.format_report(report))
    return 0 if report.ok else 1


def _docker(*args: str, check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(["docker", *args], check=check, capture_output=True, text=True)


def cmd_pg(args) -> int:
    if args.action == "up":
        existing = _docker("ps", "-a", "--filter", f"name=^/{PG_CONTAINER}$", "--format", "{{.Names}}", check=False)
        if PG_CONTAINER in existing.stdout.split():
            state = _docker("inspect", "-f", "{{.State.Running}}", PG_CONTAINER, check=False).stdout.strip()
            if state != "true":
                _docker("start", PG_CONTAINER)
        else:
            _docker(
                "run", "-d", "--name", PG_CONTAINER,
                "-e", "POSTGRES_PASSWORD=moss",
                "-p", "55433:5432",
                "postgres:17",
            )
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            ping = _docker("exec", PG_CONTAINER, "pg_isready", "-U", "postgres", check=False)
            if ping.returncode == 0:
                print(f"postgres ready: {PG_DSN}")
                return 0
            time.sleep(0.5)
        print("moss-parity: postgres did not become ready", file=sys.stderr)
        return 1
    if args.action == "down":
        _docker("rm", "-f", PG_CONTAINER, check=False)
        print("removed " + PG_CONTAINER)
        return 0
    if args.action == "status":
        print(_docker("ps", "-a", "--filter", f"name=^/{PG_CONTAINER}$").stdout)
        return 0
    raise SystemExit("unknown pg action")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="moss-parity", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    def common(p: argparse.ArgumentParser, *, output: bool) -> None:
        p.add_argument("--moss-bin", required=True, help="moss binary to run")
        p.add_argument("--stub-bin", help="tmdb-stub binary (metadata provider)")
        p.add_argument("--scenario", default=str(_default_scenario()))
        p.add_argument("--db", choices=["sqlite", "postgres"], default="sqlite")
        p.add_argument("--pg-dsn", default=None, help=f"Postgres DSN (default {PG_DSN})")
        p.add_argument("--root", default=None, help="run directory (default under $TMPDIR)")
        p.add_argument("--keep", action="store_true", help="keep the run directory")
        p.add_argument("--start-timeout", type=float, default=60.0)
        p.add_argument("--verbose", action="store_true")
        if output:
            p.add_argument("--out", required=True, help="recording directory to write")

    rec = sub.add_parser("record", help="run the scenario and write a recording")
    common(rec, output=True)
    rec.set_defaults(func=cmd_record)

    fix = sub.add_parser("fixtures", help="build the data-check fixtures from the Go oracle")
    fix.add_argument("--moss-bin", required=True)
    fix.add_argument("--stub-bin")
    fix.add_argument("--scenario", default=str(_default_scenario().with_name("scenario-fixtures.yaml")))
    fix.add_argument("--out", default=str(_fixtures_dir()))
    fix.add_argument("--root", default=None)
    fix.add_argument("--keep", action="store_true")
    fix.add_argument("--start-timeout", type=float, default=60.0)
    fix.add_argument("--verbose", action="store_true")
    fix.set_defaults(func=cmd_fixtures)

    rep = sub.add_parser("replay", help="run the scenario and diff against a recording")
    common(rep, output=True)
    rep.add_argument("--recording", required=True, help="recording directory to compare against")
    rep.add_argument("--keep-replay", action="store_true")
    rep.add_argument(
        "--allowances",
        default=str(_default_allowances()),
        help="approved differences (default: parity/allowances.yaml)",
    )
    rep.add_argument(
        "--no-allowances",
        action="store_true",
        help="compare strictly, without the approved differences",
    )
    rep.add_argument(
        "--sqlite-recording",
        default=None,
        help="SQLite recording the O12 substitution reads (default: sqlite/ "
        "beside --recording)",
    )
    rep.set_defaults(func=cmd_replay)

    cov = sub.add_parser("coverage", help="report operation and status-code coverage")
    cov.add_argument("--recording", required=True)
    cov.add_argument("--spec", default=str(_spec_path()))
    cov.add_argument("--details", action="store_true", help="one line per operation")
    cov.set_defaults(func=cmd_coverage)

    dif = sub.add_parser("diff", help="diff two recordings")
    dif.add_argument("a")
    dif.add_argument("b")
    dif.set_defaults(func=cmd_diff)

    pg = sub.add_parser("pg", help="manage the parity Postgres container")
    pg.add_argument("action", choices=["up", "down", "status"])
    pg.set_defaults(func=cmd_pg)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
