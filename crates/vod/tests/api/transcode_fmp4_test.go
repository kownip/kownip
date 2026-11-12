package vod_test

// B6/T10 end-to-end gate for the HLS fMP4 transcode path (docs/backlog.md
// B6c): TG7 timestamps and splice, TG9 init stability, TG10(a,b) init cache
// across restarts and TG11 routes/capabilities. Every test name contains
// "Transcode" so `go test -run Transcode` selects this file together with the
// MPEG-TS gate in transcode_test.go, whose helpers (tcRig, tcNewRig, tcToken,
// tcCorpus, tcSegmentFrame, tcPSNR, ...) are reused here.
//
// The box fields the gate needs (tfdt, trun cts, sample flags, the edit list)
// have no ffprobe equivalent, so this file reads them itself. The reader was
// measured against /tmp/t10/fm.py, the reference for B6c's measured facts:
// init.mp4 is byte-identical for every run start K, tfdt is absolute, the
// first video sample has cts 0 and is the only sync sample, and an init has no
// elst when -hls_segment_options movflags=+frag_discont+negative_cts_offsets
// is used.

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"math"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod"

	_ "github.com/lib/pq"
	_ "modernc.org/sqlite"
)

const (
	// fmRealFixture is TG7's second source: 60 s, 1920x1080, 24000/1001 fps.
	fmRealFixture = "real_world_1min.mkv"
	// fmRealMaxHeight is the output cap for that source (a real downscale).
	fmRealMaxHeight = 720
	// fmRealFramePeriod is one frame of a 24000/1001 stream in seconds. The
	// 4 s grid is not on a frame boundary, so a video timestamp can be off by
	// one frame and still be the right frame (measured 29.7 ms in plan §3.3).
	fmRealFramePeriod = 41.71 / 1000
	// fmInitTable is the table vod owns for the pinned init segment.
	fmInitTable = "vod_transcode_init"
	// fmInitMinBytes and fmInitMaxBytes bound one stored init row: the 360p
	// fixture measures 1346 bytes, the 720p one 1446.
	fmInitMinBytes, fmInitMaxBytes = 1000, 4000
)

// fmPath is one request path under the forced-fMP4 HLS location.
func fmPath(id, name string) string { return "/hlsfmp4/" + id + "/" + name }

// fmIndexURL is the media playlist of a transcoded stream: the URL the tests
// start from when they have no master to parse.
func fmIndexURL(id, token string) string {
	return fmPath(id, "index-v1-a1-"+token+".m3u8")
}

// fmPlaylist is the media playlist of a transcoded fMP4 stream: the init name
// from #EXT-X-MAP and the segment names in wire order (index 0 is segment 1).
// Tests use it instead of hard-coding names, because the playlist is what a
// player actually requests.
type fmPlaylist struct {
	initName string
	segments []string
}

// fmFetchPlaylist parses the index playlist of a transcoded stream.
func fmFetchPlaylist(t *testing.T, r *tcRig, id, token string) fmPlaylist {
	t.Helper()
	return fmParsePlaylist(t, string(r.mustFetch(t, fmIndexURL(id, token))))
}

// fmParsePlaylist reads the two facts the gate needs from an index playlist:
// the MAP URI and the segment lines.
func fmParsePlaylist(t *testing.T, body string) fmPlaylist {
	t.Helper()
	var pl fmPlaylist
	for _, line := range strings.Split(body, "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		if strings.HasPrefix(line, "#EXT-X-MAP:") {
			const marker = `URI="`
			i := strings.Index(line, marker)
			if i < 0 {
				t.Fatalf("EXT-X-MAP without a URI attribute:\n%s", body)
			}
			rest := line[i+len(marker):]
			j := strings.IndexByte(rest, '"')
			if j < 0 {
				t.Fatalf("EXT-X-MAP URI is not quoted:\n%s", body)
			}
			pl.initName = rest[:j]
			continue
		}
		if strings.HasPrefix(line, "#") {
			continue
		}
		pl.segments = append(pl.segments, line)
	}
	if pl.initName == "" {
		t.Fatalf("media playlist has no #EXT-X-MAP line:\n%s", body)
	}
	if len(pl.segments) == 0 {
		t.Fatalf("media playlist lists no segments:\n%s", body)
	}
	return pl
}

func fmInitPath(t *testing.T, pl fmPlaylist, id string) string {
	t.Helper()
	return fmPath(id, pl.initName)
}

// fmSegPath is the request path of zero-based segment k.
func fmSegPath(t *testing.T, pl fmPlaylist, id string, k int) string {
	t.Helper()
	if k < 0 || k >= len(pl.segments) {
		t.Fatalf("segment %d is outside the playlist's %d segments", k, len(pl.segments))
	}
	return fmPath(id, pl.segments[k])
}

// fmFetchHeaders is tcRig.fetch with the response header, for the route gate's
// Content-Type and CORS assertions. It goes through the real server like
// tcRig.fetch, so the request context is cancelled and no metadata lease leaks.
func fmFetchHeaders(t *testing.T, r *tcRig, path string) (int, []byte, http.Header) {
	t.Helper()
	req, err := http.NewRequestWithContext(context.Background(), http.MethodGet, r.srv.URL+path, nil)
	if err != nil {
		t.Fatalf("build GET %s: %v", path, err)
	}
	resp, err := r.client.Do(req)
	if err != nil {
		t.Fatalf("GET %s: %v", path, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("read %s: %v", path, err)
	}
	return resp.StatusCode, body, resp.Header
}

// fmMasterVariant returns the first variant line of a master playlist.
func fmMasterVariant(t *testing.T, body string) string {
	t.Helper()
	for _, line := range strings.Split(body, "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		return line
	}
	t.Fatalf("master playlist has no variant line:\n%s", body)
	return ""
}

// fmConcat writes the concatenation of parts to one temp file. init + segment
// is how a fragment is fed to ffmpeg: the init carries the sample description,
// the segment its moof/mdat.
func fmConcat(t *testing.T, name string, parts ...[]byte) string {
	t.Helper()
	var buf bytes.Buffer
	for _, p := range parts {
		buf.Write(p)
	}
	path := filepath.Join(t.TempDir(), name)
	if err := os.WriteFile(path, buf.Bytes(), 0o600); err != nil {
		t.Fatalf("write %s: %v", name, err)
	}
	return path
}

// fmDecodeClean requires a full decode with exit 0 and empty stderr: ffmpeg
// reports a splice problem (a gap, a bad sample) as a warning, not an exit.
func fmDecodeClean(t *testing.T, ffmpeg, path string) {
	t.Helper()
	cmd := exec.Command(ffmpeg, "-hide_banner", "-loglevel", "error", "-i", path, "-f", "null", "-")
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		t.Fatalf("ffmpeg decode of %s: %v: %s", filepath.Base(path), err, stderr.String())
	}
	if s := stderr.String(); s != "" {
		t.Errorf("ffmpeg wrote %d bytes to stderr decoding %s, want none:\n%s",
			len(s), filepath.Base(path), s)
	}
}

