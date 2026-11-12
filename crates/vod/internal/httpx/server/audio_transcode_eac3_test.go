// Real-ffmpeg checks of the audio-only transcode on an E-AC-3 source (backlog
// B7, E-AC-3 client-compatibility follow-up): HEVC video with E-AC-3 5.1 audio
// is served as the remuxed video plus an AAC rendition, for a client that
// excludes E-AC-3. The source is generated here with ffmpeg's own E-AC-3
// encoder, so no corpus file or golden changes.
package server

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

const (
	eac3SourceSeconds = 14
	// The rig's segment grid is 4 s, so 14 s is four audio segments: 4, 4, 4, 2.
	eac3SegmentSeconds = 4.0
	// One AAC frame at 48 kHz. Joins between segments may be off by this much
	// (B7 gate f).
	aacFrameSeconds = 1024.0 / 48000.0
)

// makeEAC3Source writes an HEVC + E-AC-3 5.1 MP4 (hvc1) into dir and returns
// its path. A keyframe every second keeps the video segmenting the same as the
// corpus files. The test is skipped when this ffmpeg lacks the encoders.
func makeEAC3Source(t *testing.T, ffmpeg, dir, name string) string {
	t.Helper()
	out, err := exec.Command(ffmpeg, "-hide_banner", "-encoders").Output()
	if err != nil {
		t.Fatal(err)
	}
	for _, enc := range []string{"libx265", "eac3"} {
		if !strings.Contains(string(out), " "+enc+" ") {
			t.Skipf("ffmpeg has no %s encoder", enc)
		}
	}
	path := filepath.Join(dir, name)
	cmd := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
		"-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25",
		"-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
		"-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000",
		"-filter_complex", "[1:a][2:a]amerge=inputs=2,pan=5.1|FL=c0|FR=c1|FC=c0|LFE=c1|BL=c0|BR=c1[a]",
		"-t", strconv.Itoa(eac3SourceSeconds), "-map", "0:v", "-map", "[a]",
		"-c:v", "libx265", "-preset", "ultrafast", "-tag:v", "hvc1", "-pix_fmt", "yuv420p",
		"-x265-params", "log-level=none:keyint=25:min-keyint=25:scenecut=0",
		"-c:a", "eac3", "-b:a", "448k", "-ac", "6", path)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("make E-AC-3 source: %v\n%s", err, out)
	}
	return path
}

type eac3Packet struct {
	Size int
	PTS  float64
	Dur  float64
}

// probePackets returns the packets of the first stream of a type in a file.
func probePackets(t *testing.T, ffprobe, path, selector string) []eac3Packet {
	t.Helper()
	out, err := exec.Command(ffprobe, "-v", "error", "-select_streams", selector,
		"-show_entries", "packet=size,pts_time,duration_time", "-of", "json", path).Output()
	if err != nil {
		t.Fatalf("ffprobe packets %s: %v", filepath.Base(path), err)
	}
	var parsed struct {
		Packets []struct {
			Size string `json:"size"`
			PTS  string `json:"pts_time"`
			Dur  string `json:"duration_time"`
		} `json:"packets"`
	}
	if err := json.Unmarshal(out, &parsed); err != nil {
		t.Fatal(err)
	}
	var pk []eac3Packet
	for _, p := range parsed.Packets {
		size, _ := strconv.Atoi(p.Size)
		pts, _ := strconv.ParseFloat(p.PTS, 64)
		dur, _ := strconv.ParseFloat(p.Dur, 64)
		pk = append(pk, eac3Packet{Size: size, PTS: pts, Dur: dur})
	}
	return pk
}

// probeAudio returns codec name and channel count of the first audio stream.
func probeAudio(t *testing.T, ffprobe, path string) (codec string, channels int) {
	t.Helper()
	out, err := exec.Command(ffprobe, "-v", "error", "-select_streams", "a:0",
		"-show_entries", "stream=codec_name,channels", "-of", "csv=p=0", path).Output()
	if err != nil {
		t.Fatalf("ffprobe audio %s: %v", filepath.Base(path), err)
	}
	f := strings.Split(strings.TrimSpace(string(out)), ",")
	if len(f) < 2 {
		t.Fatalf("ffprobe audio %s: output %q", filepath.Base(path), out)
	}
	channels, _ = strconv.Atoi(f[1])
	return f[0], channels
}

// playlistURIs returns the init URI and the ordered segment URIs of a media
// playlist.
func playlistURIs(t *testing.T, playlist string) (initURI string, segs []string) {
	t.Helper()
	for _, l := range strings.Split(playlist, "\n") {
		l = strings.TrimSpace(l)
		if strings.HasPrefix(l, "#EXT-X-MAP:URI=\"") {
			initURI = strings.TrimSuffix(strings.TrimPrefix(l, "#EXT-X-MAP:URI=\""), "\"")
		} else if l != "" && !strings.HasPrefix(l, "#") {
			segs = append(segs, l)
		}
	}
	if initURI == "" || len(segs) == 0 {
		t.Fatalf("playlist lacks init or segments:\n%s", playlist)
	}
	return initURI, segs
}

