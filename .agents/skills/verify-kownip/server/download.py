#!/usr/bin/env python3
"""Verify that a running kownip server downloads a film from Usenet into a library (features/download-movie-usenet.md).

Talks to a real server (kn-dev by default) as its admin, never to a private `launch` run. Every answer it reads is
saved in the evidence folder. Passwords and tokens are never printed.

Each run takes one 4K film that no earlier run of this feature used (films-4k.json, the used list in rotation.json),
and first deletes the film of the previous run with its files, so the library does not grow.

    server/download.py pick                     # choose this run's film and its evidence folder; print them
    server/download.py cleanup                  # delete the previous run's film and files; cancel its open request
    server/download.py baseline                 # save the counters before the request
    server/download.py request                  # request it (profile VERIFY_PROFILE)
    server/download.py watch                    # follow the request, grab, queue, sockets and disks until done
    server/download.py verify                   # compare with the baseline: one PASS/FAIL line per check
    server/download.py film                     # print this run's film title, for play.mjs
    server/download.py evidence                 # print this run's evidence folder, for play.mjs (VERIFY_EVIDENCE)
    server/download.py cleanup --titles "12 Angry Men" ...   # once: delete films by name that no run recorded

Environment:
  KOWNIP_URL         the server (default https://kn-dev.kownip.com)
  VERIFY_LIBRARY     the movie library's name (default Movies); its root must be writable by the server
  VERIFY_PROFILE     the quality profile of the request (default Ultra-HD)
  VERIFY_SEED_DIR    folder with users.json (default: .secrets/moss-seed next to the repo); the admin signs in
  VERIFY_SSH         ssh target of the host that runs the container, for socket, disk and file checks
                     (default root@10.0.7.220; empty skips those checks and says so)
  VERIFY_CONTAINER   the container's name on that host (default kownip)
  VERIFY_USENET_CAP  the most Usenet sockets the server may hold (default 25)
  VERIFY_EVIDENCE    evidence folder (default: kow/e2e/.state/verify-kownip/evidence/server-<feature>-<time of pick>)
  VERIFY_ROTATION    the used list (default kow/e2e/.state/verify-kownip/rotation.json, git-ignored)
"""
import datetime
import json
import os
import random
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
PROFILE = os.environ.get("VERIFY_PROFILE", "Ultra-HD")
SKILL = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
ROTATION = os.environ.get("VERIFY_ROTATION") or os.path.join(ROOT, "kow", "e2e", ".state", "verify-kownip", "rotation.json")
FEATURE = "download-movie-usenet"
EVIDENCE_ROOT = os.path.join(ROOT, "kow", "e2e", ".state", "verify-kownip", "evidence")
# Set by `pick` for each run (server-<feature>-<time>), so a run never writes into an earlier run's folder; the other
# commands read it from rotation.json. VERIFY_EVIDENCE overrides it.
EVIDENCE = os.environ.get("VERIFY_EVIDENCE") or os.path.join(EVIDENCE_ROOT, "server-unpicked")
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


def library(name=None):
    name = name or LIB_NAME
    _, libs = call("GET", "/libraries")
    lib = next((l for l in items(libs) if l["name"] == name), None)
    if not lib:
        sys.exit(f"no library named {name!r}: create it first (features/download-movie-usenet.md)")
    return lib


def profile_id(name):
    _, profiles = call("GET", "/admin/quality-profiles")
    p = next((x for x in items(profiles) if x["name"] == name), None)
    if not p:
        sys.exit(f"no quality profile named {name!r}")
    return p["id"]


def rotation():
    return json.load(open(ROTATION)) if os.path.exists(ROTATION) else {}


def save_rotation(all_):
    os.makedirs(os.path.dirname(ROTATION), exist_ok=True)
    json.dump(all_, open(ROTATION, "w"), indent=2)