// fmFrameCount is ffprobe's decoded video frame count.
func fmFrameCount(t *testing.T, ffprobe, path string) int {
	t.Helper()
	out := string(tcRun(t, ffprobe, "-v", "error", "-select_streams", "v:0",
		"-count_frames", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0", path))
	n, err := strconv.Atoi(strings.TrimSpace(out))
	if err != nil {
		t.Fatalf("ffprobe frame count %q: %v", strings.TrimSpace(out), err)
	}
	return n
}

// fmBox is one ISO-BMFF box with its header stripped.
type fmBox struct {
	typ  string
	body []byte
}

// fmContainer lists the boxes whose body is itself a box sequence, so the
// reader never mistakes a leaf payload (avcC, elst, ...) for boxes.
var fmContainer = map[string]bool{
	"moov": true, "trak": true, "mdia": true, "minf": true,
	"stbl": true, "edts": true, "mvex": true, "dinf": true,
}

// fmBoxes splits one box sequence. A short box would silently truncate a field
// the gate reads, so a malformed body is fatal rather than an empty result.
func fmBoxes(t *testing.T, where string, b []byte) []fmBox {
	t.Helper()
	var out []fmBox
	for off := 0; off < len(b); {
		if off+8 > len(b) {
			t.Fatalf("%s: %d trailing byte(s), too short for a box header", where, len(b)-off)
		}
		size := uint64(binary.BigEndian.Uint32(b[off:]))
		typ := string(b[off+4 : off+8])
		header := uint64(8)
		switch size {
		case 0:
			size = uint64(len(b) - off)
		case 1:
			if off+16 > len(b) {
				t.Fatalf("%s: box %q has a truncated 64-bit size", where, typ)
			}
			size = binary.BigEndian.Uint64(b[off+8:])
			header = 16
		}
		if size < header || off+int(size) > len(b) {
			t.Fatalf("%s: box %q at %d has size %d, want %d..%d", where, typ, off, size, header, len(b)-off)
		}
		out = append(out, fmBox{typ: typ, body: b[off+int(header) : off+int(size)]})
		off += int(size)
	}
	return out
}

// fmWalk visits every box of the container tree rooted at b.
func fmWalk(t *testing.T, where string, b []byte, visit func(fmBox)) {
	t.Helper()
	for _, box := range fmBoxes(t, where, b) {
		visit(box)
		if fmContainer[box.typ] {
			fmWalk(t, where+"/"+box.typ, box.body, visit)
		}
	}
}

func fmU32(t *testing.T, where string, b []byte, off int) uint32 {
	t.Helper()
	if off < 0 || off+4 > len(b) {
		t.Fatalf("%s: need 4 bytes at %d of %d", where, off, len(b))
	}
	return binary.BigEndian.Uint32(b[off:])
}

func fmU64(t *testing.T, where string, b []byte, off int) uint64 {
	t.Helper()
	if off < 0 || off+8 > len(b) {
		t.Fatalf("%s: need 8 bytes at %d of %d", where, off, len(b))
	}
	return binary.BigEndian.Uint64(b[off:])
}

func fmBytes(t *testing.T, where string, b []byte, off, n int) []byte {
	t.Helper()
	if off < 0 || off+n > len(b) {
		t.Fatalf("%s: need %d bytes at %d of %d", where, n, off, len(b))
	}
	return b[off : off+n]
}

// fmEdit is one elst entry: the segment duration and the media time the track
// starts at. An empty edit (media_time -1) delays the media, which is how plain
// ffmpeg output carries the +K*D+10 s offset.
type fmEdit struct {
	SegDuration uint64
	MediaTime   int64
}

// fmTrackInfo is one trak of an init segment.
type fmTrackInfo struct {
	ID        uint32
	Handler   string // "vide" | "soun"
	Timescale uint32
	HasEdts   bool
	Edits     []fmEdit
}

// fmInitTracks reads track_ID, handler, mdhd timescale and the presence of an
// edit list from an init segment's moov.
func fmInitTracks(t *testing.T, init []byte) map[uint32]fmTrackInfo {
	t.Helper()
	tracks := map[uint32]fmTrackInfo{}
	foundMoov := false
	for _, top := range fmBoxes(t, "init", init) {
		if top.typ != "moov" {
			continue
		}
		foundMoov = true
		for _, child := range fmBoxes(t, "moov", top.body) {
			if child.typ != "trak" {
				continue
			}
			tr := fmTrackInfo{}
			fmWalk(t, "trak", child.body, func(b fmBox) {
				switch b.typ {
				case "tkhd":
					// version/flags, creation and modification time (4 bytes
					// each at version 0, 8 at version 1), then track_ID.
					off := 12
					if fmU32(t, "tkhd", b.body, 0)>>24 == 1 {
						off = 20
					}
					tr.ID = fmU32(t, "tkhd", b.body, off)
				case "mdhd":
					// Same times, then the media timescale.
					off := 12
					if fmU32(t, "mdhd", b.body, 0)>>24 == 1 {
						off = 20
					}
					tr.Timescale = fmU32(t, "mdhd", b.body, off)
				case "hdlr":
					tr.Handler = string(fmBytes(t, "hdlr", b.body, 8, 4))
				case "edts":
					tr.HasEdts = true
				case "elst":
					tr.Edits = fmParseElst(t, b.body)
				}
			})
			if tr.ID == 0 || tr.Timescale == 0 || tr.Handler == "" {
				t.Fatalf("trak does not describe a track: %+v", tr)
			}
			if _, dup := tracks[tr.ID]; dup {
				t.Fatalf("track_ID %d appears twice in the init", tr.ID)
			}
			tracks[tr.ID] = tr
		}
	}
	if !foundMoov {
		t.Fatal("init has no moov box")
	}
	if len(tracks) == 0 {
		t.Fatal("init has no trak boxes")
	}
	return tracks
}

// fmParseElst reads the entries of one elst box.
func fmParseElst(t *testing.T, body []byte) []fmEdit {
	t.Helper()
	ver := fmU32(t, "elst", body, 0) >> 24
	if ver > 1 {
		t.Fatalf("elst version %d is neither 0 nor 1", ver)
	}
	n := fmU32(t, "elst", body, 4)
	q := 8
	edits := make([]fmEdit, 0, n)
	for i := uint32(0); i < n; i++ {
		var e fmEdit
		if ver == 1 {
			e.SegDuration = fmU64(t, "elst", body, q)
			e.MediaTime = int64(fmU64(t, "elst", body, q+8))
			q += 20
		} else {
			e.SegDuration = uint64(fmU32(t, "elst", body, q))
			e.MediaTime = int64(int32(fmU32(t, "elst", body, q+4)))
			q += 12
		}
		edits = append(edits, e)
	}
	return edits
}

// fmSample is one trun sample: the fields the gate reads.
type fmSample struct {
	duration uint32
	flags    uint32
	cts      int32
}

type fmTraf struct {
	trackID uint32
	tfdt    uint64
	samples []fmSample
}

// fmMoofTrafs returns every traf of the segment, in file order.
func fmMoofTrafs(t *testing.T, seg []byte) []fmTraf {
	t.Helper()
	var out []fmTraf
	for _, top := range fmBoxes(t, "segment", seg) {
		if top.typ != "moof" {
			continue
		}
		for _, child := range fmBoxes(t, "moof", top.body) {
			if child.typ == "traf" {
				out = append(out, fmParseTraf(t, child.body))
			}
		}
	}
	if len(out) == 0 {
		t.Fatal("segment has no moof/traf boxes")
	}
	return out
}

// fmParseTraf honours tfhd defaults, which is how ffmpeg writes a segment:
// only the fields that differ per sample are listed in the trun.
func fmParseTraf(t *testing.T, body []byte) fmTraf {
	t.Helper()
	boxes := fmBoxes(t, "traf", body)
	tr := fmTraf{}
	var defDur, defFlags uint32
	haveTFHD, haveTFDT := false, false
	for _, b := range boxes {
		if b.typ != "tfhd" {
			continue
		}
		haveTFHD = true
		flags := fmU32(t, "tfhd", b.body, 0) & 0xffffff
		tr.trackID = fmU32(t, "tfhd", b.body, 4)
		q := 8
		if flags&0x01 != 0 { // base-data-offset
			q += 8
		}
		if flags&0x02 != 0 { // sample-description-index
			q += 4
		}
		if flags&0x08 != 0 { // default-sample-duration
			defDur = fmU32(t, "tfhd", b.body, q)
			q += 4
		}
		if flags&0x10 != 0 { // default-sample-size
			q += 4
		}
		if flags&0x20 != 0 { // default-sample-flags
			defFlags = fmU32(t, "tfhd", b.body, q)
		}
	}
	if !haveTFHD {
		t.Fatal("traf has no tfhd")
	}
	for _, b := range boxes {
		switch b.typ {
		case "tfdt":
			haveTFDT = true
			ver := fmU32(t, "tfdt", b.body, 0) >> 24
			if ver == 1 {
				tr.tfdt = fmU64(t, "tfdt", b.body, 4)
			} else {
				tr.tfdt = uint64(fmU32(t, "tfdt", b.body, 4))
			}
		case "trun":
			tr.samples = append(tr.samples, fmParseTrun(t, b.body, defDur, defFlags)...)
		}
	}
	if !haveTFDT {
		t.Fatalf("traf for track_ID %d has no tfdt; the absolute base offset lives there", tr.trackID)
	}
	if len(tr.samples) == 0 {
		t.Fatalf("traf for track_ID %d has no samples", tr.trackID)
	}
	return tr
}

func fmParseTrun(t *testing.T, body []byte, defDur, defFlags uint32) []fmSample {
	t.Helper()
	ver := fmU32(t, "trun", body, 0) >> 24
	if ver > 1 {
		t.Fatalf("trun version %d is neither 0 nor 1", ver)
	}
	flags := fmU32(t, "trun", body, 0) & 0xffffff
	n := fmU32(t, "trun", body, 4)
	q := 8
	if flags&0x1 != 0 { // data-offset
		q += 4
	}
	firstFlags := defFlags
	if flags&0x4 != 0 { // first-sample-flags
		firstFlags = fmU32(t, "trun", body, q)
		q += 4
	}
	samples := make([]fmSample, 0, n)
	for i := uint32(0); i < n; i++ {
		s := fmSample{duration: defDur, flags: defFlags}
		if flags&0x100 != 0 { // sample-duration
			s.duration = fmU32(t, "trun", body, q)
			q += 4
		}
		if flags&0x200 != 0 { // sample-size, not a gate field
			q += 4
		}
		if flags&0x400 != 0 { // sample-flags
			s.flags = fmU32(t, "trun", body, q)
			q += 4
		}
		if flags&0x800 != 0 { // sample-composition-time-offset
			// Version 1 makes it signed, which is how a B-frame's negative cts
			// reaches the file (B6c's measured facts).
			s.cts = int32(fmU32(t, "trun", body, q))
			q += 4
		}
		if i == 0 {
			s.flags = firstFlags
		}
		samples = append(samples, s)
	}
	return samples
}

// fmTiming is one track's timing in one segment.
type fmTiming struct {
	TrackID     uint32
	Handler     string
	Timescale   uint32
	TFDT        uint64
	FirstPTS    float64 // (tfdt + cts of the first sample) / timescale
	MinPTS      float64
	FirstCTS    int32
	Samples     int
	Syncs       int
	FirstIsSync bool
}

// fmTimings decodes the init and the segment and derives one fmTiming per
// track, keyed by handler type ("vide"/"soun"). Two trafs of one track (a
// segment split over several moofs) are aggregated; the first traf's tfdt is
// the track's base.
func fmTimings(t *testing.T, init, seg []byte) map[string]fmTiming {
	t.Helper()
	tracks := fmInitTracks(t, init)
	var order []uint32
	byTrack := map[uint32][]fmTraf{}
	for _, traf := range fmMoofTrafs(t, seg) {
		if _, seen := byTrack[traf.trackID]; !seen {
			order = append(order, traf.trackID)
		}
		byTrack[traf.trackID] = append(byTrack[traf.trackID], traf)
	}
	out := make(map[string]fmTiming, len(order))
	for _, id := range order {
		info, ok := tracks[id]
		if !ok {
			t.Fatalf("segment has a traf for track_ID %d, which the init does not describe", id)
		}
		tim := fmTiming{
			TrackID: id, Handler: info.Handler, Timescale: info.Timescale,
			MinPTS: math.Inf(1), FirstIsSync: true,
		}
		first := true
		for i, traf := range byTrack[id] {
			if i == 0 {
				tim.TFDT = traf.tfdt
			}
			dts := int64(traf.tfdt)
			for _, s := range traf.samples {
				pts := float64(dts+int64(s.cts)) / float64(info.Timescale)
				if first {
					tim.FirstPTS, tim.FirstCTS = pts, s.cts
					tim.FirstIsSync = s.flags&0x10000 == 0
					first = false
				}
				if pts < tim.MinPTS {
					tim.MinPTS = pts
				}
				tim.Samples++
				if s.flags&0x10000 == 0 {
					tim.Syncs++
				}
				dts += int64(s.duration)
			}
		}
		if prev, dup := out[info.Handler]; dup {
			t.Fatalf("two %q tracks in one segment (track_ID %d and %d)", info.Handler, prev.TrackID, id)
		}
		out[info.Handler] = tim
	}
	return out
}

// fmCheckTimestamps is the TG7 invariant set for one segment: the video PTS is
// 10 + K*D (D4), exactly one sync sample and it is first, video tfdt equals
// that PTS (the first cts is 0), and the audio track starts at the same place
// within its own tolerance.
func fmCheckTimestamps(t *testing.T, init, seg []byte, want, videoTol, audioTol float64) {
	t.Helper()
	tim := fmTimings(t, init, seg)
	video, ok := tim["vide"]
	if !ok {
		t.Fatalf("segment has no video track (handlers %v)", fmHandlers(tim))
	}
	audio, ok := tim["soun"]
	if !ok {
		t.Fatalf("segment has no audio track (handlers %v)", fmHandlers(tim))
	}
	if d := math.Abs(video.FirstPTS - want); d > videoTol {
		t.Errorf("first video PTS = %.6f s, want %.3f s +/- %.3f s (off by %.6f s)",
			video.FirstPTS, want, videoTol, d)
	}
	if video.Syncs != 1 {
		t.Errorf("segment has %d sync samples, want exactly 1", video.Syncs)
	}
	if !video.FirstIsSync {
		t.Error("the first video sample is not a sync sample")
	}
	if video.FirstCTS != 0 {
		t.Errorf("first video sample cts = %d, want 0", video.FirstCTS)
	}
	if tfdt := float64(video.TFDT) / float64(video.Timescale); tfdt != video.FirstPTS {
		t.Errorf("video tfdt = %.6f s, first PTS = %.6f s; want them equal", tfdt, video.FirstPTS)
	}
	if d := math.Abs(audio.FirstPTS - want); d > audioTol {
		t.Errorf("first audio PTS = %.6f s, want %.3f s +/- %.3f s (off by %.6f s)",
			audio.FirstPTS, want, audioTol, d)
	}
	t.Logf("timestamps: video %.6f s (tfdt %.6f, min %.6f, %d samples, %d sync), audio %.6f s",
		video.FirstPTS, float64(video.TFDT)/float64(video.Timescale), video.MinPTS,
		video.Samples, video.Syncs, audio.FirstPTS)
}

// fmHandlers lists the track handlers of one segment for failure messages.
func fmHandlers(tim map[string]fmTiming) []string {
	out := make([]string, 0, len(tim))
	for h := range tim {
		out = append(out, h)
	}
	sort.Strings(out)
	return out
}

// fmCheckInitNoRunOffset requires the init to carry no per-run edit, so that
// the +10 s offset lives in tfdt only (D4) and the init can be shared by every
// run of a stream.
//
// Measured on the flags B6c mandates (ffmpeg 8.1, avc_aac.mp4 at 360p, the
// measurement recorded in docs/backlog.md B6c): the mov muxer still writes one
// elst entry per track even with +frag_discont+negative_cts_offsets, but the
// entry is a no-op (segment duration 0, media_time 0) and is byte-identical for
// every run start K. An empty edit (media_time -1) or any other media_time is
// what delays a later run by K*D+10 s and makes init.mp4 differ per K, so that
// is what fails here.
func fmCheckInitNoRunOffset(t *testing.T, init []byte) {
	t.Helper()
	tracks := fmInitTracks(t, init)
	var handlers []string
	for id, tr := range tracks {
		handlers = append(handlers, tr.Handler)
		for _, e := range tr.Edits {
			if e.MediaTime != 0 {
				t.Errorf("init track %d (%s) has an edit with media_time %d; the +10 s offset must live in tfdt, not an edit list (B6c)",
					id, tr.Handler, e.MediaTime)
			}
		}
		t.Logf("init track %d (%s): timescale %d, edts %v, %d edit entr(ies) %+v",
			id, tr.Handler, tr.Timescale, tr.HasEdts, len(tr.Edits), tr.Edits)
	}
	sort.Strings(handlers)
	for _, want := range []string{"vide", "soun"} {
		found := false
		for _, h := range handlers {
			if h == want {
				found = true
			}
		}
		if !found {
			t.Errorf("init has no %q track (handlers %v)", want, handlers)
		}
	}
}

// fmCheckFirstFrame compares frame 0 of init+segment with the source frame at
// tsec through the encoder's own filter chain (plan §6). A wrong picture, not
// just a wrong timestamp, must fail.
func fmCheckFirstFrame(t *testing.T, ffmpeg, src, tsec string, srcW, srcH, maxHeight int, init, seg []byte) {
	t.Helper()
	outW, outH := tcOutputSize(srcW, srcH, maxHeight)
	enc := tcSegmentFrame(t, ffmpeg, fmConcat(t, "frame.mp4", init, seg), 0, outW, outH)
	ref := tcSourceFrame(t, ffmpeg, src, tsec,
		"scale=w=-2:h="+strconv.Itoa(maxHeight)+":flags=bicubic,format=yuv420p", outW, outH)
	psnr := tcMSEToPSNR(enc, ref)
	if psnr < 35 {
		t.Errorf("first-frame PSNR at %ss = %.2f dB, want >= 35 dB", tsec, psnr)
		return
	}
	t.Logf("first-frame PSNR at %ss = %.2f dB (%dx%d)", tsec, psnr, outW, outH)
}

// fmCheckSplice compares segment k+1 from a run started at k with the same
// segment from a run started at 0. Both rigs are fresh, so each produces its
// segment from one process. ffmpeg cuts on the forced grid either way, so the
// PTS must agree to the tolerance (1 ms for 30 fps video; one frame period for
// the 23.976 fps source, whose grid is not on a frame boundary).
//
// root names the Source root; "" is the corpus directory of the other tests.
func fmCheckSplice(t *testing.T, storage vod.Storage, segMS uint64, root, id, token string,
	pl fmPlaylist, k int, videoTol, audioTol float64) {
	t.Helper()
	newRig := func() *tcRig {
		return fmNewRigOpts(t, storage, segMS, func(o *vod.Options) {
			if root != "" {
				o.Root = root
			}
		})
	}

	fromK := newRig()
	initK := fromK.mustFetch(t, fmInitPath(t, pl, id))
	fromK.mustFetch(t, fmSegPath(t, pl, id, k))
	b := fromK.mustFetch(t, fmSegPath(t, pl, id, k+1))
	fromK.Close(t)

	fromZero := newRig()
	initZero := fromZero.mustFetch(t, fmInitPath(t, pl, id))
	for j := 0; j <= k; j++ {
		fromZero.mustFetch(t, fmSegPath(t, pl, id, j))
	}
	a := fromZero.mustFetch(t, fmSegPath(t, pl, id, k+1))
	fromZero.Close(t)

	aTim, bTim := fmTimings(t, initZero, a), fmTimings(t, initK, b)
	aVideo, ok := aTim["vide"]
	if !ok {
		t.Fatalf("segment from the run at 0 has no video track (handlers %v)", fmHandlers(aTim))
	}
	bVideo, ok := bTim["vide"]
	if !ok {
		t.Fatalf("segment from the run at %d has no video track (handlers %v)", k, fmHandlers(bTim))
	}
	if d := math.Abs(aVideo.FirstPTS - bVideo.FirstPTS); d > videoTol {
		t.Errorf("spliced video PTS differ by %.6f s (run from 0: %.6f, run from %d: %.6f), want <= %.3f s",
			d, aVideo.FirstPTS, k, bVideo.FirstPTS, videoTol)
	}
	aAudio, ok := aTim["soun"]
	if !ok {
		t.Fatalf("segment from the run at 0 has no audio track (handlers %v)", fmHandlers(aTim))
	}
	bAudio, ok := bTim["soun"]
	if !ok {
		t.Fatalf("segment from the run at %d has no audio track (handlers %v)", k, fmHandlers(bTim))
	}
	if d := math.Abs(aAudio.FirstPTS - bAudio.FirstPTS); d > audioTol {
		t.Errorf("spliced audio PTS differ by %.6f s (run from 0: %.6f, run from %d: %.6f), want <= %.3f s",
			d, aAudio.FirstPTS, k, bAudio.FirstPTS, audioTol)
	}
	t.Logf("splice K=%d: video %.6f vs %.6f, audio %.6f vs %.6f",
		k, aVideo.FirstPTS, bVideo.FirstPTS, aAudio.FirstPTS, bAudio.FirstPTS)
}

// TestTranscodeTG7FMP4SeekAndSplice is TG7 on the 640x360, 30 fps fixture at a
// 1 s grid: a cold init + segment K request must produce the D4 timestamps, one
// leading sync sample and the right picture, and a run restarted at K must
// splice with a run started at 0.
func TestTranscodeTG7FMP4SeekAndSplice(t *testing.T) {
	ffmpeg := tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)
	src := filepath.Join(tcCorpus(t), tcAVFixture)

	for _, storage := range []vod.Storage{vod.StorageDisk, vod.StorageMemory} {
		storage := storage
		t.Run(string(storage), func(t *testing.T) {
			// The grid is the session manager's own N: read it from a playlist
			// once, then close the rig so every K below is a cold start.
			grid := tcNewRig(t, storage, tcAVGridMS, nil)
			pl := fmFetchPlaylist(t, grid, tcAVFixture, token)
			n := len(pl.segments)
			if n < 5 {
				t.Fatalf("grid N = %d, want at least 5 for the gate's K values", n)
			}
			grid.Close(t)

			for _, k := range []int{0, 3, n - 1} {
				k := k
				t.Run(fmt.Sprintf("K=%d", k), func(t *testing.T) {
					rig := tcNewRig(t, storage, tcAVGridMS, nil)
					init := rig.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
					seg := rig.mustFetch(t, fmSegPath(t, pl, tcAVFixture, k))

					fmCheckInitNoRunOffset(t, init)
					want := float64(tcBaseOffsetMS)/1000 + float64(k*tcAVGridMS)/1000
					fmCheckTimestamps(t, init, seg, want, 0.001, 0.050)
					fmCheckFirstFrame(t, ffmpeg, src, tcSecs(k*tcAVGridMS),
						tcAVWidth, tcAVHeight, tcAVMaxHeight, init, seg)
				})
			}

			// K=N-1 has no successor; the runs started at 0 and 3 do.
			for _, k := range []int{0, 3} {
				k := k
				t.Run(fmt.Sprintf("splice K=%d", k), func(t *testing.T) {
					fmCheckSplice(t, storage, tcAVGridMS, "", tcAVFixture, token, pl, k, 0.001, 0.050)
				})
			}
		})
	}
}

// TestTranscodeTG7FMP4RealWorld is TG7 on the 23.976 fps, 1920x1080 source at
// the default 4 s grid and 720p output. Slow: a K=0 run encodes several
// segments of 1080p, and the test runs K = 0, 3, 14 plus splices.
func TestTranscodeTG7FMP4RealWorld(t *testing.T) {
	ffmpeg := tcFFmpeg(t)
	corpus := tcCorpus(t)
	// The fixture lives next to the corpus, outside the Source root of the other
	// tests, so this test serves its own directory.
	realDir := filepath.Join(corpus, "..", "real")
	src := filepath.Join(realDir, fmRealFixture)
	newRig := func() *tcRig {
		return fmNewRigOpts(t, vod.StorageMemory, 0, func(o *vod.Options) { o.Root = realDir })
	}
	if _, err := os.Stat(src); err != nil {
		if os.Getenv("VOD_TRANSCODE_LONG") == "1" {
			t.Fatalf("real-world fixture missing: %v (check-transcode requires it)", err)
		}
		t.Skipf("real-world fixture missing: %v (set VOD_TRANSCODE_LONG=1 to require it)", err)
	}
	token := tcToken(fmRealMaxHeight, false)
	// 60 s at 4 s: 15 full segments plus the remainder; K=14 is the brief's
	// third probe point and exists in either grid.
	const gridMS = 4000

	grid := newRig() // 0 = the 4 s default grid
	pl := fmFetchPlaylist(t, grid, fmRealFixture, token)
	if n := len(pl.segments); n < 15 {
		t.Fatalf("grid N = %d for %s, want at least 15 (60 s / 4 s)", n, fmRealFixture)
	}
	grid.Close(t)

	for _, k := range []int{0, 3, 14} {
		k := k
		t.Run(fmt.Sprintf("K=%d", k), func(t *testing.T) {
			rig := newRig()
			init := rig.mustFetch(t, fmInitPath(t, pl, fmRealFixture))
			seg := rig.mustFetch(t, fmSegPath(t, pl, fmRealFixture, k))

			fmCheckInitNoRunOffset(t, init)
			want := float64(tcBaseOffsetMS)/1000 + float64(k*gridMS)/1000
			fmCheckTimestamps(t, init, seg, want, fmRealFramePeriod, 0.050)
			fmCheckFirstFrame(t, ffmpeg, src, tcSecs(k*gridMS),
				1920, 1080, fmRealMaxHeight, init, seg)
		})
	}

	for _, k := range []int{0, 3} {
		k := k
		t.Run(fmt.Sprintf("splice K=%d", k), func(t *testing.T) {
			fmCheckSplice(t, vod.StorageMemory, 0, realDir, fmRealFixture, token, pl, k,
				fmRealFramePeriod, 0.050)
		})
	}
}

// TestTranscodeTG9FMP4InitStable is the init-stability half of TG9: the body a
// cold run at K = 0, 3 and N-1 produces is the same one, and a second request
// on one rig returns the same bytes again.
func TestTranscodeTG9FMP4InitStable(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)

	grid := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
	pl := fmFetchPlaylist(t, grid, tcAVFixture, token)
	n := len(pl.segments)
	if n < 5 {
		t.Fatalf("grid N = %d, want at least 5 for the gate's K values", n)
	}
	grid.Close(t)

	bodies := map[int][]byte{}
	for _, k := range []int{0, 3, n - 1} {
		rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
		// The segment request is what makes this a cold start at K; the init
		// then has to be the one that run (or an earlier one) pinned.
		rig.mustFetch(t, fmSegPath(t, pl, tcAVFixture, k))
		code, body, hdr := fmFetchHeaders(t, rig, fmInitPath(t, pl, tcAVFixture))
		if code != http.StatusOK {
			t.Fatalf("init after a cold start at K=%d = %d: %s", k, code, body)
		}
		if len(body) == 0 {
			t.Fatalf("init after a cold start at K=%d is empty", k)
		}
		if got := hdr.Get("Content-Type"); got != "video/mp4" {
			t.Errorf("init Content-Type = %q, want video/mp4", got)
		}
		if got := hdr.Get("Access-Control-Allow-Origin"); got != "*" {
			t.Errorf("init Access-Control-Allow-Origin = %q, want *", got)
		}

		// Two requests on the same rig must not rebuild it.
		again := rig.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
		if !bytes.Equal(body, again) {
			t.Errorf("two init requests on one rig differ (%d vs %d bytes)", len(body), len(again))
		}
		bodies[k] = body
		rig.Close(t)
	}

	reference := bodies[0]
	for _, k := range []int{3, n - 1} {
		if !bytes.Equal(reference, bodies[k]) {
			t.Errorf("init from a run at K=%d differs from the one at K=0 (%d vs %d bytes, sha256 %x vs %x)",
				k, len(bodies[k]), len(reference),
				sha256.Sum256(bodies[k]), sha256.Sum256(reference))
		}
	}
	t.Logf("init stable across K=0, 3, %d: %d bytes, sha256 %x", n-1, len(reference), sha256.Sum256(reference))
}

