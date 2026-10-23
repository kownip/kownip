// B6 T8 (docs/plans/b6-transcoding.md D7): ffmpeg maps streams by absolute
// container position, so every track vod reports must carry the ContainerIndex
// ffprobe calls the stream's index. This test reads every media fixture in the
// corpus (ISO BMFF, including the QuickTime .mov, and Matroska) through the
// serving parse path, so both readers are covered, and checks position and
// codec type against ffprobe. A fixture where vod drops tracks is covered too:
// bunny_qt.mov carries a timecode ("data") track between its video and audio,
// so the audio track must keep position 2 even though vod reports only two
// tracks. avc_aac_meta.mkv adds attachments after the tracks, which ffprobe
// counts as streams but which must not shift the track positions.

package httpx

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
)

// ffprobeStream is the subset of one ffprobe stream the test compares.
type ffprobeStream struct {
	Index     int    `json:"index"`
	CodecType string `json:"codec_type"`
}

func ffprobeStreams(t *testing.T, ffprobe, path string) map[int]ffprobeStream {
	t.Helper()
	out, err := exec.Command(ffprobe, "-v", "error",
		"-show_entries", "stream=index,codec_type", "-of", "json", path).Output()
	if err != nil {
		t.Fatalf("ffprobe %s: %v", filepath.Base(path), err)
	}
	var parsed struct {
		Streams []ffprobeStream `json:"streams"`
	}
	if err := json.Unmarshal(out, &parsed); err != nil {
		t.Fatalf("ffprobe %s: decode: %v", filepath.Base(path), err)
	}
	streams := make(map[int]ffprobeStream, len(parsed.Streams))
	for _, s := range parsed.Streams {
		streams[s.Index] = s
	}
	return streams
}

// containerCodecType is ffprobe's codec_type for a vod media type.
func containerCodecType(typ media.MediaType) string {
	switch typ {
	case media.MediaTypeVideo:
		return "video"
	case media.MediaTypeAudio:
		return "audio"
	case media.MediaTypeSubtitle:
		return "subtitle"
	}
	return ""
}

func TestContainerIndexMatchesFFprobe(t *testing.T) {
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not installed")
	}
	corpus, err := filepath.Abs("../../tests/corpus/files")
	if err != nil {
		t.Fatal(err)
	}
	entries, err := os.ReadDir(corpus)
	if err != nil {
		if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
			t.Skipf("test corpus not built (%v); run: make -C tests corpus", err)
		}
		t.Fatalf("test corpus missing (%v); run: make -C tests corpus, or set VOD_ALLOW_NO_CORPUS=1 to skip", err)
	}
	var names []string
	for _, ent := range entries {
		if ent.IsDir() {
			continue
		}
		switch strings.ToLower(filepath.Ext(ent.Name())) {
		case ".mp4", ".mkv", ".mov":
			names = append(names, ent.Name())
		}
	}
	sort.Strings(names)
	if len(names) == 0 {
		t.Fatal("corpus has no mp4 or mkv fixtures")
	}

	engine, err := NewEngine(source.DirSource{Root: corpus}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	defer engine.Close()

	for _, name := range names {
		name := name
		t.Run(name, func(t *testing.T) {
			asset, release, err := engine.loadAssetLease(context.Background(), name)
			if err != nil {
				t.Fatalf("cold load: %v", err)
			}
			defer release()
			if len(asset.Tracks) == 0 {
				t.Fatal("vod reported no tracks")
			}
			streams := ffprobeStreams(t, ffprobe, filepath.Join(corpus, name))

			seen := make(map[int]bool, len(asset.Tracks))
			for i := range asset.Tracks {
				tr := &asset.Tracks[i]
				idx := tr.ContainerIndex
				if seen[idx] {
					t.Errorf("track %d: ContainerIndex %d repeats an earlier track", i, idx)
				}
				seen[idx] = true
				if i > 0 && idx <= asset.Tracks[i-1].ContainerIndex {
					t.Errorf("track %d: ContainerIndex %d does not follow %d; the readers emit container order",
						i, idx, asset.Tracks[i-1].ContainerIndex)
				}
				stream, ok := streams[idx]
				if !ok {
					t.Errorf("track %d (type %d, Index %d): ContainerIndex %d has no ffprobe stream",
						i, tr.MediaInfo.MediaType, tr.Index, idx)
					continue
				}
				want := containerCodecType(tr.MediaInfo.MediaType)
				if want == "" {
					t.Fatalf("track %d: no ffprobe codec_type for vod media type %d", i, tr.MediaInfo.MediaType)
				}
				if stream.CodecType != want {
					t.Errorf("track %d: ContainerIndex %d is %q in ffprobe, vod reports %q",
						i, idx, stream.CodecType, want)
				}
			}
			if len(asset.Tracks) != len(streams) {
				// Not a failure: vod drops tracks ffmpeg counts. Log it so
				// the skipped-position case is visible in the test output.
				t.Logf("%d of %d ffprobe streams reported; dropped positions still counted",
					len(asset.Tracks), len(streams))
			}
		})
	}
}