def pick_from(feature, pool):
    """The next entry of `pool` for `feature` (bin/rotation.mjs does the same): one no run used, else the one used
    longest ago. It goes on the used list at once, so a run that fails still moves the rotation on."""
    all_ = rotation()
    mine = all_.setdefault(feature, {"used": []})
    last = {u["title"]: u["at"] for u in mine["used"]}
    fresh = [p for p in pool if p["title"] not in last]
    entry = random.choice(fresh) if fresh else sorted(pool, key=lambda p: last[p["title"]])[0]
    mine["used"] = [u for u in mine["used"] if u["title"] != entry["title"]] + [
        {"title": entry["title"], "year": entry.get("year"), "at": datetime.datetime.now(datetime.timezone.utc).isoformat()}]
    if mine.get("current"):
        mine["previous"] = mine["current"]  # what `cleanup` deletes
    stamp = datetime.datetime.now().strftime("%Y-%m-%dT%H-%M-%S")
    mine["current"] = {**entry, "requests": [], "titles": [], "evidence": os.path.join(EVIDENCE_ROOT, f"server-{feature}-{stamp}")}
    save_rotation(all_)
    return mine["current"]


def use_evidence(feature):
    """Points EVIDENCE at the folder `pick` chose for this run of `feature`."""
    global EVIDENCE
    if not os.environ.get("VERIFY_EVIDENCE"):
        EVIDENCE = current(feature)["evidence"]
    os.makedirs(EVIDENCE, exist_ok=True)


def current(feature):
    cur = rotation().get(feature, {}).get("current")
    if not cur:
        sys.exit(f"no film or series picked for {feature}: run `pick` first")
    return cur


def update_current(feature, **fields):
    all_ = rotation()
    all_[feature]["current"].update(fields)
    save_rotation(all_)


def record_outcome(feature, outcome):
    """Writes how the current pick ended (pass, or the triage of a failure) onto its used-list entry."""
    all_ = rotation()
    mine = all_.get(feature, {})
    cur = mine.get("current") or {}
    for u in mine.get("used", []):
        if u["title"] == cur.get("title"):
            u.update(outcome)
    save_rotation(all_)


def delete_previous(feature, kind, folder, by_title=None):
    """Deletes what the previous run of `feature` added: its open grabs and requests, then each title with its files
    (`delete_files=true`). `by_title` names titles of the library instead, for a library that no run recorded."""
    os.makedirs(os.path.join(EVIDENCE, folder), exist_ok=True)
    report = []
    prev = rotation().get(feature, {}).get("previous") or {}
    lib = library() if kind == "movies" else library(os.environ.get("VERIFY_SHOW_LIBRARY", "Shows"))
    _, listed = call("GET", f"/libraries/{lib['id']}/titles")
    titles = [t for t in items(listed) if t["id"] in set(prev.get("titles", []))]
    if by_title:
        titles = [t for t in items(listed) if t["title"] in by_title]
        missing = set(by_title) - {t["title"] for t in titles}
        if missing:
            sys.exit(f"no title named {sorted(missing)} in {lib['name']}")
    _, reqs = call("GET", "/requests")
    for r in items(reqs):
        if r["id"] not in set(prev.get("requests", [])):
            continue
        if r.get("grab_id"):
            st, _ = call("DELETE", f"/admin/grabs/{r['grab_id']}?blocklist=none&removal=remove")
            report.append({"grab": r["grab_id"], "status": st})
        if r["state"] in ("pending", "wanted", "grabbed"):
            st, _ = call("DELETE", f"/requests/{r['id']}")
            report.append({"cancel_request": r["id"], "title": r.get("title"), "status": st})
    route = "movies" if kind == "movies" else "series"
    for t in titles:
        st, body = call("DELETE", f"/admin/{route}/{t['id']}?delete_files=true")
        report.append({"delete": t["title"], "id": t["id"], "path": t.get("path"), "status": st, "body": body})
        print(f"{st} delete {t['title']} with its files")
    if not titles:
        print("nothing to delete: the previous run recorded no title")
    gone = host(f"cd '{lib['root_path']}' && ls -1") if titles else None
    json.dump({"deleted": report, "library_now": gone}, open(os.path.join(EVIDENCE, folder, "cleanup.json"), "w"), indent=1)
    failed = [r for r in report if r.get("status") not in (200, 204, 409)]
    if failed:
        sys.exit(f"cleanup failed: {failed}")
    return report


