#!/usr/bin/env python3
"""Unit test for the verifier's cross-fragment PTS check.

A fragment is presented from its earliest PTS. In an open GOP that is a leading
picture, not the key frame the fragment starts with in decode order (HEVC
RASL/RADL, ISO/IEC 23008-2 clause 3: a leading picture precedes its IRAP picture
in output order). Comparing the key frame's PTS instead reports a gap of one
frame per leading picture that no player sees.
"""
import os
import struct
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import analysis  # noqa: E402

FRAME = 3000


def _box(kind, payload):
    return struct.pack(">I4s", 8 + len(payload), kind) + payload


def _fragment(index, first_frame, presentation):
    """A one-track fMP4 fragment: frames in decode order from DTS first_frame,
    each with the display position `presentation` gives it."""
    samples = b"".join(
        struct.pack(">IIi", FRAME, 1, (shown - first_frame - i) * FRAME)
        for i, shown in enumerate(presentation))
    # sample duration, size and composition offset present; version 1 (signed)
    trun = _box(b"trun", struct.pack(">II", 1 << 24 | 0xB00, len(presentation)) + samples)
    tfhd = _box(b"tfhd", struct.pack(">II", 0x020000, 1))
    tfdt = _box(b"tfdt", struct.pack(">IQ", 1 << 24, first_frame * FRAME))
    moof = _box(b"moof", _box(b"mfhd", struct.pack(">II", 0, index))
                + _box(b"traf", tfhd + tfdt + trun))
    timings = analysis.fmp4_fragment_timing(
        "seg-%d" % index, moof + _box(b"mdat", b"x" * len(presentation)),
        {1: {"media_type": "video", "timescale": 90000}}, index)
    assert len(timings) == 1, timings
    return timings[0]


class PtsContinuityTest(unittest.TestCase):
    def pts_gaps(self, *video):
        # The tolerance is the GCD of all fragment start deltas, so a lone
        # frame-grid stream tolerates whole frames. AAC beside it (1920-tick
        # frames, as in hevc_aac.mp4) brings that below one video frame.
        audio = [analysis.FragmentTiming(
            "seg-%d" % i, i, "audio", "audio", at, at, at + 9600, at + 9600, "fmp4",
            frame_duration=1920, exact_duration=True) for i, at in ((1, 0), (2, 9600))]
        errors = analysis.check_stream_continuity(list(video) + audio)
        return [e["gap"] for e in errors
                if e["kind"] == "in-stream PTS gap (missing media)"]

    # Display positions, two frames of reorder delay. Frames 2..5 are shown by
    # fragment 1; fragment 2 opens with the key frame of position 7, whose
    # leading picture (position 6) follows it in decode order.
    LEAD_IN = [2, 4, 3, 5]
    OPEN_GOP = [7, 6, 9, 8]

    def test_leading_pictures_are_not_a_gap(self):
        self.assertEqual(self.pts_gaps(_fragment(1, 0, self.LEAD_IN),
                                       _fragment(2, 4, self.OPEN_GOP)), [])

    def test_lost_leading_picture_is_a_gap(self):
        self.assertEqual(self.pts_gaps(_fragment(1, 0, self.LEAD_IN),
                                       _fragment(2, 4, [7, 9, 8, 10])), [FRAME])

    def test_lost_last_frame_before_an_open_gop_is_a_gap(self):
        self.assertEqual(self.pts_gaps(_fragment(1, 0, [2, 4, 3]),
                                       _fragment(2, 4, self.OPEN_GOP)), [FRAME])

    def test_lost_last_frame_before_a_closed_gop_is_a_gap(self):
        self.assertEqual(self.pts_gaps(_fragment(1, 0, [2, 4, 3]),
                                       _fragment(2, 4, [6, 8, 7, 9])), [FRAME])


if __name__ == "__main__":
    unittest.main(verbosity=2)
