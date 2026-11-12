// Real-ffmpeg checks of the audio-only transcode across source audio codecs
// (backlog B7 follow-up, gap (i) and (ii)): each codec is encoded by ffmpeg into
// an H.264 MKV, served with an AAC rendition, and the rendition is probed,
// decoded and checked for continuity. MKV is used because the triggering files
// are MKV and handleAudioTranscodeMaster has an MKV branch.
package server

import (
	"fmt"
	"math"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
)

const codecSourceSeconds = 10

type audioSource struct {
	name     string   // subtest and file name
	encoder  string   // ffmpeg encoder that writes it
	args     []string // extra encoder arguments
	channels int
	want     string // codec_name ffprobe reports for the source
	// gap is set when vod's MKV parser does not recognise the codec (see
	// internal/mkv codec table), so the track never reaches the engine and the
	// request for it is a 404. It pins that known gap (backlog B7 follow-up);
	// when the parser learns the codec, this case fails and moves to the
	// working path by clearing gap.
	gap bool
}

var audioSources = []audioSource{
	{"ac3", "ac3", []string{"-b:a", "384k"}, 6, "ac3", false},
	{"eac3", "eac3", []string{"-b:a", "448k"}, 6, "eac3", false},
	{"dts", "dca", []string{"-strict", "-2", "-b:a", "768k"}, 6, "dts", false},
	{"truehd", "truehd", []string{"-strict", "-2"}, 6, "truehd", true},
	{"flac", "flac", nil, 2, "flac", false},
	{"opus", "libopus", []string{"-b:a", "128k"}, 2, "opus", false},
	{"vorbis", "vorbis", []string{"-strict", "-2", "-b:a", "128k"}, 2, "vorbis", false},
	{"mp3", "libmp3lame", []string{"-b:a", "192k"}, 2, "mp3", false},
	{"pcm_s16le", "pcm_s16le", nil, 2, "pcm_s16le", true},
	{"pcm_s24le", "pcm_s24le", nil, 2, "pcm_s24le", true},
}

// makeAudioSource writes an H.264 + audio MKV and returns its file name in dir.
// It skips the test when this ffmpeg lacks an encoder.
func makeAudioSource(t *testing.T, ffmpeg, dir string, s audioSource) string {
	t.Helper()
	out, err := exec.Command(ffmpeg, "-hide_banner", "-encoders").Output()
	if err != nil {
		t.Fatal(err)
	}
	for _, enc := range []string{"libx264", s.encoder} {
		if !strings.Contains(string(out), " "+enc+" ") {
			t.Skipf("ffmpeg has no %s encoder", enc)
		}
	}
	name := "avc_" + s.name + ".mkv"
	args := []string{"-hide_banner", "-loglevel", "error", "-y",
		"-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25",
		"-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
		"-t", strconv.Itoa(codecSourceSeconds), "-map", "0:v", "-map", "1:a",
		"-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
		"-g", "25", "-keyint_min", "25", "-sc_threshold", "0",
		"-c:a", s.encoder, "-ac", strconv.Itoa(s.channels)}
	args = append(append(args, s.args...), filepath.Join(dir, name))
	if out, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
		t.Fatalf("make %s source: %v\n%s", s.name, err, out)
	}
	return name
}

