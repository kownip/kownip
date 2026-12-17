#!/usr/bin/env python3
"""Verify that a running kownip server downloads films from Usenet into a library (features/download-movie-usenet.md).

Talks to a real server (kn-dev by default) as its admin, never to a private `launch` run. Every answer it reads is
saved in the evidence folder. Passwords and tokens are never printed.

    server/download.py baseline                 # save the counters before the requests
    server/download.py request "shawshank redemption" "schindlers list" "12 angry men"
    server/download.py watch                    # follow requests, grabs, the queue, sockets and disks until done
    server/download.py verify                   # compare with the baseline: one PASS/FAIL line per check

Environment:
  KOWNIP_URL         the server (default https://kn-dev.kownip.com)
  VERIFY_LIBRARY     the movie library's name (default Movies); its root must be writable by the server
  VERIFY_SEED_DIR    folder with users.json (default: .secrets/moss-seed next to the repo); the admin signs in
  VERIFY_SSH         ssh target of the host that runs the container, for socket, disk and file checks
                     (default root@10.0.7.220; empty skips those checks and says so)
  VERIFY_CONTAINER   the container's name on that host (default kownip)
  VERIFY_USENET_CAP  the most Usenet sockets the server may hold (default 25)
  VERIFY_EVIDENCE    evidence folder (default kow/e2e/.state/verify-kownip/evidence/server-download-<date>)
"""
import datetime
import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", "..", ".."))
BASE = os.environ.get("KOWNIP_URL", "https://kn-dev.kownip.com").rstrip("/")
LIB_NAME = os.environ.get("VERIFY_LIBRARY", "Movies")
SEED = os.environ.get("VERIFY_SEED_DIR", os.path.join(os.path.dirname(ROOT), ".secrets", "moss-seed"))
SSH = os.environ.get("VERIFY_SSH", "root@10.0.7.220")
CONTAINER = os.environ.get("VERIFY_CONTAINER", "kownip")
CAP = int(os.environ.get("VERIFY_USENET_CAP", "25"))
EVIDENCE = os.environ.get("VERIFY_EVIDENCE") or os.path.join(
    ROOT, "kow", "e2e", ".state", "verify-kownip", "evidence", f"server-download-{datetime.date.today()}")
_token = None


def call(method, path, body=None):
    """One API call as the seed admin. Returns (status, body)."""
    global _token
    if _token is None:
        admin = next(u for u in json.load(open(os.path.join(SEED, "users.json")))["users"] if u.get("is_admin"))
        st, out = _raw("POST", "/auth/login", {"username": admin["username"], "password": admin["password"]})
        if st != 200:
            sys.exit(f"sign-in as the seed admin answered {st}")
        _token = out["token"]
    return _raw(method, path, body, _token)


def _raw(method, path, body=None, token=None):
    headers = {"content-type": "application/json", **({"authorization": "Bearer " + token} if token else {})}
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + "/api/v1" + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            raw = r.read()
            return r.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw)
        except ValueError:
            return e.code, raw.decode(errors="replace")[:300]


def save(folder, label, path):
    st, body = call("GET", path)
    os.makedirs(os.path.join(EVIDENCE, folder), exist_ok=True)
    json.dump({"status": st, "body": body}, open(os.path.join(EVIDENCE, folder, label + ".json"), "w"), indent=1)
    return st, body


def items(body):
    return body.get("items", []) if isinstance(body, dict) else (body or [])


def host(cmd):
    """Runs `cmd` on the container's host; None when VERIFY_SSH is empty."""
    if not SSH:
        return None
    r = subprocess.run(["ssh", "-o", "BatchMode=yes", SSH, cmd], capture_output=True, text=True,
                       env={"LC_ALL": "C", "LANG": "C", "PATH": "/usr/bin:/bin"})
    return r.stdout


def usenet_sockets():
    out = host(f"P=$(docker inspect -f {{{{.State.Pid}}}} {CONTAINER}); nsenter -t $P -n ss -tn state established "
               f"'( dport = :563 or dport = :119 )' | tail -n +2 | wc -l")
    return int(out.strip()) if out and out.strip().isdigit() else None


def library():
    _, libs = call("GET", "/libraries")
    lib = next((l for l in items(libs) if l["name"] == LIB_NAME), None)
    if not lib:
        sys.exit(f"no library named {LIB_NAME!r}: create it first (features/download-movie-usenet.md)")
    return lib


SNAPSHOT = ["/libraries", "/requests", "/admin/grabs", "/admin/download-queue", "/admin/indexers",
            "/admin/insights/library", "/admin/dashboard", "/admin/blocklist", "/jobs", "/admin/naming"]


def cmd_baseline():
    for p in SNAPSHOT:
        st, _ = save("00-baseline", p.strip("/").replace("/", "_"), p)
        print(f"{st} {p}")
    print(f"saved in {EVIDENCE}/00-baseline")