func (r *transcodeRig) get(t *testing.T, src, uri string) []byte {
	t.Helper()
	rec := r.serve("GET", "/hlsfmp4/"+src+"/"+uri, "")
	if rec.Code != 200 {
		t.Fatalf("GET %s: status %d: %s", uri, rec.Code, rec.Body.String())
	}
	return rec.Body.Bytes()
}

// masterURIs returns the audio rendition URI and the video variant URI.
func masterURIs(t *testing.T, master string) (audio, video string) {
	t.Helper()
	lines := strings.Split(master, "\n")
	for i, l := range lines {
		if strings.HasPrefix(l, "#EXT-X-MEDIA:TYPE=AUDIO") {
			j := strings.Index(l, `URI="`)
			audio = l[j+5:]
			audio = audio[:strings.IndexByte(audio, '"')]
		}
		if strings.HasPrefix(l, "#EXT-X-STREAM-INF:") && i+1 < len(lines) {
			video = strings.TrimSpace(lines[i+1])
		}
	}
	if audio == "" || video == "" {
		t.Fatalf("master lacks an audio rendition or a video variant:\n%s", master)
	}
	return audio, video
}

func writeFile(t *testing.T, dir, name string, data ...[]byte) string {
	t.Helper()
	p := filepath.Join(dir, name)
	if err := os.WriteFile(p, bytes.Join(data, nil), 0o644); err != nil {
		t.Fatal(err)
	}
	return p
}

// TestAudioTranscodeEAC3 is the end-to-end gate for an E-AC-3 5.1 source: the
// master lists the remuxed HEVC video and an AAC rendition (no E-AC-3), the
// served segments probe and decode, the video packets are the source's own, and
// the channel count follows the request.
func TestAudioTranscodeEAC3(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe must ship with ffmpeg: %v", err)
	}
	root := t.TempDir()
	srcPath := makeEAC3Source(t, ffmpeg, root, "hevc_eac3.mp4")
	rig := newRealTranscodeRig(t, root, ffmpeg)
	work := t.TempDir()

	if c, n := probeAudio(t, ffprobe, srcPath); c != "eac3" || n != 6 {
		t.Fatalf("source audio = %s/%d, want eac3/6", c, n)
	}

	for _, tc := range []struct {
		token    string
		channels int
	}{
		{"v1-a1-qaac6r384", 6},
		{"v1-a1-qaac2r128", 2},
		{"v1-a1-qaac1r64", 1},
	} {
		t.Run(tc.token, func(t *testing.T) {
			master := string(rig.get(t, "hevc_eac3.mp4", "master-"+tc.token+".m3u8"))
			for _, want := range []string{"#EXT-X-MEDIA:TYPE=AUDIO", "mp4a.40.2", "hvc1"} {
				if !strings.Contains(master, want) {
					t.Errorf("master missing %q:\n%s", want, master)
				}
			}
			for _, bad := range []string{"ec-3", "eac3", "ac-3"} {
				if strings.Contains(master, bad) {
					t.Errorf("master still advertises %q, which the client excludes:\n%s", bad, master)
				}
			}
			audioURI, videoURI := masterURIs(t, master)

			// Audio rendition: every segment, in order, from one run at 0.
			initURI, segs := playlistURIs(t, string(rig.get(t, "hevc_eac3.mp4", audioURI)))
			if len(segs) != 4 {
				t.Fatalf("audio rendition has %d segments, want 4", len(segs))
			}
			init := rig.get(t, "hevc_eac3.mp4", initURI)
			var all [][]byte
			var parts [][]byte
			parts = append(parts, init)
			for i, s := range segs {
				seg := rig.get(t, "hevc_eac3.mp4", s)
				all = append(all, seg)
				parts = append(parts, seg)
				if i == 0 {
					writeFile(t, work, "first.mp4", init, seg)
				}
			}
			whole := writeFile(t, work, "audio-"+tc.token+".mp4", parts...)
			if c, n := probeAudio(t, ffprobe, whole); c != "aac" || n != tc.channels {
				t.Errorf("served audio = %s/%d, want aac/%d", c, n, tc.channels)
			}
			// The whole rendition decodes without error.
			if out, err := exec.Command(ffmpeg, "-v", "error", "-i", whole, "-f", "null", "-").CombinedOutput(); err != nil || len(out) > 0 {
				t.Errorf("decoding the converted audio: %v\n%s", err, out)
			}
			// Continuity: segment k+1 starts where segment k ended, to one AAC frame.
			checkAudioContinuity(t, ffprobe, work, init, all, 0)

			// Video: the variant is the remux. Its first segment's packets are the
			// source's own (same sizes, same count), so it was not re-encoded.
			vInit, vSegs := playlistURIs(t, string(rig.get(t, "hevc_eac3.mp4", videoURI)))
			vInitB := rig.get(t, "hevc_eac3.mp4", vInit)
			vSegB := rig.get(t, "hevc_eac3.mp4", vSegs[0])
			vFile := writeFile(t, work, "video-"+tc.token+".mp4", vInitB, vSegB)
			streams := ffprobeTranscode(t, ffprobe, vFile)
			if len(streams) != 1 || streams[0].CodecName != "hevc" || streams[0].Width != 320 || streams[0].Height != 180 {
				t.Fatalf("video variant streams = %+v, want one 320x180 hevc stream", streams)
			}
			got := probePackets(t, ffprobe, vFile, "v:0")
			srcPk := probePackets(t, ffprobe, srcPath, "v:0")
			if len(got) == 0 || len(got) > len(srcPk) {
				t.Fatalf("video segment has %d packets, source %d", len(got), len(srcPk))
			}
			for i := range got {
				if got[i].Size != srcPk[i].Size {
					t.Fatalf("video packet %d: %d bytes, source %d: the video was re-encoded", i, got[i].Size, srcPk[i].Size)
				}
			}
		})
	}
}

