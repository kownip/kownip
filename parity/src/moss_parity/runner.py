"""Execute a scenario against a running moss and build a recording."""

from __future__ import annotations

import json
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from hashlib import sha256
from typing import Any

from .client import Client, Response
from .normalise import (
    MAX_INLINE_TEXT,
    NormaliseError,
    Normaliser,
    is_text_body,
    normalise_all_numbers,
    normalise_key_numbers,
    normalise_prometheus,
)
from .allowances import Allowances
from .scenario import Scenario, ScenarioError, Step, expand, extract, lookup
from .server import RunEnv

HEADER_ALLOWLIST = [
    "Content-Type",
    "Cache-Control",
    "ETag",
    "Location",
    "Allow",
    "Set-Cookie",
    "Vary",
    "Content-Range",
    "Content-Length",
]


class RunError(RuntimeError):
    pass


@dataclass
class RunResult:
    steps: list[dict[str, Any]]
    started_at: datetime
    finished_at: datetime
    variables: dict[str, str]


class Runner:
    def __init__(
        self,
        env: RunEnv,
        scenario: Scenario,
        *,
        verbose: bool = False,
        allowances: "Allowances | None" = None,
    ) -> None:
        self.env = env
        self.scenario = scenario
        self.allowances = allowances
        self.client = Client("127.0.0.1", env.moss_port)
        self.verbose = verbose
        self.variables: dict[str, str] = {"rundir": str(env.root)}
        self.steps: list[dict[str, Any]] = []
        self.started_at = datetime.now(timezone.utc)
        self.norm = Normaliser(
            self.started_at,
            self.started_at,
            substitutions=[
                (str(env.root), "<rundir>"),
                (env.stub_url, "http://<tmdb-stub>"),
                (f"127.0.0.1:{env.moss_port}", "127.0.0.1:<moss-port>"),
                (f"127.0.0.1:{env.stub_port}", "127.0.0.1:<stub-port>"),
            ],
        )

    # -- requests ---------------------------------------------------------

    def _auth_headers(self, step: Step) -> dict[str, str]:
        headers = {key: expand(value, self.variables) for key, value in step.headers.items()}
        if step.auth == "none" or step.as_ in {"anon", "none"}:
            return headers
        token = self.variables.get(f"{step.as_}_token")
        if not token:
            raise ScenarioError(f"step {step.name!r}: no {step.as_}_token saved yet")
        if step.auth == "cookie":
            headers.setdefault("Cookie", f"moss_session={token}")
        else:
            headers.setdefault("Authorization", f"Bearer {token}")
        return headers

    @staticmethod
    def _body(step: Step, variables: dict[str, str]) -> bytes | None:
        if step.raw is not None:
            if isinstance(step.raw, dict):
                prefix = expand(str(step.raw.get("prefix", "")), variables)
                suffix = expand(str(step.raw.get("suffix", "")), variables)
                return (prefix + str(step.raw.get("repeat", "a")) * int(step.raw["times"]) + suffix).encode()
            return expand(str(step.raw), variables).encode()
        if step.json is not None:
            return json.dumps(expand(step.json, variables), separators=(",", ":")).encode()
        return None

    def _request(self, step: Step) -> tuple[Response, str, bytes | None, dict[str, str]]:
        path = expand(step.path, self.variables)
        headers = self._auth_headers(step)
        body = self._body(step, self.variables)
        if body is not None:
            headers.setdefault("Content-Type", "application/json")
        started = time.monotonic()
        if step.stream:
            stream_headers = {"Accept": "text/event-stream", **headers}
            resp = self.client.stream(
                step.method,
                path,
                headers=stream_headers,
                body=body,
                events=int(step.stream.get("events", 1)),
                until_close=bool(step.stream.get("until_close", False)),
                timeout=float(step.stream.get("timeout_s", 6)),
            )
        else:
            resp = self.client.request(step.method, path, headers=headers, body=body)
        elapsed = time.monotonic() - started
        if self.verbose:
            print(f"{step.method:6} {path:60} {resp.status} {elapsed * 1000:.0f}ms")
        return resp, path, body, headers

    # -- waits ------------------------------------------------------------

    def _wait(self, step: Step) -> None:
        spec = step.wait
        assert spec is not None
        deadline = time.monotonic() + float(spec.get("timeout_s", 60))
        wanted = spec.get("in") or [spec.get("equals")]
        needle = spec.get("body_contains")
        while True:
            path = expand(spec["path"], self.variables)
            resp = self.client.request("GET", path, headers=self._auth_headers(step))
            if resp.status == 200:
                if needle is not None:
                    # A text predicate, for a response that is not JSON and is
                    # readable without a session (the metrics scrape is the one
                    # such endpoint: it is public, so it is how the startup
                    # metadata.changes task is waited for before sign-in).
                    if expand(str(needle), self.variables) in resp.body.decode("utf-8", "replace"):
                        return
                elif spec.get("list"):
                    items = json.loads(resp.body)
                    for item in items:
                        node: Any = item
                        for part in str(spec["json"]).split("."):
                            node = node[part]
                        if node not in wanted:
                            break
                    else:
                        return
                else:
                    node = lookup(resp.body, str(spec["json"]), null_safe=True)
                    if spec.get("not_null"):
                        if node is not None:
                            return
                    elif node in wanted:
                        return
            if time.monotonic() >= deadline:
                raise RunError(f"wait {step.name!r}: timed out (last status {resp.status})")
            time.sleep(float(spec.get("interval_s", 0.03)))

    def _wait_jobs(self, step: Step) -> None:
        spec = step.wait_jobs
        assert spec is not None
        deadline = time.monotonic() + float(spec.get("timeout_s", 120))
        kind = expand(spec.get("kind", ""), self.variables)
        key = expand(spec.get("key", ""), self.variables)
        while True:
            resp = self.client.request(
                "GET", "/api/v1/jobs", headers=self._auth_headers(step)
            )
            if resp.status == 200:
                items = json.loads(resp.body)["items"]
                matching = [
                    job for job in items
                    if (not kind or job["kind"] == kind) and (not key or job["key"] == key)
                ]
                if matching and all(job["state"] in {"completed", "failed", "canceled"} for job in matching):
                    return
            if time.monotonic() >= deadline:
                raise RunError(f"wait_jobs {step.name!r}: timed out")
            time.sleep(float(spec.get("interval_s", 0.03)))

    def _substituted(self, name: str) -> bool:
        assert self.allowances is not None
        return self.allowances.substitution({"name": name}) is not None

    # -- recording --------------------------------------------------------

    def _record_headers(
        self, resp: Response, step: Step, raw_body: bytes, request_headers: dict[str, str]
    ) -> dict[str, str]:
        out: dict[str, str] = {}
        for name in HEADER_ALLOWLIST:
            values = resp.header_all(name)
            if not values:
                continue
            if name == "ETag":
                out[name] = self._record_etag(resp, values[0], raw_body, request_headers)
            elif name == "Content-Length":
                continue
            else:
                out[name] = "\n".join(self.norm.text(value) for value in values)
        if resp.header("Content-Length") is not None:
            text = None
            if resp.body and is_text_body(resp.header("Content-Type"), resp.body):
                text = self._normalise_text(resp.body, resp.header("Content-Type"), step)
            if text is None:
                out["Content-Length"] = str(len(resp.body))
            else:
                out["Content-Length"] = str(len(text.encode()))
        return out

    def _record_etag(
        self, resp: Response, value: str, raw_body: bytes, request_headers: dict[str, str]
    ) -> str:
        if resp.status == 304:
            # A 304 carries the validator of the body the client already has,
            # not of this (empty) response. It must be one the client sent.
            sent = {
                candidate.strip().removeprefix("W/")
                for header in request_headers.values()
                for candidate in [header]
            }
            sent = {item.strip().removeprefix("W/") for item in sent}
            if value.removeprefix("W/") in sent:
                return "sha256(body)"
            raise NormaliseError("304 ETag is not the If-None-Match value the client sent")
        return self.norm.etag(value, raw_body)

    def _normalise_text(self, raw: bytes, content_type: str | None, step: Step) -> str | None:
        if not is_text_body(content_type, raw):
            return None
        text = raw.decode("utf-8")
        # Sort before ids are numbered: the order of a list that Go sorts with
        # a random tiebreaker must not decide which id gets which number.
        if step.canonical_sort:
            text = _canonical_sort(text, step.canonical_sort)
        text = self.norm.text(text)
        if step.normalize == "prometheus":
            text = normalise_prometheus(text, self.norm)
        if step.numbers == "all":
            text = normalise_all_numbers(text)
        elif isinstance(step.numbers, list):
            text = normalise_key_numbers(text, [str(k) for k in step.numbers])
        return text

    def _record_body(self, resp: Response, step: Step) -> dict[str, Any]:
        raw = resp.body
        if resp.streamed:
            return {
                "kind": "text",
                "stream": True,
                "text": self.norm.text(raw.decode("utf-8", "replace")),
            }
        text = self._normalise_text(raw, resp.header("Content-Type"), step)
        if text is not None and len(text) <= MAX_INLINE_TEXT:
            return {"kind": "text", "text": text}
        return {"kind": "hash", "sha256": sha256(raw).hexdigest(), "size": len(raw)}

    def _record_request(self, path: str, body: bytes | None, headers: dict[str, str]) -> dict[str, Any]:
        out: dict[str, Any] = {"path": self.norm.text(path)}
        content_type = headers.get("Content-Type")
        if body is not None:
            text = body.decode("utf-8", "replace")
            if content_type == "application/json":
                out["body"] = self.norm.text(text)
            else:
                out["body_size"] = len(body)
        return out

    def run(self) -> RunResult:
        for step in self.scenario.steps:
            if step.wait is not None:
                self._wait(step)
                continue
            if step.wait_jobs is not None:
                self._wait_jobs(step)
                continue
            if step.sleep is not None:
                time.sleep(step.sleep)
                continue
            resp, path, body, headers = self._request(step)
            # Timestamps are checked against the window that has elapsed so
            # far, so a value stamped during this request passes as "now".
            self.norm.end = datetime.now(timezone.utc)
            expected = step.expect_status_db.get(self.env.db, step.expect_status)
            if self.allowances is not None and self._substituted(step.name):
                # O12: on Postgres the Go recording holds a 500 this port fixes,
                # so the approved difference decides the answer, not the
                # recording's expected status.
                expected = None
            if expected is not None:
                wanted = expected
                ok = resp.status in wanted if isinstance(wanted, list) else resp.status == wanted
                if not ok:
                    raise RunError(
                        f"step {step.name!r}: expected status {wanted}, got {resp.status}: "
                        f"{resp.body[:400]!r}"
                    )
            for check in step.check:
                node = lookup(resp.body, str(check["path"]))
                if "equals" in check and node != check["equals"]:
                    raise RunError(
                        f"step {step.name!r}: {check['path']} is {node!r}, expected {check['equals']!r}"
                    )
                if check.get("is_null") and node is not None:
                    raise RunError(f"step {step.name!r}: {check['path']} must be null, got {node!r}")
                if "not_equals" in check and node == check["not_equals"]:
                    raise RunError(
                        f"step {step.name!r}: {check['path']} must not be {check['not_equals']!r}"
                    )
            for name, source in step.save.items():
                if source.startswith("header?:"):
                    # Optional: a step whose status differs by database may not
                    # carry the header at all.
                    value = resp.header(source[len("header?:"):]) or ""
                elif source.startswith("header:"):
                    value = resp.header(source[len("header:"):])
                    if value is None:
                        raise ScenarioError(f"step {step.name!r}: header {source} missing")
                else:
                    value = extract(resp.body, source)
                self.variables[name] = value
            try:
                entry = {
                    "name": step.name,
                    "note": step.note,
                    "method": step.method,
                    "request": self._record_request(path, body, headers),
                    "status": resp.status,
                    "headers": self._record_headers(resp, step, resp.body, headers),
                    "body": self._record_body(resp, step),
                }
            except NormaliseError as exc:
                raise RunError(f"step {step.name!r}: {exc}") from exc
            self.steps.append(entry)
        finished = datetime.now(timezone.utc)
        self.norm.end = finished
        return RunResult(self.steps, self.started_at, finished, dict(self.variables))


def _canonical_sort(text: str, field: str) -> str:
    """Sort a JSON ``items`` list by one field.

    Only used where Go's own order is unspecified: a sort with ties falls back
    to a random id, so the order between equal sort keys genuinely differs run
    to run. The item bytes and the set are still compared.
    """
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        return text
    items = data.get("items")
    if not isinstance(items, list):
        return text
    items.sort(key=lambda item: (str(item.get(field, "")), json.dumps(item, sort_keys=True)))
    return json.dumps(data, separators=(",", ":"), ensure_ascii=False)


def run_scenario(
    env: RunEnv,
    scenario: Scenario,
    *,
    verbose: bool = False,
    allowances: "Allowances | None" = None,
) -> RunResult:
    return Runner(env, scenario, verbose=verbose, allowances=allowances).run()