// TestTranscodeTG9FMP4DecodeAcrossRuns is the decode half of TG9: an init from
// the run at K=0 plus segments from a run that started at K=5 decode as one
// stream with the expected frame count, and a splice across runs (segment 1
// from run A, segment 5 from run B) decodes without an error.
func TestTranscodeTG9FMP4DecodeAcrossRuns(t *testing.T) {
	ffmpeg := tcFFmpeg(t)
	ffprobe := tcFFprobe(t)
	token := tcToken(tcAVMaxHeight, false)

	grid := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
	pl := fmFetchPlaylist(t, grid, tcAVFixture, token)
	if n := len(pl.segments); n < 6 {
		t.Fatalf("grid N = %d, want at least 6 for segments 1, 5 and 6", n)
	}
	grid.Close(t)

	// Run A starts at segment 1 and stays alive for segment 2.
	runA := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
	seg1 := runA.mustFetch(t, fmSegPath(t, pl, tcAVFixture, 0))
	runA.mustFetch(t, fmSegPath(t, pl, tcAVFixture, 1))
	initA := runA.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
	runA.Close(t)

	// Run B starts at segment 5 (wire numbering) and produces 5 and 6.
	runB := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
	seg5 := runB.mustFetch(t, fmSegPath(t, pl, tcAVFixture, 4))
	seg6 := runB.mustFetch(t, fmSegPath(t, pl, tcAVFixture, 5))
	runB.Close(t)

	// 1 s grid: two consecutive segments are 2 s at 30 fps = 60 frames.
	joined := fmConcat(t, "across-runs.mp4", initA, seg5, seg6)
	fmDecodeClean(t, ffmpeg, joined)
	if got := fmFrameCount(t, ffprobe, joined); got != 60 {
		t.Errorf("init from run A + segments 5 and 6 decode to %d video frames, want 60 (2 s at 30 fps)", got)
	}

	// A real splice: the first segment from run A, then a segment from run B.
	spliced := fmConcat(t, "splice-runs.mp4", initA, seg1, seg5)
	fmDecodeClean(t, ffmpeg, spliced)
}