// TestAudioTranscodeSourceCodecs converts each source codec to AAC with the
// video left as a remux, and checks what a client that excludes that codec
// receives: an AAC rendition that decodes cleanly, whose channels follow the
// source, joined without a gap, next to the untouched video.
func TestAudioTranscodeSourceCodecs(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe must ship with ffmpeg: %v", err)
	}
	for _, s := range audioSources {
		t.Run(s.name, func(t *testing.T) {
			root := t.TempDir()
			name := makeAudioSource(t, ffmpeg, root, s)
			srcPath := filepath.Join(root, name)
			if c, n := probeAudio(t, ffprobe, srcPath); c != s.want || n != s.channels {
				t.Fatalf("source audio = %s/%d, want %s/%d", c, n, s.want, s.channels)
			}
			rig := newRealTranscodeRig(t, root, ffmpeg)
			work := t.TempDir()

			kbps := map[int]int{6: 384, 2: 128}[s.channels]
			token := "v1-a1-qaac" + strconv.Itoa(s.channels) + "r" + strconv.Itoa(kbps)
			if s.gap {
				rec := rig.serve("GET", "/hlsfmp4/"+name+"/master-"+token+".m3u8", "")
				if rec.Code != 404 || !strings.Contains(rec.Body.String(), "selected audio stream does not exist") {
					t.Fatalf("known gap changed: status %d: %s (if %s is now served, clear its gap flag)", rec.Code, rec.Body.String(), s.name)
				}
				return
			}
			master := string(rig.get(t, name, "master-"+token+".m3u8"))
			for _, want := range []string{"#EXT-X-MEDIA:TYPE=AUDIO", "mp4a.40.2", "avc1"} {
				if !strings.Contains(master, want) {
					t.Errorf("master missing %q:\n%s", want, master)
				}
			}
			for _, bad := range []string{"ec-3", "ac-3", "dtsc", "mlpa", "fLaC", "opus", "mp4a.6"} {
				if strings.Contains(master, bad) {
					t.Errorf("master still advertises %q:\n%s", bad, master)
				}
			}
			audioURI, videoURI := masterURIs(t, master)

			initURI, segs := playlistURIs(t, string(rig.get(t, name, audioURI)))
			if len(segs) != 3 {
				t.Fatalf("audio rendition has %d segments, want 3 (4+4+2 s)", len(segs))
			}
			init := rig.get(t, name, initURI)
			parts := [][]byte{init}
			var all [][]byte
			for _, u := range segs {
				seg := rig.get(t, name, u)
				all = append(all, seg)
				parts = append(parts, seg)
			}
			whole := writeFile(t, work, "audio.mp4", parts...)
			if c, n := probeAudio(t, ffprobe, whole); c != "aac" || n != s.channels {
				t.Errorf("served audio = %s/%d, want aac/%d", c, n, s.channels)
			}
			if out, err := exec.Command(ffmpeg, "-v", "error", "-i", whole, "-f", "null", "-").CombinedOutput(); err != nil || len(out) > 0 {
				t.Errorf("decoding the converted audio: %v\n%s", err, out)
			}
			checkAudioContinuity(t, ffprobe, work, init, all, 0)

			vInit, vSegs := playlistURIs(t, string(rig.get(t, name, videoURI)))
			vFile := writeFile(t, work, "video.mp4", rig.get(t, name, vInit), rig.get(t, name, vSegs[0]))
			streams := ffprobeTranscode(t, ffprobe, vFile)
			if len(streams) != 1 || streams[0].CodecName != "h264" {
				t.Fatalf("video variant streams = %+v, want one h264 stream", streams)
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

// eac3FrameSeconds is one E-AC-3 frame at 48 kHz (1536 samples), the join
// tolerance for an E-AC-3 rendition (AAC's is a frame of 1024).
const eac3FrameSeconds = 1536.0 / 48000.0

// TestAudioTranscodeToEAC3 is the real-ffmpeg check of the eac3 output codec
// (backlog B7 follow-up, gap (iii)): a DTS 5.1 MKV, for a client that plays
// E-AC-3 but not DTS, is served with an E-AC-3 rendition that probes, decodes
// and joins within one E-AC-3 frame, and the master advertises ec-3 only.
func TestAudioTranscodeToEAC3(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe must ship with ffmpeg: %v", err)
	}
	root := t.TempDir()
	name := makeAudioSource(t, ffmpeg, root, audioSources[2]) // dts 5.1
	rig := newRealTranscodeRig(t, root, ffmpeg)
	work := t.TempDir()

	master := string(rig.get(t, name, "master-v1-a1-qaec6r640.m3u8"))
	for _, want := range []string{"#EXT-X-MEDIA:TYPE=AUDIO", "ec-3", "avc1"} {
		if !strings.Contains(master, want) {
			t.Errorf("master missing %q:\n%s", want, master)
		}
	}
	for _, bad := range []string{"dtsc", "mp4a.40.2"} {
		if strings.Contains(master, bad) {
			t.Errorf("master advertises %q:\n%s", bad, master)
		}
	}
	audioURI, _ := masterURIs(t, master)
	initURI, segs := playlistURIs(t, string(rig.get(t, name, audioURI)))
	if len(segs) != 3 {
		t.Fatalf("audio rendition has %d segments, want 3", len(segs))
	}
	init := rig.get(t, name, initURI)
	parts := [][]byte{init}
	var all [][]byte
	for _, u := range segs {
		seg := rig.get(t, name, u)
		all = append(all, seg)
		parts = append(parts, seg)
	}
	whole := writeFile(t, work, "audio.mp4", parts...)
	if c, n := probeAudio(t, ffprobe, whole); c != "eac3" || n != 6 {
		t.Errorf("served audio = %s/%d, want eac3/6", c, n)
	}
	if out, err := exec.Command(ffmpeg, "-v", "error", "-i", whole, "-f", "null", "-").CombinedOutput(); err != nil || len(out) > 0 {
		t.Errorf("decoding the converted audio: %v\n%s", err, out)
	}
	prevEnd := math.NaN()
	for i, seg := range all {
		pk := probePackets(t, ffprobe, writeFile(t, work, fmt.Sprintf("e%d.mp4", i), init, seg), "a:0")
		if len(pk) == 0 {
			t.Fatalf("segment %d has no audio packets", i)
		}
		if want := float64(i) * eac3SegmentSeconds; math.Abs(pk[0].PTS-want) > 2*eac3FrameSeconds {
			t.Errorf("segment %d starts at %.4f s, want %.4f within two E-AC-3 frames", i, pk[0].PTS, want)
		}
		if !math.IsNaN(prevEnd) && math.Abs(pk[0].PTS-prevEnd) > eac3FrameSeconds+0.001 {
			t.Errorf("gap before segment %d: %+.4f s, want within one E-AC-3 frame", i, pk[0].PTS-prevEnd)
		}
		last := pk[len(pk)-1]
		prevEnd = last.PTS + last.Dur
	}
}
