#!/usr/bin/env python3
"""Writes the snapshot of the TRaSH Guides that kownip's presets come from.

    scripts/refresh-trash-guides.py            the newest commit of the guides
    scripts/refresh-trash-guides.py <commit>   that commit (the full 40 characters)

It reads the JSON of the guides from GitHub and writes crates/acquisition/presets/trash-guides.json, one item on a line,
so that a diff shows what changed. It also writes the licence text to LICENSES/. A server never reads the guides over
the network: an update of the presets is an update of this file. After a refresh, run the tests of moss-acquisition:
they read every item of the snapshot.

The archive is read in memory. Nothing in it is run or written to disk as it is.
"""

import io
import json
import re
import sys
import tarfile
import urllib.request
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parent.parent
SNAPSHOT = ROOT / "crates/acquisition/presets/trash-guides.json"
LICENCE = ROOT / "LICENSES/trash-guides-MIT.txt"
REPO = "TRaSH-Guides/Guides"
APPS = ("sonarr", "radarr")
# The folders of an app that the presets use. The file names and the naming schemes are not used.
LISTS = {
    "formats": "cf",
    "format_groups": "cf-groups",
    "profiles": "quality-profiles",
    "sizes": "quality-size",
}
# Links and texts that kownip does not show.
UNUSED = {"$schema", "trash_regex", "trash_url"}
MAX_BYTES = 64 * 1024 * 1024


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "refresh-trash-guides"})
    with urllib.request.urlopen(request, timeout=60) as answer:
        body = answer.read(MAX_BYTES + 1)
    if len(body) > MAX_BYTES:
        sys.exit(f"{url} is larger than {MAX_BYTES} bytes.")
    return body


def read_files(archive):
    """The licence text and the JSON files under docs/json, by their path there."""
    licence, files = None, {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar:
            if not member.isfile() or member.size > 1024 * 1024:
                continue
            # The first part is the folder GitHub puts everything in.
            path = PurePosixPath(*PurePosixPath(member.name).parts[1:])
            if path == PurePosixPath("LICENSE"):
                licence = tar.extractfile(member).read().decode("utf-8")
            elif path.parts[:2] == ("docs", "json") and path.suffix == ".json":
                files[PurePosixPath(*path.parts[2:])] = json.loads(tar.extractfile(member).read())
    return licence, files


def snapshot_of(files, commit, date):
    snapshot = {"source": {"name": "TRaSH Guides", "repository": f"https://github.com/{REPO}", "commit": commit, "date": date}}
    for app in APPS:
        part = {}
        for name, folder in LISTS.items():
            found = [item for path, item in sorted(files.items()) if path.parent == PurePosixPath(app, folder)]
            if not found:
                sys.exit(f"The guides have no files in docs/json/{app}/{folder}. Has their layout changed?")
            part[name] = [{key: value for key, value in item.items() if key not in UNUSED} for item in found]
        part["profile_groups"] = files[PurePosixPath(app, "quality-profile-groups", "groups.json")]
        # Each entry is a set of formats of which a profile may use only one.
        conflicts = files[PurePosixPath(app, "conflicts.json")]["custom_formats"]
        part["conflicts"] = [sorted(entry) for entry in conflicts]
        snapshot[app] = part
    return snapshot


def text_of(snapshot):
    """JSON with each item of a list on a line of its own."""
    line = lambda value: json.dumps(value, ensure_ascii=False, separators=(",", ":"))
    lines = ["{", f'"source":{line(snapshot["source"])},']
    for app in APPS:
        lines.append(f'"{app}":{{')
        lists = list(snapshot[app].items())
        for i, (name, items) in enumerate(lists):
            lines.append(f'"{name}":[')
            lines += [line(item) + ("," if n < len(items) - 1 else "") for n, item in enumerate(items)]
            lines.append("]," if i < len(lists) - 1 else "]")
        lines.append("}," if app != APPS[-1] else "}")
    return "\n".join([*lines, "}", ""])


def main():
    wanted = sys.argv[1] if len(sys.argv) > 1 else "master"
    if wanted != "master" and not re.fullmatch(r"[0-9a-f]{40}", wanted):
        sys.exit("Give the full commit, 40 characters.")
    head = json.loads(fetch(f"https://api.github.com/repos/{REPO}/commits/{wanted}"))
    commit, date = head["sha"], head["commit"]["committer"]["date"][:10]
    licence, files = read_files(fetch(f"https://codeload.github.com/{REPO}/tar.gz/{commit}"))
    if not licence or "MIT License" not in licence:
        sys.exit("The guides are no longer under the MIT licence. Do not update the snapshot.")
    text = text_of(snapshot_of(files, commit, date))
    json.loads(text)
    SNAPSHOT.parent.mkdir(parents=True, exist_ok=True)
    SNAPSHOT.write_text(text, encoding="utf-8")
    LICENCE.write_text(licence.strip() + "\n", encoding="utf-8")
    print(f"{SNAPSHOT.relative_to(ROOT)}: {commit} of {date}, {len(text.encode()) // 1024} KB")


if __name__ == "__main__":
    main()