def cmd_request(queries):
    lib = library()
    for q in queries:
        _, found = save("01-request", "search-" + q.replace(" ", "-"), "/search/online?q=" + urllib.parse.quote(q))
        hit = next((h for h in items(found) if h.get("kind") == "movie"), None)
        if not hit:
            print(f"FAIL request[{q}]: online search found no film")
            continue
        st, body = call("POST", "/requests", {"metadata_id": hit["id"], "library_id": lib["id"]})
        json.dump({"status": st, "body": body}, open(os.path.join(EVIDENCE, "01-request", "request-" + q.replace(" ", "-") + ".json"), "w"), indent=1)
        print(f"{st} request {hit['title']} ({hit.get('year')}): {body.get('state') if isinstance(body, dict) else body}")


def cmd_watch(limit_s=4 * 3600, every_s=30):
    log = os.path.join(EVIDENCE, "watch.log")
    os.makedirs(EVIDENCE, exist_ok=True)
    peak, end = 0, time.time() + limit_s
    while time.time() < end:
        _, reqs = call("GET", "/requests")
        _, grabs = call("GET", "/admin/grabs")
        _, queue = call("GET", "/admin/download-queue")
        socks = usenet_sockets()
        peak = max(peak, socks or 0)
        disks = host("df -h --output=used,avail /srv/kownip | tail -1") or ""
        live = lambda e: e.get("live") or {}
        line = (f"{datetime.datetime.now():%H:%M:%S} sockets={socks} peak={peak} cfg_disk={' '.join(disks.split())} | "
                + " ".join(f"{(r.get('title') or '')[:16]}={r['state']}" for r in items(reqs)) + " | "
                + " ".join(f"{g['release_title'][:20]}={g['state']}" for g in items(grabs)) + " | "
                + " ".join(f"{live(e).get('status')}:{live(e).get('step') or ''}:{live(e).get('remaining_bytes')}" for e in items(queue)))
        open(log, "a").write(line + "\n")
        print(line, flush=True)
        if socks is not None and socks > CAP:
            open(log, "a").write(f"!!! {socks} Usenet sockets, over the cap of {CAP}\n")
        states = [r["state"] for r in items(reqs)]
        if states and all(s in ("available", "declined", "cancelled") for s in states):
            break
        time.sleep(every_s)


