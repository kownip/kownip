#!/usr/bin/env python3
"""Verify that a running kownip server downloads series episodes from Usenet into a library
(features/download-show-usenet.md). The series half of server/download.py, with the same plumbing and rules.

Each run takes a series and an anime that no earlier run used (series-pool.json, the used lists in rotation.json),
and first deletes the previous run's series and anime with their files, so the library does not grow.

    server/download_show.py pick        # choose this run's series and anime and the evidence folder; print them
    server/download_show.py cleanup     # delete the previous run's series and anime; remove open grabs, cancel open requests
    server/download_show.py baseline    # save the counters before the requests
    server/download_show.py request     # series: a whole season (a season pack) and two single episodes
    server/download_show.py anime       # anime: Episode numbering off, then Absolute; release search and grab by absolute number
    server/download_show.py watch       # follow the grabs until each is imported or failed
    server/download_show.py verify      # season folder, file name, episode match, owned: one PASS/FAIL line per check
    server/download_show.py play-args   # print the episodes for play.mjs (VERIFY_EPISODES)
    server/download_show.py evidence    # print this run's evidence folder (VERIFY_EVIDENCE for play.mjs)

Environment: as server/download.py, and VERIFY_SHOW_LIBRARY (the show library's name, default Shows). The requests
use the library's own quality profile.
"""
import datetime
import json
import os
import re
import sys
import time
import urllib.parse

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # `python3 -I` leaves the script's folder out
import download as d  # noqa: E402

SERIES, ANIME = "download-show-usenet", "download-show-usenet-anime"
SHOW_LIB = os.environ.get("VERIFY_SHOW_LIBRARY", "Shows")
POOL = json.load(open(os.path.join(d.SKILL, "series-pool.json")))
# An absolute-numbered release names no season: "Show - 26 (1080p)", "[Group] Show - 026v2 [1080p]".
ABSOLUTE_ONLY = re.compile(r"(?<![Ss]\d)(?<![Ee])\s-\s(\d{2,4})(?:v\d)?\b")
SEASON_EP = re.compile(r"\b[Ss]\d{1,2}[Ee]\d{1,4}\b")


def norm(t):
    return re.sub(r"[^a-z0-9]", "", (t or "").lower())


def show_lib():
    return d.library(SHOW_LIB)


def find_series(entry):
    """The online-search hit of the pool entry: the same title (letters and digits only), else the same year."""
    q = entry["query"]
    for _ in range(4):
        st, found = d.save("01-request", "search-" + norm(q), "/search/online?q=" + urllib.parse.quote(q))
        if st != 429:
            break
        # moss limits online searches per user and minute (`rate_limited`, crates/search/src/online.rs `take`): wait
        # for the window. This waits for a limit; it is not a retry of a failed check.
        print("online search is rate limited (429): waiting 61 s", flush=True)
        time.sleep(61)
    shows = [h for h in d.items(found) if h.get("kind") in ("series", "tv", "show")]
    hit = next((h for h in shows if norm(h.get("title")) == norm(entry["title"])), None) or \
        next((h for h in shows if h.get("year") == entry["year"] and norm(q) in norm(h.get("title"))), None)
    if not hit:
        sys.exit(d.triage("product", f"online search for {q!r} has no series {entry['title']} ({entry['year']})"))
    return hit


def post_request(body, label):
    st, out = d.call("POST", "/requests", body)
    json.dump({"status": st, "body": out}, open(os.path.join(d.EVIDENCE, "01-request", label + ".json"), "w"), indent=1)
    if st not in (200, 201):
        sys.exit(d.triage("product", f"POST /requests ({label}) answered {st}: {out}"))
    return out


def episodes(series_id):
    st, out = d.call("GET", f"/series/{series_id}/episodes")
    return d.items(out) if st == 200 else []


def wait_guide(series_id, want, what):
    """Waits (2 min at most) until the series' guide lists the episodes `want` picks."""
    for _ in range(60):
        eps = episodes(series_id)
        hit = want(eps)
        if hit:
            return eps, hit
        time.sleep(2)
    sys.exit(d.triage("product", f"the guide of the series has no {what} after 2 min"))


def cmd_cleanup():
    for feature in (SERIES, ANIME):
        d.delete_previous(feature, "shows", "00-cleanup-" + feature.rsplit("-", 1)[-1])


