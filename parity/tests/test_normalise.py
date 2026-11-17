"""Unit tests for the normalisation rules."""

from __future__ import annotations

from datetime import datetime, timedelta, timezone
from hashlib import sha256

import pytest

from moss_parity.normalise import (
    NormaliseError,
    Normaliser,
    normalise_all_numbers,
    normalise_key_numbers,
    normalise_prometheus,
)

START = datetime(2026, 11, 14, 12, 0, 0, tzinfo=timezone.utc)
END = START + timedelta(minutes=5)


def make() -> Normaliser:
    return Normaliser(START, END)


def test_ids_are_numbered_by_first_appearance_and_stay_consistent() -> None:
    norm = make()
    body = (
        '{"a":"57032ce7-7322-4b29-844a-a8023035d2c9",'
        '"b":"57032ce7-7322-4b29-844a-a8023035d2c9",'
        '"c":"9cb31759-2815-487a-bfa4-452b32fa048d"}'
    )
    assert norm.text(body) == '{"a":"id#1","b":"id#1","c":"id#2"}'
    assert norm.text('/api/v1/libraries/57032ce7-7322-4b29-844a-a8023035d2c9') == (
        "/api/v1/libraries/id#1"
    )


def test_hex_tokens_and_signed_links_are_ids() -> None:
    norm = make()
    session = "35d132ee48a823a3c60440b77f55aed4"  # 32 hex, a user id
    token = "jJmfPIu_YpPMePVuy7XNF_7vAfy8lcTXRGDWOBdJm5o"  # 32 random bytes, base64url
    link = (
        "MzY6MGU2MmM3MDAtY2UwYi00YmYyLWExNzQtODk3YjBlNmI1OGJkOjE3OTQ3MzcwMDI6"
        "YzVjODVlMzk3NWQ4ZjE3ZDk5ZGY4ZWE0OTA5YjVjOGY"
    )
    assert norm.text(session) == "id#1"
    assert norm.text(token) == "id#2"
    out = norm.text(f"/video/{link}/hls/0e62c700-ce0b-4bf2-a174-897b0e6b58bd/master.m3u8")
    assert out.startswith("/video/id#3/hls/id#4/master.m3u8")


def test_long_plain_word_is_not_an_id() -> None:
    norm = make()
    word = "supercalifragilisticexpialidociousness"
    assert norm.text(word) == word


def test_timestamps_inside_the_window_become_one_placeholder() -> None:
    norm = make()
    out = norm.text('{"a":"2026-11-14T12:01:02.123456Z","b":"2026-11-14T07:02:03-05:00"}')
    assert out == '{"a":"<timestamp>","b":"<timestamp>"}'


def test_expiry_timestamp_keeps_its_ttl_in_hours() -> None:
    norm = make()
    expiry = (END + timedelta(hours=6)).strftime("%Y-%m-%dT%H:%M:%SZ")
    assert norm.text(expiry) == "<timestamp:future+6h>"


def test_timestamp_outside_every_bound_fails_loudly() -> None:
    norm = make()
    with pytest.raises(NormaliseError):
        norm.text("2099-01-01T00:00:00Z")


def test_http_date_in_set_cookie() -> None:
    norm = make()
    # 30.7 days after the window start, rounded to whole hours.
    assert norm.text("Expires=Tue, 15 Dec 2026 04:02:08 GMT") == (
        "Expires=<timestamp:future+736h>"
    )


def test_strong_etag_is_checked_against_the_body() -> None:
    norm = make()
    body = b'{"hello":"world"}\n'
    good = '"' + sha256(body).hexdigest() + '"'
    assert norm.etag(good, body) == '"sha256(body)"'
    with pytest.raises(NormaliseError):
        norm.etag(good, b'{"hello":"other"}\n')


def test_weak_etags_map_to_stable_placeholders() -> None:
    norm = make()
    a = 'W/"' + "a" * 64 + '"'
    b = 'W/"' + "b" * 64 + '"'
    assert norm.etag(a, b"") == "weak#1"
    assert norm.etag(a, b"") == "weak#1"
    assert norm.etag(b, b"") == "weak#2"


def test_prometheus_values_go_but_metric_names_and_labels_stay() -> None:
    norm = make()
    text = (
        "# HELP moss_http_request_duration_seconds HTTP request duration.\n"
        "# TYPE moss_http_request_duration_seconds histogram\n"
        'moss_http_request_duration_seconds_bucket{route="GET /api/v1/titles",le="0.005"} 7\n'
        'moss_http_request_duration_seconds_sum{route="GET /api/v1/titles"} 0.0015\n'
    )
    out = normalise_prometheus(text, norm)
    assert "moss_http_request_duration_seconds_bucket" in out
    assert 'route="GET /api/v1/titles"' in out
    assert "0.0015" not in out
    assert out.count("<num>") == 2


def test_key_numbers_and_all_numbers() -> None:
    text = '{"uptime_s":12,"libraries":[{"counts":{"movies":7}}],"name":"x1"}'
    assert normalise_key_numbers(text, ["uptime_s"]) == (
        '{"uptime_s":<num>,"libraries":[{"counts":{"movies":7}}],"name":"x1"}'
    )
    out = normalise_all_numbers(text)
    assert '"name":"x1"' in out
    assert "12" not in out and "7" not in out