// fmNewRigOpts is tcNewRig with the whole Options value open to mutate: TG10
// needs Options.IndexDB, which lives outside TranscodeOptions. Everything else
// is a copy of tcNewRig (real server, event log, disk WorkDir), so the two
// builders cannot drift in behaviour.
func fmNewRigOpts(t *testing.T, storage vod.Storage, segMS uint64, mutate func(*vod.Options)) *tcRig {
	t.Helper()
	ffmpeg := tcFFmpeg(t)
	log := &tcEventLog{}
	opts := vod.Options{
		Root:              tcCorpus(t),
		SegmentDurationMS: segMS,
		Logger:            slog.New(slog.NewTextHandler(io.Discard, nil)),
		Hooks:             vod.Hooks{OnTranscode: log.hook},
		Transcode: vod.TranscodeOptions{
			FFmpegPath:     ffmpeg,
			Storage:        storage,
			CacheBytes:     1 << 30,
			SegmentTimeout: 60 * time.Second,
		},
	}
	if storage == vod.StorageDisk {
		opts.Transcode.WorkDir = t.TempDir()
	}
	if mutate != nil {
		mutate(&opts)
	}
	// make check-transcode-hw forces a backend for these rigs too.
	hwBackend := os.Getenv("VOD_HW")
	if hwBackend != "" {
		opts.Transcode.HWAccel = hwBackend
		opts.Transcode.HWDecode = os.Getenv("VOD_HW_DECODE")
	}
	e, err := vod.New(opts)
	if err != nil {
		t.Fatalf("vod.New: %v", err)
	}
	if hwBackend != "" {
		tcWaitHW(t, e, hwBackend)
	}
	srv := httptest.NewServer(e.Handler())
	r := &tcRig{t: t, srv: srv, client: srv.Client(), engine: e, log: log}
	t.Cleanup(func() { r.Close(t) })
	return r
}