def cmd_verify():
    results = []

    def check(cid, ok, detail):
        results.append({"id": cid, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {cid}: {detail}", flush=True)

    out = "10-verify"
    lib = library()
    base_idx = items(json.load(open(os.path.join(EVIDENCE, "00-baseline", "admin_indexers.json")))["body"])
    base_ins = json.load(open(os.path.join(EVIDENCE, "00-baseline", "admin_insights_library.json")))["body"]
    _, reqs = save(out, "requests", "/requests")
    reqs = [r for r in items(reqs) if r.get("library_id") == lib["id"]]
    n = len(reqs)
    check("req-available", n and all(r["state"] == "available" for r in reqs), ", ".join(f"{r.get('title')}={r['state']}" for r in reqs))
    _, grabs = save(out, "grabs", "/admin/grabs")
    grabs = [g for g in items(grabs) if g.get("request_id") in {r["id"] for r in reqs}]
    check("grab-imported", len(grabs) == n and all(g["state"] == "imported" for g in grabs),
          ", ".join(f"{g['release_title'][:30]}={g['state']} ({g.get('message')})" for g in grabs))
    check("grab-usenet", all(g["protocol"] == "usenet" for g in grabs), "every grab went to a Usenet client")
    _, q = save(out, "download-queue", "/admin/download-queue")
    check("queue-empty", not items(q), f"{len(items(q))} entries left in the download queue")
    _, bl = save(out, "blocklist", "/admin/blocklist")
    check("blocklist-empty", not items(bl), f"{len(items(bl))} blocklisted releases")

    c = lib["counts"]
    check("library-counts", c["movies"] >= n and c["files"] >= n and c["unprobed"] == 0 and c["unmatched"] == 0, json.dumps(c))
    _, titles = save(out, "library-titles", f"/libraries/{lib['id']}/titles")
    for t in items(titles):
        mid, name = t["id"], t.get("title")
        slug = "".join(ch for ch in name.lower() if ch.isalnum())[:16]
        _, files = save(out, f"movie-{slug}-files", f"/admin/movies/{mid}/files")
        fi = items(files)
        check(f"movie-file[{name}]", len(fi) == 1 and fi[0].get("rel_path", "").startswith(name.replace(":", "")[:10]),
              f"{[f.get('rel_path') for f in fi]} {[f['quality']['key'] for f in fi]}")
        _, hist = save(out, f"movie-{slug}-history", f"/admin/movies/{mid}/history")
        kinds = [h.get("event") or h.get("kind") or h.get("type") for h in items(hist)]
        check(f"history[{name}]", "grabbed" in kinds and "imported" in kinds and "download_failed" not in kinds, f"events={kinds}")

    _, idx = save(out, "indexers", "/admin/indexers")
    used = lambda xs, k: sum(i["status"][k] for i in xs)
    check("indexer-grabs", used(items(idx), "grabs_used") - used(base_idx, "grabs_used") == len(grabs),
          f"grabs_used went up by {used(items(idx), 'grabs_used') - used(base_idx, 'grabs_used')} for {len(grabs)} grabs")
    check("indexer-queries", used(items(idx), "queries_used") > used(base_idx, "queries_used"), "queries_used went up")

    _, ins = save(out, "insights-library", "/admin/insights/library")
    added = sum(b["movies"] for b in ins["added"]) - sum(b["movies"] for b in base_ins["added"])
    added_bytes = sum(b["bytes"] for b in ins["added"]) - sum(b["bytes"] for b in base_ins["added"])
    check("insights-added", added == n, f"Insights › Library added.movies went up by {added} for {n} films")
    check("insights-bytes", added_bytes == lib["size_bytes"] - 0, f"added.bytes {added_bytes} vs library size {lib['size_bytes']}")

    _, dash = save(out, "dashboard", "/admin/dashboard")
    dl = next((x for x in dash.get("library_counts", []) if x.get("library_id") == lib["id"]), {})
    check("dashboard-counts", dl.get("movies") == c["movies"] and dl.get("size_bytes") == lib["size_bytes"], json.dumps(dl))

    for t in items(titles):
        slug = "".join(ch for ch in t["title"].lower() if ch.isalnum())[:16]
        _, s = save(out, "search-" + slug, "/search?q=" + urllib.parse.quote(t["title"]))
        hits = [h.get("title") for h in items(s) if not h.get("discovery") and h.get("kind") == "movie"]
        check(f"search[{t['title']}]", t["title"] in hits, f"library film hits={hits}")

    _, jobs = save(out, "jobs", "/jobs")
    failed = [j.get("kind") for j in items(jobs) if (j.get("state") or "").lower() in ("failed", "error")]
    check("jobs-no-failures", not failed, f"failed jobs: {failed}")

    root = lib["root_path"]
    fs = host(f"cd '{root}' && find . -path ./.kownip-usenet -prune -o -type f -printf '%u:%g %s %p\\n' | sort; "
              f"echo ---; find '{root}' -name '*.kownip-partial' | wc -l")
    if fs is None:
        check("filesystem", False, "not checked: VERIFY_SSH is empty")
    else:
        open(os.path.join(EVIDENCE, out, "filesystem.txt"), "w").write(fs)
        lines = [l for l in fs.split("---")[0].strip().splitlines() if l]
        disk = sum(int(l.split(" ", 2)[1]) for l in lines)
        check("library-size-equals-disk", disk == lib["size_bytes"], f"library size {lib['size_bytes']} = files on disk {disk}"
              f" (grab sizes {sum(g['size'] for g in grabs)} include PAR2 and archive overhead, which is not downloaded)")
        owners = {l.split(" ", 1)[0] for l in lines}
        check("files-one-owner", len(owners) == 1, f"owners {owners}: the server's user")
        check("no-partials", fs.split("---")[1].strip() == "0", f"{fs.split('---')[1].strip()} .kownip-partial files")
        probe = host(f"docker exec {CONTAINER} sh -c 'F=$(command -v ffprobe || echo /usr/lib/jellyfin-ffmpeg/ffprobe); "
                     f"find \"{root}\" -path \"{root}/.kownip-usenet\" -prune -o -type f -print | while read f; do "
                     f"echo \"== $f\"; $F -v error -show_entries format=duration:stream=codec_type -of compact \"$f\" | sort -u; done'")
        open(os.path.join(EVIDENCE, out, "ffprobe.txt"), "w").write(probe or "")
        blocks = [b for b in (probe or "").split("== ") if b.strip()]
        check("ffprobe", len(blocks) == len(lines) and all("codec_type=video" in b and "codec_type=audio" in b for b in blocks),
              f"{len(blocks)} files with video and audio")

    json.dump(results, open(os.path.join(EVIDENCE, out, "checks.json"), "w"), indent=1)
    print(f"\n{sum(r['ok'] for r in results)}/{len(results)} checks passed; evidence in {EVIDENCE}/{out}")
    sys.exit(0 if all(r["ok"] for r in results) else 1)


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "baseline":
        cmd_baseline()
    elif what == "request":
        cmd_request(sys.argv[2:])
    elif what == "watch":
        cmd_watch()
    elif what == "verify":
        cmd_verify()
    else:
        sys.exit(__doc__)