def triage(category, why):
    """A failure is a product failure (moss or kow did it wrong) or a release/indexer failure (the release or the
    indexer did): printed, saved and written to the used list. Never skipped, never retried."""
    line = f"TRIAGE {category}: {why}"
    print(line, flush=True)
    open(os.path.join(EVIDENCE, "triage.txt"), "a").write(line + "\n")
    return line


SNAPSHOT = ["/libraries", "/requests", "/admin/grabs", "/admin/download-queue", "/admin/indexers",
            "/admin/insights/library", "/admin/dashboard", "/admin/blocklist", "/jobs", "/admin/naming"]


def cmd_baseline():
    for p in SNAPSHOT:
        st, _ = save("00-baseline", p.strip("/").replace("/", "_"), p)
        print(f"{st} {p}")
    print(f"saved in {EVIDENCE}/00-baseline")


def cmd_pick():
    pool = json.load(open(os.path.join(SKILL, "films-4k.json")))["films"]
    film = pick_from(FEATURE, pool)
    print(f"film: {film['title']} ({film['year']}); evidence {film['evidence']}")


def cmd_request():
    lib, film = library(), current(FEATURE)
    q = film["query"]
    _, found = save("01-request", "search-" + q.replace(" ", "-"), "/search/online?q=" + urllib.parse.quote(q))
    hit = next((h for h in items(found) if h.get("kind") == "movie" and h.get("title") == film["title"]
                and h.get("year") == film["year"]), None)
    if not hit:
        sys.exit(triage("product", f"online search for {q!r} has no film {film['title']} ({film['year']})"))
    st, body = call("POST", "/requests", {"metadata_id": hit["id"], "library_id": lib["id"], "profile_id": profile_id(PROFILE)})
    json.dump({"status": st, "body": body}, open(os.path.join(EVIDENCE, "01-request", "request.json"), "w"), indent=1)
    if st not in (200, 201):
        sys.exit(triage("product", f"POST /requests answered {st}: {body}"))
    update_current(FEATURE, requests=[body["id"]], titles=[body["title_id"]] if body.get("title_id") else [])
    print(f"{st} request {hit['title']} ({hit.get('year')}) in {PROFILE}: {body.get('state')}")


def cmd_watch(limit_s=4 * 3600, every_s=30):
    log = os.path.join(EVIDENCE, "watch.log")
    os.makedirs(EVIDENCE, exist_ok=True)
    peak, end = 0, time.time() + limit_s
    while time.time() < end:
        mine = set(current(FEATURE)["requests"])
        _, reqs = call("GET", "/requests")
        reqs = {"items": [r for r in items(reqs) if r["id"] in mine]}
        _, grabs = call("GET", "/admin/grabs")
        grabs = {"items": [g for g in items(grabs) if g.get("request_id") in mine]}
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
        if any(g["state"] in ("failed", "import_failed", "lost") for g in items(grabs)):
            break
        time.sleep(every_s)