// fmSQLiteDB is the IndexDB handle of tests/api/indexdb_test.go, one file per
// call (TG10 restarts an engine over the same file, so it must not be
// t.TempDir-scoped to a single engine).
func fmSQLiteDB(t *testing.T) *sql.DB {
	t.Helper()
	dsn := fmt.Sprintf("file:%s?_pragma=busy_timeout(5000)&_pragma=journal_mode(WAL)",
		filepath.Join(t.TempDir(), "index.db"))
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		t.Fatal(err)
	}
	db.SetMaxOpenConns(4)
	t.Cleanup(func() { _ = db.Close() })
	return db
}

// fmPostgresDB opens a throwaway schema, the way
// internal/indexstore/store_postgres_test.go does: the shared test database is
// never left with vod tables behind.
func fmPostgresDB(t *testing.T) *sql.DB {
	t.Helper()
	dsn := os.Getenv("VOD_TEST_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("set VOD_TEST_POSTGRES_DSN to run the Postgres init-cache restart gate")
	}
	schema := fmt.Sprintf("vod_transcode_init_test_%d_%d", os.Getpid(), time.Now().UnixNano())
	schemaDSN, err := fmPostgresDSNWithSchema(dsn, schema)
	if err != nil {
		t.Fatalf("VOD_TEST_POSTGRES_DSN: %v", err)
	}
	db, err := sql.Open("postgres", schemaDSN)
	if err != nil {
		t.Fatalf("sql.Open: %v", err)
	}
	db.SetMaxOpenConns(8)
	t.Cleanup(func() {
		if _, err := db.Exec(`DROP SCHEMA IF EXISTS ` + schema + ` CASCADE`); err != nil {
			t.Errorf("drop schema %s: %v", schema, err)
		}
		if err := db.Close(); err != nil {
			t.Errorf("close db: %v", err)
		}
	})
	if _, err := db.Exec(`CREATE SCHEMA ` + schema); err != nil {
		t.Fatalf("create schema %s: %v", schema, err)
	}
	return db
}

