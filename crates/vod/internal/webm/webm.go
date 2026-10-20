// Package webm writes DASH WebM init segments and media fragments.
//
// Port of vod/mkv/mkv_builder.c (931 lines). The C builds two artifacts:
//
//	mkv_build_init_segment      (mkv_builder.c:483) — EBML header + Segment +
//	                                Info + Tracks for one track
//	mkv_builder_frame_writer_*  (mkv_builder.c:537) — one Cluster with the
//	                                Cluster timecode + one SimpleBlock per frame
//
// The writer is reached with VP8/VP9/AV1/Vorbis/Opus tracks only (the DASH
// WebM request descriptors), one track per representation — TrackNumber is
// therefore always 1, lacing is never used and BlockGroup is never emitted.
//
// DELIBERATE DEVIATIONS from the C (each measured, see webm.go):
//
//	D-W1 the init Segment uses the UNKNOWN-size encoding (0x01 0xFF...).
//	     The C writes a known 8-byte size (ebml_master_update_size). A
//	     known-size Segment ends before the media Clusters, and ffmpeg's
//	     matroska demuxer then spawns a ghost second stream and fails the
//	     decode (rc=183 "Cannot determine format of input 0:1"; measured
//	     2026-10-20). With unknown size the same bytes decode rc=0.
//	D-W2 no DefaultDuration / SeekPreRoll / name / language elements. The
//	     task brief suggested DefaultDuration for video, but the C's
//	     mkv_write_track (mkv_builder.c:353-411) writes none of these —
//	     verified by reading the function — so neither do we.
//	D-W3 no CodecPrivate on video TrackEntries (V_VP8/V_VP9/V_AV1). The
//	     reference's video init carries none (its init request parses
//	     BASIC_METADATA_ONLY, and audio alone forces EXTRA_DATA), measured
//	     empty on :8001; Matroska defines no CodecPrivate for these codecs.
//	D-W4 an Opus TrackEntry always carries a valid 19-byte OpusHead
//	     (RFC 7845) as CodecPrivate. The C writes the track's extra_data
//	     verbatim, which is correct for MP4 sources (the MP4 reader converts
//	     dOps to OpusHead) but is the 11-byte dOps synth blob for MKV
//	     sources (mkv_format.c:986-989, unconditional override), and ffmpeg
//	     rejects that with "Invalid extradata size: 11" (rc=183, measured
//	     2026-10-20 on :8002). When the served extra data is not a valid
//	     OpusHead it is therefore rebuilt from the track's honest fields
//	     (channels, sample rate, CodecDelay as pre-skip); for the corpus
//	     file this reproduces the source bytes exactly.
package webm