def cmd_pick():
    s = d.pick_from(SERIES, POOL["series"])
    a = d.pick_from(ANIME, POOL["anime"])
    now = datetime.datetime.now(datetime.timezone.utc).isoformat()
    d.update_current(SERIES, started=now)
    d.update_current(ANIME, started=now, evidence=s["evidence"])  # one folder for the run
    print(f"series: {s['title']} ({s['year']}), season {s['season']} whole, S{s['episodes']['season']:02d} episodes {s['episodes']['numbers']}")
    print(f"anime: {a['title']} ({a['year']}), absolute episodes {a['absolute']}")
    print(f"evidence: {s['evidence']}")


def cmd_request():
    lib, s = show_lib(), d.current(SERIES)
    os.makedirs(os.path.join(d.EVIDENCE, "01-request"), exist_ok=True)
    hit = find_series(s)
    season = post_request({"metadata_id": hit["id"], "library_id": lib["id"], "season": s["season"]}, "request-season")
    single = post_request({"metadata_id": hit["id"], "library_id": lib["id"], "season": s["episodes"]["season"],
                           "episodes": s["episodes"]["numbers"]}, "request-episodes")
    d.update_current(SERIES, requests=[season["id"], single["id"]], titles=[season.get("title_id") or single.get("title_id")])
    print(f"requested {hit['title']}: season {s['season']} ({season['state']}), "
          f"S{s['episodes']['season']:02d} {s['episodes']['numbers']} ({single['state']})")


def accepted_absolute(rs):
    """The accepted releases whose name is absolute-only (no SxxEyy), with the number they name."""
    out = []
    for r in rs.get("releases", []) if isinstance(rs, dict) else []:
        m = ABSOLUTE_ONLY.search(r["title"])
        if r.get("accepted") and m and not SEASON_EP.search(r["title"]):
            out.append((int(m.group(1)), r["title"]))
    return out