def cmd_verify():
    results = []

    def check(cid, ok, detail):
        results.append({"id": cid, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {cid}: {detail}", flush=True)

    out = "10-verify"
    lib, film = library(), current(FEATURE)
    base = lambda name: json.load(open(os.path.join(EVIDENCE, "00-baseline", name + ".json")))["body"]
    base_lib = next(l for l in items(base("libraries")) if l["id"] == lib["id"])
    base_idx, base_ins = items(base("admin_indexers")), base("admin_insights_library")
    _, reqs = save(out, "requests", "/requests")
    reqs = [r for r in items(reqs) if r["id"] in set(film["requests"])]
    check("req-available", len(reqs) == 1 and reqs[0]["state"] == "available",
          ", ".join(f"{r.get('title')}={r['state']} ({r.get('reason')})" for r in reqs))
    _, grabs = save(out, "grabs", "/admin/grabs")
    grabs = [g for g in items(grabs) if g.get("request_id") in set(film["requests"])]
    check("grab-imported", len(grabs) == 1 and grabs[0]["state"] == "imported",
          ", ".join(f"{g['release_title']}={g['state']} ({g.get('message')})" for g in grabs))
    check("grab-usenet", grabs and all(g["protocol"] == "usenet" for g in grabs), "the grab went to a Usenet client")
    _, q = save(out, "download-queue", "/admin/download-queue")
    # Only this run's entries: kn-dev is shared, and other users' grabs may be downloading.
    ours = {*film["requests"], *(g["id"] for g in grabs)}
    left = [e for e in items(q) if e.get("request_id") in ours or e.get("id") in ours or e.get("grab_id") in ours]
    check("queue-empty", not left, f"{len(left)} of this run's entries left in the download queue ({len(items(q))} in all)")
    _, bl = save(out, "blocklist", "/admin/blocklist")
    known = {b["id"] for b in items(base("admin_blocklist"))}
    added_bl = [b for b in items(bl) if b["id"] not in known]
    check("blocklist-no-new", not added_bl, f"{len(added_bl)} releases blocklisted since the baseline ({len(known)} before)")

    c, bc = lib["counts"], base_lib["counts"]
    check("library-counts", c["movies"] == bc["movies"] + 1 and c["files"] == bc["files"] + 1 and c["unprobed"] == 0
          and c["unmatched"] == 0, f"{json.dumps(bc)} -> {json.dumps(c)}")
    _, titles = save(out, "library-titles", f"/libraries/{lib['id']}/titles")
    movie = next((t for t in items(titles) if t["title"] == film["title"]), None)
    check("movie-in-library", movie, f"{film['title']} is {'in' if movie else 'NOT in'} {lib['name']}")
    size = 0
    if movie:
        update_current(FEATURE, titles=[movie["id"]])
        mid = movie["id"]
        _, files = save(out, "movie-files", f"/admin/movies/{mid}/files")
        fi = items(files)
        size = sum(f["size"] for f in fi)
        _, named = call("POST", "/admin/naming/test", {"movie_id": mid})
        json.dump(named, open(os.path.join(EVIDENCE, out, "naming-test.json"), "w"), indent=1)
        want = f"{named.get('movie_folder')}/{named.get('movie_file')}" if isinstance(named, dict) else None
        got = [f.get("rel_path") for f in fi]
        check("movie-file", len(fi) == 1 and want and os.path.splitext(got[0])[0] == want,
              f"{got} against the naming scheme {want!r}; quality {[f['quality']['key'] for f in fi if f.get('quality')]}")
        check("movie-2160p", fi and "2160" in (fi[0].get("quality") or {}).get("key", ""),
              f"quality {[(f.get('quality') or {}).get('key') for f in fi]} (profile {PROFILE})")
        _, hist = save(out, "movie-history", f"/admin/movies/{mid}/history")
        kinds = [h.get("event") or h.get("kind") or h.get("type") for h in items(hist)]
        check("history", "grabbed" in kinds and "imported" in kinds and "download_failed" not in kinds, f"events={kinds}")

    _, idx = save(out, "indexers", "/admin/indexers")
    used = lambda xs, k: sum(i["status"][k] for i in xs)
    check("indexer-grabs", used(items(idx), "grabs_used") - used(base_idx, "grabs_used") == len(grabs),
          f"grabs_used went up by {used(items(idx), 'grabs_used') - used(base_idx, 'grabs_used')} for {len(grabs)} grabs")
    check("indexer-queries", used(items(idx), "queries_used") > used(base_idx, "queries_used"), "queries_used went up")

    _, ins = save(out, "insights-library", "/admin/insights/library")
    added = sum(b["movies"] for b in ins["added"]) - sum(b["movies"] for b in base_ins["added"])
    added_bytes = sum(b["bytes"] for b in ins["added"]) - sum(b["bytes"] for b in base_ins["added"])
    check("insights-added", added == 1, f"Insights › Library added.movies went up by {added} for 1 film")
    check("insights-bytes", added_bytes == size, f"added.bytes went up by {added_bytes}; the film's file is {size}")
    check("library-size", lib["size_bytes"] - base_lib["size_bytes"] == size,
          f"library size went up by {lib['size_bytes'] - base_lib['size_bytes']}; the film's file is {size}")

    _, dash = save(out, "dashboard", "/admin/dashboard")
    dl = next((x for x in dash.get("library_counts", []) if x.get("library_id") == lib["id"]), {})
    check("dashboard-counts", dl.get("movies") == c["movies"] and dl.get("size_bytes") == lib["size_bytes"], json.dumps(dl))

    _, s_ = save(out, "search", "/search?q=" + urllib.parse.quote(film["title"]))
    hits = [h.get("title") for h in items(s_) if not h.get("discovery") and h.get("kind") == "movie"]
    check("search", film["title"] in hits, f"library film hits={hits}")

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
        prev = json.load(open(os.path.join(EVIDENCE, "00-cleanup", "cleanup.json"))) if os.path.exists(os.path.join(EVIDENCE, "00-cleanup", "cleanup.json")) else {"deleted": []}
        left = [d["delete"] for d in prev["deleted"] if d.get("delete") and any(f" ./{d['delete'].replace(':', '')} (" in l for l in lines)]
        check("previous-deleted", not left, f"files left of the previous run's films: {left}")
        if movie:
            folder = (named or {}).get("movie_folder", "")
            probe = host(f"docker exec {CONTAINER} sh -c 'F=$(command -v ffprobe || echo /usr/lib/jellyfin-ffmpeg/ffprobe); "
                         f"find \"{root}/{folder}\" -type f | while read f; do "
                         f"echo \"== $f\"; $F -v error -show_entries format=duration:stream=codec_type -of compact \"$f\" | sort -u; done'")
            open(os.path.join(EVIDENCE, out, "ffprobe.txt"), "w").write(probe or "")
            blocks = [b for b in (probe or "").split("== ") if b.strip()]
            check("ffprobe", len(blocks) == 1 and all("codec_type=video" in b and "codec_type=audio" in b for b in blocks),
                  f"{len(blocks)} files with video and audio")

    json.dump(results, open(os.path.join(EVIDENCE, out, "checks.json"), "w"), indent=1)
    print(f"\n{sum(r['ok'] for r in results)}/{len(results)} checks passed; evidence in {EVIDENCE}/{out}")
    ok = all(r["ok"] for r in results)
    if not ok:
        g = grabs[0] if grabs else None
        release_side = not grabs or (g and g["state"] in ("failed", "lost") and "import" not in (g.get("message") or ""))
        triage("release/indexer" if release_side else "product",
               "no grab: " + "; ".join(f"{r.get('state')} {r.get('reason')}" for r in reqs) if not grabs
               else f"{g['release_title']} {g['state']} ({g.get('message')}); failed checks: {[r['id'] for r in results if not r['ok']]}")
    record_outcome(FEATURE, {"outcome": "pass" if ok else "fail", "checks": f"{sum(r['ok'] for r in results)}/{len(results)}"})
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "pick":
        cmd_pick()
        sys.exit(0)
    if what in ("cleanup", "baseline", "request", "watch", "verify", "film", "evidence"):
        use_evidence(FEATURE)
    if what == "cleanup":
        delete_previous(FEATURE, "movies", "00-cleanup", sys.argv[3:] if sys.argv[2:3] == ["--titles"] else None)
    elif what == "baseline":
        cmd_baseline()
    elif what == "film":
        print(current(FEATURE)["title"])
    elif what == "evidence":
        print(EVIDENCE)
    elif what == "request":
        cmd_request()
    elif what == "watch":
        cmd_watch()
    elif what == "verify":
        cmd_verify()
    else:
        sys.exit(__doc__)