// checkAudioContinuity probes init+segment for each segment and requires the
// boundaries to line up within one AAC frame. firstIndex is the index of segs[0]
// on the grid, so its expected start is firstIndex*segment seconds.
func checkAudioContinuity(t *testing.T, ffprobe, dir string, init []byte, segs [][]byte, firstIndex int) {
	t.Helper()
	prevEnd := math.NaN()
	for i, seg := range segs {
		pk := probePackets(t, ffprobe, writeFile(t, dir, fmt.Sprintf("c%d.mp4", i), init, seg), "a:0")
		if len(pk) == 0 {
			t.Fatalf("segment %d has no audio packets", firstIndex+i)
		}
		start := pk[0].PTS
		last := pk[len(pk)-1]
		if want := float64(firstIndex+i) * eac3SegmentSeconds; math.Abs(start-want) > 2*aacFrameSeconds {
			t.Errorf("segment %d starts at %.4f s, want %.4f within two AAC frames", firstIndex+i, start, want)
		}
		if !math.IsNaN(prevEnd) {
			if gap := start - prevEnd; math.Abs(gap) > aacFrameSeconds+0.001 {
				t.Errorf("gap between segment %d and %d: %+.4f s, want within one AAC frame (%.4f)", firstIndex+i-1, firstIndex+i, gap, aacFrameSeconds)
			}
		}
		prevEnd = last.PTS + last.Dur
	}
}

// TestAudioTranscodeEAC3SeekRestart: a viewer who seeks to segment 2 gets a run
// that starts there (backlog B7 gate b/f). Its init is byte-identical to the
// init of a run from zero, its first segment starts on the grid, and the
// segments that follow it are continuous.
func TestAudioTranscodeEAC3SeekRestart(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe must ship with ffmpeg: %v", err)
	}
	root := t.TempDir()
	makeEAC3Source(t, ffmpeg, root, "full.mp4")
	// A copy is a different stream (the key carries the file id), so asking for
	// segment 2 of it first makes a run that starts at segment 2.
	data, err := os.ReadFile(filepath.Join(root, "full.mp4"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "seek.mp4"), data, 0o644); err != nil {
		t.Fatal(err)
	}
	rig := newRealTranscodeRig(t, root, ffmpeg)
	work := t.TempDir()
	const tok = "v1-a1-qaac6r384"

	index := func(name string) (string, []string) {
		master := string(rig.get(t, name, "master-"+tok+".m3u8"))
		audioURI, _ := masterURIs(t, master)
		return playlistURIs(t, string(rig.get(t, name, audioURI)))
	}
	fullInitURI, fullSegs := index("full.mp4")
	seekInitURI, seekSegs := index("seek.mp4")

	// Seek first: segment 2, then 3, with no run from 0.
	seg2 := rig.get(t, "seek.mp4", seekSegs[2])
	seg3 := rig.get(t, "seek.mp4", seekSegs[3])
	seekInit := rig.get(t, "seek.mp4", seekInitURI)
	fullInit := rig.get(t, "full.mp4", fullInitURI)
	if !bytes.Equal(seekInit, fullInit) {
		t.Errorf("init of the run restarted at segment 2 (%d bytes) differs from the run from 0 (%d bytes)", len(seekInit), len(fullInit))
	}
	checkAudioContinuity(t, ffprobe, work, seekInit, [][]byte{seg2, seg3}, 2)

	// The seam between the full run's segment 1 and the restart's segment 2.
	seg1 := rig.get(t, "full.mp4", fullSegs[1])
	pk1 := probePackets(t, ffprobe, writeFile(t, work, "s1.mp4", fullInit, seg1), "a:0")
	pk2 := probePackets(t, ffprobe, writeFile(t, work, "s2.mp4", seekInit, seg2), "a:0")
	end1 := pk1[len(pk1)-1].PTS + pk1[len(pk1)-1].Dur
	if gap := pk2[0].PTS - end1; math.Abs(gap) > aacFrameSeconds+0.001 {
		t.Errorf("seam between run-from-0 segment 1 and restart segment 2: %+.4f s, want within one AAC frame", gap)
	}
	if c, n := probeAudio(t, ffprobe, writeFile(t, work, "s3.mp4", seekInit, seg3)); c != "aac" || n != 6 {
		t.Errorf("restart audio = %s/%d, want aac/6", c, n)
	}
}