def cmd_anime():
    """Absolute numbering: with Episode numbering `seasons` and series type `standard` (the toggle off) a release named
    only by an absolute number is not taken for the episode; with `absolute` and `anime` (on) it is, and the episode
    search grabs it."""
    lib, a = show_lib(), d.current(ANIME)
    out = "02-anime"
    os.makedirs(os.path.join(d.EVIDENCE, out), exist_ok=True)
    os.makedirs(os.path.join(d.EVIDENCE, "01-request"), exist_ok=True)
    hit = find_series(a)
    # Added with nothing searched and nothing monitored: the episode searches below are the only grabs.
    req = post_request({"metadata_id": hit["id"], "library_id": lib["id"], "season": 1, "episodes": [1],
                        "search": False, "monitor": "none", "series_type": "standard"}, "request-anime")
    sid = req.get("title_id")
    if not sid:
        sys.exit(d.triage("product", f"the anime request has no title_id: {req}"))
    d.update_current(ANIME, requests=[req["id"]], titles=[sid])
    want = lambda eps: [next((e for e in eps if e.get("absolute_number") == n and e.get("id")), None) for n in a["absolute"]]
    eps, targets = wait_guide(sid, lambda eps: all(want(eps)) and want(eps), f"episodes with absolute numbers {a['absolute']}")
    json.dump(eps, open(os.path.join(d.EVIDENCE, out, "episodes-seasons.json"), "w"), indent=1)

    st, body = d.call("PATCH", f"/admin/series/{sid}/settings", {"series_type": "standard", "episode_order": "seasons"})
    json.dump({"status": st, "body": body}, open(os.path.join(d.EVIDENCE, out, "toggle-off.json"), "w"), indent=1)
    results = []

    def check(cid, ok, detail):
        results.append({"id": cid, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {cid}: {detail}", flush=True)

    for e in targets:
        st, rs = d.call("POST", f"/admin/episodes/{e['id']}/release-search", {})
        json.dump({"status": st, "body": rs}, open(os.path.join(d.EVIDENCE, out, f"off-release-search-{e['absolute_number']}.json"), "w"), indent=1)
        taken = accepted_absolute(rs)
        check(f"off-no-absolute[{e['absolute_number']}]", st == 200 and not taken,
              f"S{e['season_number']:02d}E{e['number']:02d} with the toggle off: {st}, absolute-only releases accepted {taken[:3]}")

    st, body = d.call("PATCH", f"/admin/series/{sid}/settings", {"series_type": "anime", "episode_order": "absolute"})
    json.dump({"status": st, "body": body}, open(os.path.join(d.EVIDENCE, out, "toggle-on.json"), "w"), indent=1)
    check("toggle-on", st == 200 and (body or {}).get("episode_order") == "absolute", f"PATCH settings: {st}")
    eps = episodes(sid)
    json.dump(eps, open(os.path.join(d.EVIDENCE, out, "episodes-absolute.json"), "w"), indent=1)
    grabs = []
    for n in a["absolute"]:
        e = next((x for x in eps if x.get("absolute_number") == n and x.get("id")), None)
        check(f"absolute-order[{n}]", e and e["season_number"] == 1 and e["number"] == n,
              f"absolute {n} is {'S%02dE%02d' % (e['season_number'], e['number']) if e else 'missing'} (want S01E{n:02d})")
        if not e:
            continue
        st, rs = d.call("POST", f"/admin/episodes/{e['id']}/release-search", {})
        json.dump({"status": st, "body": rs}, open(os.path.join(d.EVIDENCE, out, f"on-release-search-{n}.json"), "w"), indent=1)
        taken = accepted_absolute(rs)
        check(f"on-absolute-accepted[{n}]", any(k == n for k, _ in taken) and all(k == n for k, _ in taken),
              f"absolute-only releases accepted {taken[:3]}")
        st, res = d.call("POST", f"/admin/episodes/{e['id']}/search", {})
        json.dump({"status": st, "body": res}, open(os.path.join(d.EVIDENCE, out, f"search-{n}.json"), "w"), indent=1)
        grab = (res or {}).get("grab") if isinstance(res, dict) else None
        check(f"grabbed[{n}]", st == 200 and res.get("outcome") == "grabbed", f"{st} {res.get('outcome') if isinstance(res, dict) else res}"
              f" {grab.get('release_title') if grab else ''} {res.get('reasons') if isinstance(res, dict) and not grab else ''}")
        if grab:
            grabs.append(grab["id"])
    d.update_current(ANIME, grabs=grabs)
    json.dump(results, open(os.path.join(d.EVIDENCE, out, "checks.json"), "w"), indent=1)
    if not all(r["ok"] for r in results):
        bad = [r for r in results if not r["ok"]]
        side = "release/indexer" if all(r["id"].startswith(("grabbed", "on-absolute-accepted")) for r in bad) and \
            all(not accepted_absolute(json.load(open(os.path.join(d.EVIDENCE, out, f"on-release-search-{n}.json")))["body"]) for n in a["absolute"]
                if os.path.exists(os.path.join(d.EVIDENCE, out, f"on-release-search-{n}.json"))) else "product"
        d.triage(side, f"anime {a['title']}: {[r['id'] + ': ' + r['detail'] for r in bad]}")


def run_grabs(feature):
    """The grabs of this run for `feature`: those its requests made and those its episode searches made."""
    cur = d.current(feature)
    _, grabs = d.call("GET", "/admin/grabs")
    return [g for g in d.items(grabs) if g.get("request_id") in set(cur.get("requests", [])) or g["id"] in set(cur.get("grabs", []))]


def cmd_watch(limit_s=3 * 3600, every_s=30):
    log = os.path.join(d.EVIDENCE, "watch-show.log")
    end, peak = time.time() + limit_s, 0
    while time.time() < end:
        grabs = run_grabs(SERIES) + run_grabs(ANIME)
        _, reqs = d.call("GET", "/requests")
        mine = [r for r in d.items(reqs) if r["id"] in set(d.current(SERIES)["requests"])]
        socks = d.usenet_sockets()
        peak = max(peak, socks or 0)
        line = (f"{datetime.datetime.now():%H:%M:%S} sockets={socks} peak={peak} | "
                + " ".join(f"S{r.get('season')}{r.get('episodes') or ''}={r['state']}" for r in mine) + " | "
                + " ".join(f"{g['release_title'][:36]}={g['state']}" for g in grabs))
        open(log, "a").write(line + "\n")
        print(line, flush=True)
        if socks is not None and socks > d.CAP:
            open(log, "a").write(f"!!! {socks} Usenet sockets, over the cap of {d.CAP}\n")
        terminal = ("imported", "failed", "import_failed", "lost", "removed")
        settled = bool(grabs) and all(g["state"] in terminal for g in grabs)
        if settled and all(r["state"] in ("available", "declined", "cancelled") for r in mine):
            break
        if settled and any(g["state"] != "imported" for g in grabs):
            break  # a failed grab: triaged by `verify`, never retried here
        if not grabs and time.time() > end - limit_s + 20 * 60:
            open(log, "a").write("no grab after 20 min\n")
            break
        time.sleep(every_s)


def cmd_verify():
    results = []

    def check(cid, ok, detail):
        results.append({"id": cid, "ok": bool(ok), "detail": detail})
        print(f"{'PASS' if ok else 'FAIL'} {cid}: {detail}", flush=True)

    out = "10-verify-show"
    os.makedirs(os.path.join(d.EVIDENCE, out), exist_ok=True)
    lib, s, a = show_lib(), d.current(SERIES), d.current(ANIME)
    _, reqs = d.save(out, "requests", "/requests")
    mine = [r for r in d.items(reqs) if r["id"] in set(s["requests"])]
    check("requests-available", len(mine) == 2 and all(r["state"] == "available" for r in mine),
          ", ".join(f"S{r.get('season')} {r.get('episodes') or 'whole'}={r['state']} ({r.get('reason')})" for r in mine))
    sg, ag = run_grabs(SERIES), run_grabs(ANIME)
    json.dump({"series": sg, "anime": ag}, open(os.path.join(d.EVIDENCE, out, "grabs.json"), "w"), indent=1)
    pack = [g for g in sg if re.search(rf"\b[Ss]{s['season']:02d}\b(?![Ee]\d)", g["release_title"]) or
            re.search(rf"[Ss]eason[ ._]?{s['season']}\b", g["release_title"])]
    check("season-pack-grabbed", pack, f"season {s['season']} grabs: {[g['release_title'] for g in sg]}")
    check("grabs-imported", sg + ag and all(g["state"] == "imported" for g in sg + ag),
          ", ".join(f"{g['release_title'][:50]}={g['state']} ({g.get('message')})" for g in sg + ag))
    check("grabs-usenet", all(g["protocol"] == "usenet" for g in sg + ag), "every grab went to a Usenet client")

    owned_args = []
    for feature, entry, wanted in ((SERIES, s, None), (ANIME, a, None)):
        sid = (entry.get("titles") or [None])[0]
        if not sid:
            check(f"series[{entry['title']}]", False, "the run recorded no series id")
            continue
        eps = episodes(sid)
        json.dump(eps, open(os.path.join(d.EVIDENCE, out, f"episodes-{norm(entry['title'])}.json"), "w"), indent=1)
        if feature == SERIES:
            want = [e for e in eps if e["season_number"] == s["season"] and e.get("id")] + \
                   [e for e in eps if e["season_number"] == s["episodes"]["season"] and e["number"] in s["episodes"]["numbers"]]
            check("season-size", 3 <= len([e for e in eps if e["season_number"] == s["season"]]) <= 12,
                  f"season {s['season']} has {len([e for e in eps if e['season_number'] == s['season']])} episodes")
        else:
            want = [e for e in eps if e.get("absolute_number") in a["absolute"]]
        _, files = d.save(out, f"files-{norm(entry['title'])}", f"/admin/series/{sid}/files")
        by_ep = {}
        for f in d.items(files):
            for e in f["episodes"]:
                by_ep.setdefault((e["season"], e["number"]), []).append(f)
        for e in want:
            key = (e["season_number"], e["number"])
            tag = f"{entry['title']} S{key[0]:02d}E{key[1]:02d}" + (f" (abs {e.get('absolute_number')})" if feature == ANIME else "")
            fs = by_ep.get(key, [])
            check(f"episode-matched[{tag}]", len(fs) == 1 and e.get("playable"), f"files {[f['rel_path'] for f in fs]}, playable {e.get('playable')}")
            if not fs:
                continue
            st, named = d.call("POST", "/admin/naming/test", {"episode_id": e["id"]})
            json.dump({"status": st, "body": named}, open(os.path.join(d.EVIDENCE, out, f"naming-{norm(tag)}.json"), "w"), indent=1)
            named = named if isinstance(named, dict) else {}
            folder = f"{named.get('series_folder')}/{named.get('season_folder')}" if named.get("season_folder") else named.get("series_folder")
            got = fs[0]["rel_path"]
            check(f"season-folder[{tag}]", os.path.dirname(got) == folder, f"{os.path.dirname(got)!r}, the scheme says {folder!r}")
            if f"S{key[0]:02d}E{key[1]:02d}" in got and pack:
                # A pack's files keep the scheme's episode name; a pack holds them all, so each is named alone.
                pass
            check(f"file-name[{tag}]", os.path.splitext(os.path.basename(got))[0] == named.get("episode_file"),
                  f"{os.path.basename(got)!r}, the scheme says {named.get('episode_file')!r}")
        played = next((e for e in want if by_ep.get((e["season_number"], e["number"]))), None)
        if played:
            owned_args.append({"series": entry["title"], "season": played["season_number"], "episode": played["number"],
                               "id": played["id"], "title": played["title"],
                               "owned": [{"id": e["id"], "season": e["season_number"], "number": e["number"]} for e in want if e.get("id")]})
        _, hist = d.save(out, f"history-{norm(entry['title'])}", f"/admin/series/{sid}/history")
        kinds = [h.get("event") or h.get("kind") or h.get("type") for h in d.items(hist)]
        check(f"history[{entry['title']}]", "grabbed" in kinds and "imported" in kinds and "download_failed" not in kinds, f"events={kinds}")
    d.update_current(SERIES, play=owned_args)

    _, q = d.save(out, "download-queue", "/admin/download-queue")
    # Only this run's entries: kn-dev is shared, and other users' grabs may be downloading.
    ours = {*s.get("requests", []), *a.get("requests", []), *s.get("grabs", []), *a.get("grabs", []), *(g["id"] for g in sg + ag)}
    left = [e for e in d.items(q) if e.get("request_id") in ours or e.get("id") in ours or e.get("grab_id") in ours]
    check("queue-empty", not left, f"{len(left)} of this run's entries left in the download queue ({len(d.items(q))} in all)")
    root = lib["root_path"]
    fs = d.host(f"cd '{root}' && find . -path ./.kownip-usenet -prune -o -type f -printf '%u:%g %s %p\\n' | sort; "
                f"echo ---; find '{root}' -name '*.kownip-partial' | wc -l")
    if fs is None:
        check("filesystem", False, "not checked: VERIFY_SSH is empty")
    else:
        open(os.path.join(d.EVIDENCE, out, "filesystem.txt"), "w").write(fs)
        check("no-partials", fs.split("---")[1].strip() == "0", f"{fs.split('---')[1].strip()} .kownip-partial files")
        lines = fs.split("---")[0]
        left = []
        for f in ("00-cleanup-usenet", "00-cleanup-anime"):
            p = os.path.join(d.EVIDENCE, f, "cleanup.json")
            if os.path.exists(p):
                left += [x["delete"] for x in json.load(open(p))["deleted"] if x.get("delete") and f" ./{x['delete'].replace(':', '')}" in lines]
        check("previous-deleted", not left, f"files left of the previous run's series: {left}")
    json.dump(results, open(os.path.join(d.EVIDENCE, out, "checks.json"), "w"), indent=1)
    print(f"\n{sum(r['ok'] for r in results)}/{len(results)} checks passed; evidence in {d.EVIDENCE}/{out}")
    ok = all(r["ok"] for r in results)
    if not ok:
        bad = [r["id"] for r in results if not r["ok"]]
        lost = [g for g in sg + ag if g["state"] in ("failed", "lost")]
        side = "release/indexer" if lost and all(b.startswith(("grabs-imported", "requests-available", "episode-matched", "history")) for b in bad) else "product"
        d.triage(side, f"failed checks {bad}; failed or lost grabs {[(g['release_title'], g.get('message')) for g in lost]}")
    for feature in (SERIES, ANIME):
        d.record_outcome(feature, {"outcome": "pass" if ok else "fail"})
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    what = sys.argv[1] if len(sys.argv) > 1 else ""
    if what == "pick":
        cmd_pick()
        sys.exit(0)
    d.use_evidence(SERIES)
    if what == "cleanup":
        cmd_cleanup()
    elif what == "baseline":
        d.cmd_baseline()
    elif what == "request":
        cmd_request()
    elif what == "anime":
        cmd_anime()
    elif what == "watch":
        cmd_watch()
    elif what == "verify":
        cmd_verify()
    elif what == "play-args":
        print(json.dumps(d.current(SERIES).get("play", [])))
    elif what == "evidence":
        print(d.EVIDENCE)
    else:
        sys.exit(__doc__)
