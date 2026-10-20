#!/usr/bin/env python3
"""Unit test for the verifier's init-segment gate (backlog D).

A manifest may advertise EXT-X-MAP / an MPD initialization URL; if that URL
returns an error or a body that is not a usable init, the stream is unplayable
and the verdict must say so. This gate was missing until 2026-10-20: a 500 on
`hlsfmp4 avc_flac.mkv`'s init still produced a PASSED verdict (backlog A4).

No HTTP server: the verifier takes a client object, so a fake one is enough.
"""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import verify_timing  # noqa: E402


class _Resp(object):
    def __init__(self, status, body=b""):
        self.status = status
        self.body = body


class _Client(object):
    def __init__(self, resp):
        self.resp = resp

    def get(self, url, **kwargs):
        return self.resp


class InitGateTest(unittest.TestCase):
    def setUp(self):
        verify_timing.STRUCTURAL.clear()

    def kinds(self):
        return [e.get("kind", "") for e in verify_timing.STRUCTURAL]

    def test_500_init_is_structural(self):
        track_map = verify_timing.init_track_map(
            _Client(_Resp(500, b"mp4: synthesised stsd length 52 differs")),
            "http://x/init-v1-a1.mp4", "fmp4")
        self.assertEqual(track_map, {})
        self.assertTrue(any("not served" in k for k in self.kinds()),
                        "a 500 init must fail the verdict, got %r" % self.kinds())

    def test_non_mp4_init_is_structural(self):
        track_map = verify_timing.init_track_map(
            _Client(_Resp(200, b"this is not an mp4")),
            "http://x/init-v1-a1.mp4", "fmp4")
        self.assertEqual(track_map, {})
        self.assertTrue(any("not a valid ISO-BMFF init" in k for k in self.kinds()),
                        "junk init must fail the verdict, got %r" % self.kinds())

    def test_real_init_is_clean(self):
        path = os.path.join(HERE, "..", "oracle", "ffmpeg", "avc_aac.mp4",
                            "fmp4", "init.mp4")
        if not os.path.exists(path):
            self.skipTest("oracle init not built (make -C tests oracle)")
        with open(path, "rb") as f:
            body = f.read()
        track_map = verify_timing.init_track_map(
            _Client(_Resp(200, body)), "http://x/init-v1-a1.mp4", "fmp4")
        self.assertEqual(self.kinds(), [], "a valid init must not be flagged")
        self.assertTrue(track_map, "valid init must yield tracks")

    def test_no_init_is_not_an_error(self):
        # MPEG-TS playlists have no EXT-X-MAP; the gate must stay silent.
        self.assertEqual(verify_timing.init_track_map(
            _Client(_Resp(500)), None, "fmp4"), {})
        self.assertEqual(self.kinds(), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
