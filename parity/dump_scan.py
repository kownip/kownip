#!/usr/bin/env python3
"""Dump the rows a scan writes, with the random ids and timestamps removed, so
the Go oracle's answer and the Rust port's can be compared byte for byte.

Usage: dump_scan.py <moss.db> > rows.json
"""
import json
import sqlite3
import sys


def main(path):
    conn = sqlite3.connect(path)
    conn.row_factory = sqlite3.Row
    out = {}

    out["libraries"] = [
        {
            "name": row["name"],
            "kind": row["kind"],
            "storage_type": row["storage_type"],
            "scan_interval_s": row["scan_interval_s"],
            "auto_metadata": row["auto_metadata"],
        }
        for row in conn.execute("SELECT * FROM libraries ORDER BY name")
    ]

    movie_cols = [
        "title",
        "sort_title",
        "year",
        "match_status",
        "original_title",
        "original_language",
        "release_date",
        "runtime_s",
        "status",
        "overview",
        "tagline",
        "homepage",
        "content_rating",
        "adult",
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "collection_name",
        "locked_fields",
    ]
    out["movies"] = [
        {col: row[col] for col in movie_cols}
        for row in conn.execute("SELECT * FROM movies ORDER BY title, year")
    ]

    out["series"] = [
        {
            row["title"]: None,
        }
        for row in conn.execute("SELECT * FROM series ORDER BY title")
    ]
    out["series"] = [
        {
            "title": row["title"],
            "sort_title": row["sort_title"],
            "year": row["year"],
            "match_status": row["match_status"],
        }
        for row in conn.execute("SELECT * FROM series ORDER BY title")
    ]

    out["seasons"] = [
        {
            "series": row["title"],
            "number": row["number"],
        }
        for row in conn.execute(
            "SELECT seasons.number AS number, series.title AS title FROM seasons "
            "JOIN series ON series.id = seasons.series_id ORDER BY title, number"
        )
    ]

    out["episodes"] = [
        {
            "series": row["title"],
            "season": row["number"],
            "number": row["number_1"],
            "title": row["title_1"],
            "match_status": row["match_status"],
            "runtime_s": row["runtime_s"],
        }
        for row in conn.execute(
            "SELECT series.title AS title, seasons.number AS number, episodes.number AS number_1, "
            "episodes.title AS title_1, episodes.match_status AS match_status, "
            "episodes.runtime_s AS runtime_s FROM episodes "
            "JOIN seasons ON seasons.id = episodes.season_id "
            "JOIN series ON series.id = episodes.series_id ORDER BY title, number, number_1"
        )
    ]

    # video_files: the owner is named by title, the version and the mtimes are
    # excluded (a copy has its own inode and mtime).
    out["video_files"] = [
        {
            "rel_path": row["rel_path"],
            "size": row["size"],
            "owner_kind": row["owner_kind"],
            "owner": row["owner"],
            "edition": row["edition"],
            "container": row["container"],
            "duration_ms": row["duration_ms"],
            "media_info": row["media_info"] is not None,
            "probed": row["probed_at"] is not None,
            "removed": row["removed_at"] is not None,
        }
        for row in conn.execute(
            "SELECT video_files.*, "
            "CASE video_files.owner_kind "
            "  WHEN 'movie' THEN (SELECT title FROM movies WHERE id = video_files.owner_id) "
            "  WHEN 'episode' THEN (SELECT series.title || ' S' || seasons.number || 'E' || episodes.number "
            "    FROM episodes JOIN seasons ON seasons.id = episodes.season_id "
            "    JOIN series ON series.id = episodes.series_id WHERE episodes.id = video_files.owner_id) "
            "  WHEN 'series' THEN (SELECT title FROM series WHERE id = video_files.owner_id) "
            "  ELSE video_files.owner_id END AS owner "
            "FROM video_files ORDER BY rel_path"
        )
    ]

    out["tracks"] = [
        {
            "file": row["rel_path"],
            "type": row["type"],
            "number": row["number"],
            "codec": row["codec"],
            "language": row["language"],
            "title": row["title"],
            "default": row["is_default"],
            "forced": row["is_forced"],
            "channels": row["channels"],
            "width": row["width"],
            "height": row["height"],
            "hdr_format": row["hdr_format"],
            "profile": row["profile"],
        }
        for row in conn.execute(
            "SELECT tracks.*, video_files.rel_path AS rel_path FROM tracks "
            "JOIN video_files ON video_files.id = tracks.video_file_id "
            "ORDER BY rel_path, tracks.type, tracks.number"
        )
    ]

    json.dump(out, sys.stdout, indent=2, sort_keys=True, ensure_ascii=False)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main(sys.argv[1])