// fmPostgresDSNWithSchema puts search_path in the DSN, so every pooled
// connection uses the test schema rather than one connection carrying a SET.
func fmPostgresDSNWithSchema(dsn, schema string) (string, error) {
	if strings.HasPrefix(dsn, "postgres://") || strings.HasPrefix(dsn, "postgresql://") {
		u, err := url.Parse(dsn)
		if err != nil {
			return "", err
		}
		q := u.Query()
		q.Set("search_path", schema)
		u.RawQuery = q.Encode()
		return u.String(), nil
	}
	return strings.TrimSpace(dsn) + " search_path=" + schema, nil
}

// fmInitRowBytes reads vod's init cache table generically: the row count and
// the largest binary value (the init blob). The column names are vod's own, so
// the gate must not hard-code them.
func fmInitRowBytes(t *testing.T, db *sql.DB) (rows, largest int) {
	t.Helper()
	res, err := db.Query("SELECT * FROM " + fmInitTable)
	if err != nil {
		t.Fatalf("select from %s: %v", fmInitTable, err)
	}
	defer res.Close()
	cols, err := res.Columns()
	if err != nil {
		t.Fatalf("columns of %s: %v", fmInitTable, err)
	}
	for res.Next() {
		vals := make([]any, len(cols))
		ptrs := make([]any, len(cols))
		for i := range vals {
			ptrs[i] = &vals[i]
		}
		if err := res.Scan(ptrs...); err != nil {
			t.Fatalf("scan %s: %v", fmInitTable, err)
		}
		rows++
		for _, v := range vals {
			if b, ok := v.([]byte); ok && len(b) > largest {
				largest = len(b)
			}
		}
	}
	if err := res.Err(); err != nil {
		t.Fatalf("read %s: %v", fmInitTable, err)
	}
	if rows > 0 && largest == 0 {
		t.Fatalf("%s has no binary column (columns %v); the init blob should be one", fmInitTable, cols)
	}
	return rows, largest
}

// fmSQLiteTableExists reports whether the init cache table was created.
func fmSQLiteTableExists(t *testing.T, db *sql.DB, name string) bool {
	t.Helper()
	var n int
	if err := db.QueryRow(
		`SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?`, name).Scan(&n); err != nil {
		t.Fatalf("sqlite_master: %v", err)
	}
	return n > 0
}

// fmCheckInitRestart is TG10(a): a second engine over the same database serves
// the same init bytes without starting a run, and a segment the first engine
// served still decodes with that init.
func fmCheckInitRestart(t *testing.T, db *sql.DB, dialect vod.IndexDialect) {
	t.Helper()
	token := tcToken(tcAVMaxHeight, false)
	withDB := func(o *vod.Options) {
		o.IndexDB = db
		o.IndexDialect = dialect
	}

	first := fmNewRigOpts(t, vod.StorageMemory, tcAVGridMS, withDB)
	pl := fmFetchPlaylist(t, first, tcAVFixture, token)
	init1 := first.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
	seg1 := first.mustFetch(t, fmSegPath(t, pl, tcAVFixture, 0))
	first.Close(t)

	second := fmNewRigOpts(t, vod.StorageMemory, tcAVGridMS, withDB)
	init2 := second.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
	if !bytes.Equal(init1, init2) {
		t.Errorf("init after the restart differs (%d vs %d bytes, sha256 %x vs %x)",
			len(init1), len(init2), sha256.Sum256(init1), sha256.Sum256(init2))
	}
	if n := second.log.countKind("start", ""); n != 0 {
		t.Errorf("engine 2 emitted %d start event(s) for the init request, want 0 (served from the database): %+v",
			n, second.log.snapshot())
	}
	// The segment engine 1 served must still decode with the init engine 2
	// served from the database.
	fmDecodeClean(t, tcFFmpeg(t), fmConcat(t, "restart.mp4", init2, seg1))
}

