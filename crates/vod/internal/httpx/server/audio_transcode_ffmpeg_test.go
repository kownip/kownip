// Real-ffmpeg check of the audio-only transcode (B7): the master lists the
// remux video and the converted audio rendition, and the served audio init and
// segments are what the spec asked for.
package server

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func TestAudioTranscodeServesConvertedRendition(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Fatalf("ffprobe must ship with ffmpeg: %v", err)
	}
	rig := newRealTranscodeRig(t, transcodeCorpus(t), ffmpeg)
	const src = "avc_ac3.mp4"
	const tok = "v1-a1-qaac2r128"

	rec := rig.serve("GET", fmt.Sprintf("/hlsfmp4/%s/master-%s.m3u8", src, tok), "")
	if rec.Code != 200 {
		t.Fatalf("master status %d: %s", rec.Code, rec.Body.String())
	}
	master := rec.Body.String()
	for _, want := range []string{"#EXT-X-MEDIA:TYPE=AUDIO", "mp4a.40.2", "-qaac2r128"} {
		if !strings.Contains(master, want) {
			t.Errorf("master missing %q:\n%s", want, master)
		}
	}
	if strings.Contains(master, "ac-3") {
		t.Errorf("master still advertises the source audio:\n%s", master)
	}

	var audioIndex string
	for _, l := range strings.Split(master, "\n") {
		if strings.HasPrefix(l, "#EXT-X-MEDIA:TYPE=AUDIO") {
			i := strings.Index(l, `URI="`)
			audioIndex = l[i+5:]
			audioIndex = audioIndex[:strings.IndexByte(audioIndex, '"')]
		}
	}
	if audioIndex == "" {
		t.Fatalf("no audio rendition URI in master:\n%s", master)
	}
	rec = rig.serve("GET", "/hlsfmp4/"+src+"/"+audioIndex, "")
	if rec.Code != 200 {
		t.Fatalf("audio index status %d: %s", rec.Code, rec.Body.String())
	}
	playlist := rec.Body.String()
	var initURI, segURI string
	for _, l := range strings.Split(playlist, "\n") {
		if strings.HasPrefix(l, "#EXT-X-MAP:URI=\"") {
			initURI = strings.TrimSuffix(strings.TrimPrefix(l, "#EXT-X-MAP:URI=\""), "\"")
		}
		if segURI == "" && strings.HasSuffix(l, ".m4s") {
			segURI = l
		}
	}
	if initURI == "" || segURI == "" {
		t.Fatalf("audio playlist lacks init or segment:\n%s", playlist)
	}

	dir := t.TempDir()
	for _, uri := range []string{initURI, segURI} {
		rec = rig.serve("GET", "/hlsfmp4/"+src+"/"+uri, "")
		if rec.Code != 200 {
			t.Fatalf("%s status %d: %s", uri, rec.Code, rec.Body.String())
		}
		if err := os.WriteFile(filepath.Join(dir, strings.SplitN(uri, "-", 2)[0]), rec.Body.Bytes(), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	// Init plus segment concatenate into one playable fMP4.
	whole := filepath.Join(dir, "whole.mp4")
	initB, _ := os.ReadFile(filepath.Join(dir, "init"))
	segB, _ := os.ReadFile(filepath.Join(dir, "seg"))
	if err := os.WriteFile(whole, append(initB, segB...), 0o644); err != nil {
		t.Fatal(err)
	}
	streams := ffprobeTranscode(t, ffprobe, whole)
	if len(streams) != 1 || streams[0].CodecType != "audio" || streams[0].CodecName != "aac" {
		t.Fatalf("served audio streams = %+v, want one aac audio stream", streams)
	}
}