func TestTranscodeTG10InitCacheRestartSQLite(t *testing.T) {
	tcFFmpeg(t)
	fmCheckInitRestart(t, fmSQLiteDB(t), vod.IndexSQLite)
}

func TestTranscodeTG10InitCacheRestartPostgres(t *testing.T) {
	tcFFmpeg(t)
	fmCheckInitRestart(t, fmPostgresDB(t), vod.IndexPostgres)
}

// TestTranscodeTG10InitCacheNilIndexDB is TG10(b) at the engine level: without
// a database the init still works, and a restart has to start a run again.
func TestTranscodeTG10InitCacheNilIndexDB(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)

	first := fmNewRigOpts(t, vod.StorageMemory, tcAVGridMS, nil)
	pl := fmFetchPlaylist(t, first, tcAVFixture, token)
	init1 := first.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
	first.Close(t)

	second := fmNewRigOpts(t, vod.StorageMemory, tcAVGridMS, nil)
	init2 := second.mustFetch(t, fmInitPath(t, pl, tcAVFixture))
	if !bytes.Equal(init1, init2) {
		t.Errorf("init after the restart differs (%d vs %d bytes, sha256 %x vs %x)",
			len(init1), len(init2), sha256.Sum256(init1), sha256.Sum256(init2))
	}
	starts, _ := second.log.counts()
	if len(starts) != 1 {
		t.Errorf("engine 2 started %d run(s) for the init request, want 1 (memory only): %+v",
			len(starts), second.log.snapshot())
	}
	for _, ev := range second.log.snapshot() {
		if ev.Kind == "start" && ev.StartSegment != 1 {
			t.Errorf("the restart's init run started at segment %d, want 1", ev.StartSegment)
		}
	}
}

// TestTranscodeTG10InitCacheTableCreated pins vod's own table: one row holding
// the init blob after one stream's init was fetched.
func TestTranscodeTG10InitCacheTableCreated(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)
	db := fmSQLiteDB(t)

	rig := fmNewRigOpts(t, vod.StorageMemory, tcAVGridMS, func(o *vod.Options) {
		o.IndexDB = db
		o.IndexDialect = vod.IndexSQLite
	})
	pl := fmFetchPlaylist(t, rig, tcAVFixture, token)
	rig.mustFetch(t, fmInitPath(t, pl, tcAVFixture))

	if !tcWait(5*time.Second, func() bool { return fmSQLiteTableExists(t, db, fmInitTable) }) {
		t.Fatalf("table %s was not created by the init request", fmInitTable)
	}
	var rows, initBytes int
	if !tcWait(5*time.Second, func() bool {
		rows, initBytes = fmInitRowBytes(t, db)
		return rows == 1
	}) {
		t.Fatalf("%s has %d row(s) after one init request, want exactly 1", fmInitTable, rows)
	}
	if initBytes < fmInitMinBytes || initBytes > fmInitMaxBytes {
		t.Errorf("the stored init is %d bytes, want %d..%d", initBytes, fmInitMinBytes, fmInitMaxBytes)
	}
}

// TestTranscodeTG10ColdInitEndsWithInitReason is TG10(f) at the engine level: a
// cold init request starts exactly one run at segment 1 and ends it with reason
// "init" once the init is pinned, leaving no process behind.
func TestTranscodeTG10ColdInitEndsWithInitReason(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)

	rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)
	pl := fmFetchPlaylist(t, rig, tcAVFixture, token)
	before := tcFFmpegChildren(t)
	if len(before) != 0 {
		t.Logf("ffmpeg children before the init request, treated as pre-existing: %v", before)
	}

	rig.mustFetch(t, fmInitPath(t, pl, tcAVFixture))

	if !tcWait(10*time.Second, func() bool { return rig.log.countKind("end", "init") == 1 }) {
		t.Fatalf("no end event with reason init within 10 s: %+v", rig.log.snapshot())
	}
	starts, ends := rig.log.counts()
	if len(starts) != 1 {
		t.Errorf("the cold init started %d run(s), want exactly 1: %+v", len(starts), rig.log.snapshot())
	}
	for id, n := range starts {
		if n != 1 || ends[id] != 1 {
			t.Errorf("run %d: %d start(s), %d end(s); want 1 and 1", id, n, ends[id])
		}
	}
	for _, ev := range rig.log.snapshot() {
		if ev.Kind == "start" && ev.StartSegment != 1 {
			t.Errorf("the init run started at segment %d, want 1", ev.StartSegment)
		}
	}
	if !tcWait(3*time.Second, func() bool { return len(fmNewChildren(before, tcFFmpegChildren(t))) == 0 }) {
		t.Errorf("ffmpeg child(ren) %v still running after the init run ended",
			fmNewChildren(before, tcFFmpegChildren(t)))
	}
}

// fmNewChildren lists the pids in after that were not in before.
func fmNewChildren(before, after map[int]bool) []int {
	var out []int
	for pid := range after {
		if !before[pid] {
			out = append(out, pid)
		}
	}
	sort.Ints(out)
	return out
}

// TestTranscodeTG11FMP4Routes is TG11: Location spells the fMP4 master, the
// master/index/init/segment routes answer with the right types, a .ts request
// under /hlsfmp4/ with -q is refused rather than mislabelled, DASH still
// refuses the token, and CanServe/Capabilities advertise hls+fmp4 transcode.
func TestTranscodeTG11FMP4Routes(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)
	rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)

	target := vod.Target{
		Protocol: vod.ProtocolHLS, Packager: vod.PackagerFMP4,
		Video: 1, Audio: 1,
		Transcode: &vod.TranscodeSpec{VideoCodec: "h264", MaxHeight: tcAVMaxHeight},
	}
	masterPath, err := vod.Location(tcAVFixture, target)
	if err != nil {
		t.Fatalf("vod.Location(hls+fmp4 transcode): %v", err)
	}
	wantMaster := "hlsfmp4/" + tcAVFixture + "/master-v1-a1-" + token + ".m3u8"
	if masterPath != wantMaster {
		t.Errorf("Location = %q, want %q", masterPath, wantMaster)
	}

	code, body, hdr := fmFetchHeaders(t, rig, "/"+masterPath)
	if code != http.StatusOK {
		t.Fatalf("GET %s = %d: %s", masterPath, code, body)
	}
	if got := hdr.Get("Content-Type"); got != "application/vnd.apple.mpegurl" {
		t.Errorf("master Content-Type = %q, want application/vnd.apple.mpegurl", got)
	}
	master := string(body)
	if !strings.Contains(master, "avc1.640029") || !strings.Contains(master, "mp4a.40.2") {
		t.Errorf("master CODECS lacks avc1.640029 and mp4a.40.2:\n%s", master)
	}
	variant := fmMasterVariant(t, master)
	wantVariant := "index-v1-a1-" + token + ".m3u8"
	if variant != wantVariant {
		t.Errorf("master variant = %q, want %q", variant, wantVariant)
	}

	code, body, hdr = fmFetchHeaders(t, rig, fmPath(tcAVFixture, variant))
	if code != http.StatusOK {
		t.Fatalf("GET %s = %d: %s", variant, code, body)
	}
	if got := hdr.Get("Content-Type"); got != "application/vnd.apple.mpegurl" {
		t.Errorf("index Content-Type = %q, want application/vnd.apple.mpegurl", got)
	}
	index := string(body)
	wantMap := `#EXT-X-MAP:URI="init-v1-a1-` + token + `.mp4"`
	if !strings.Contains(index, wantMap) {
		t.Errorf("index lacks %s:\n%s", wantMap, index)
	}
	pl := fmParsePlaylist(t, index)
	for _, name := range pl.segments {
		if !strings.HasSuffix(name, ".m4s") {
			t.Errorf("index segment line %q does not end in .m4s", name)
		}
	}
	if !strings.Contains(index, "#EXT-X-ENDLIST") {
		t.Errorf("index has no #EXT-X-ENDLIST:\n%s", index)
	}

	code, body, hdr = fmFetchHeaders(t, rig, fmInitPath(t, pl, tcAVFixture))
	if code != http.StatusOK {
		t.Fatalf("GET init = %d: %s", code, body)
	}
	if got := hdr.Get("Content-Type"); got != "video/mp4" {
		t.Errorf("init Content-Type = %q, want video/mp4", got)
	}
	if got := hdr.Get("Access-Control-Allow-Origin"); got != "*" {
		t.Errorf("init Access-Control-Allow-Origin = %q, want *", got)
	}

	segPath := fmSegPath(t, pl, tcAVFixture, 0)
	code, body, hdr = fmFetchHeaders(t, rig, segPath)
	if code != http.StatusOK {
		t.Fatalf("GET segment 1 = %d: %s", code, body)
	}
	if got := hdr.Get("Content-Type"); got != "video/mp4" {
		t.Errorf("segment Content-Type = %q, want video/mp4", got)
	}
	boxes := fmBoxes(t, "segment 1", body)
	if len(boxes) == 0 {
		t.Fatal("segment 1 is an empty body")
	}
	if first := boxes[0].typ; first != "styp" && first != "moof" {
		t.Errorf("segment 1 starts with a %q box, want styp or moof", first)
	}

	// A .ts request for the same stream: either the router refuses it, or it
	// answers with something that is not an fMP4 segment mislabelled as TS.
	code, body, _ = fmFetchHeaders(t, rig, fmPath(tcAVFixture, "seg-1-v1-a1-"+token+".ts"))
	switch code {
	case http.StatusOK:
		if len(body) >= 8 {
			if typ := string(body[4:8]); typ == "styp" || typ == "moof" {
				t.Errorf("the .ts request answered 200 with an fMP4 %q box", typ)
			}
		}
	case http.StatusBadRequest, http.StatusNotFound:
		// The router refuses TS under the fMP4 transcode branch; either
		// status is fine.
	default:
		t.Errorf("the .ts request under /hlsfmp4/ = %d, want 200 with non-fMP4 bytes, 400 or 404", code)
	}

	if code, body := rig.fetch("/dash/" + tcAVFixture + "/manifest-v1-a1-" + token + ".mpd"); code != http.StatusNotFound {
		t.Errorf("GET dash manifest with -q = %d, want 404: %s", code, body)
	}

	// CanServe: hls+fmp4 transcode is a mode verdict; DASH still refuses it.
	info, err := rig.engine.Probe(context.Background(), tcAVFixture)
	if err != nil {
		t.Fatalf("Probe(%s): %v", tcAVFixture, err)
	}
	verdict, err := vod.CanServe(info, target)
	if err != nil {
		t.Errorf("CanServe(hls+fmp4 transcode) error: %v, want a verdict", err)
	} else {
		if verdict.Mode != vod.ModeTranscode {
			t.Errorf("CanServe(hls+fmp4 transcode) mode = %q, want %q", verdict.Mode, vod.ModeTranscode)
		}
		if !verdict.OK {
			t.Errorf("CanServe(hls+fmp4 transcode) is not OK: %+v", verdict)
		}
	}
	dashTarget := target
	dashTarget.Protocol = vod.ProtocolDASH
	if _, err := vod.CanServe(info, dashTarget); !errors.Is(err, vod.ErrUnsupportedFormat) {
		t.Errorf("CanServe(dash+fmp4 transcode) error = %v, want ErrUnsupportedFormat", err)
	}

	// Capabilities: the Transcode section and the matrix both name hls+fmp4.
	caps := rig.engine.Capabilities()
	if caps.Transcode == nil {
		t.Fatal("Capabilities().Transcode = nil, want the section")
	}
	haveTarget := false
	for _, tg := range caps.Transcode.Targets {
		if tg.Protocol == vod.ProtocolHLS && tg.Packager == vod.PackagerFMP4 {
			haveTarget = true
		}
	}
	if !haveTarget {
		t.Errorf("Transcode.Targets = %+v, want an hls+fmp4 entry", caps.Transcode.Targets)
	}
	var videoRow, audioRow bool
	for _, entry := range caps.Entries {
		if entry.Mode != vod.ModeTranscode {
			continue
		}
		if entry.Target.Protocol != vod.ProtocolHLS || entry.Target.Packager != vod.PackagerFMP4 {
			continue
		}
		switch entry.Codec {
		case "h264":
			videoRow = true
		case "aac":
			audioRow = true
		}
	}
	if !videoRow || !audioRow {
		t.Errorf("matrix has no h264 and aac transcode rows for hls+fmp4: %+v", caps.Entries)
	}
}

// TestTranscodeTG11TSUnchanged is the cheap regression of the MPEG-TS path
// inside this file: the same stream's TS playlist still names .ts segments and
// the bytes are still 188-byte sync-byte MPEG-TS.
func TestTranscodeTG11TSUnchanged(t *testing.T) {
	tcFFmpeg(t)
	token := tcToken(tcAVMaxHeight, false)
	rig := tcNewRig(t, vod.StorageMemory, tcAVGridMS, nil)

	target := vod.Target{
		Protocol: vod.ProtocolHLS, Packager: vod.PackagerMPEGTS,
		Video: 1, Audio: 1,
		Transcode: &vod.TranscodeSpec{VideoCodec: "h264", MaxHeight: tcAVMaxHeight},
	}
	masterPath, err := vod.Location(tcAVFixture, target)
	if err != nil {
		t.Fatalf("vod.Location(hls+mpegts transcode): %v", err)
	}
	code, body := rig.fetch("/" + masterPath)
	if code != http.StatusOK {
		t.Fatalf("GET %s = %d: %s", masterPath, code, body)
	}
	variant := fmMasterVariant(t, string(body))
	code, body = rig.fetch("/hls/" + tcAVFixture + "/" + variant)
	if code != http.StatusOK {
		t.Fatalf("GET %s = %d: %s", variant, code, body)
	}
	segName := "seg-1-v1-a1-" + token + ".ts"
	if !strings.Contains(string(body), segName) {
		t.Errorf("TS index does not name %s:\n%s", segName, body)
	}

	seg := rig.mustFetch(t, "/hls/"+tcAVFixture+"/"+segName)
	if len(seg) < 3*188 {
		t.Fatalf("TS segment is %d bytes, want at least 3 packets of 188", len(seg))
	}
	for i := 0; i < 3; i++ {
		if got := seg[i*188]; got != 0x47 {
			t.Errorf("byte %d = 0x%02x, want the 0x47 MPEG-TS sync byte", i*188, got)
		}
	}
}
