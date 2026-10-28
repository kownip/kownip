package server

// Task B4b: sub-t<N>.sup serves an embedded PGS track as a standard .sup file
// (PG header + 90 kHz PTS/DTS + segment type + size + payload) under all three
// prefixes. The fixture is the corpus file avc_aac_pgs.mkv (tests/corpus/pgsgen:
// three captions, each a show and a clear display set); the byte oracle is
// mkvextract, and the segment-level check needs no tool.

import (
	"encoding/binary"
	"encoding/json"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/verr"
)

// pgsFixture is the corpus file with a PGS track (tests/corpus/files, built by
// `make -C tests corpus`). It is 16 s of H.264+AAC with one S_HDMV/PGS track.
const pgsFixture = "avc_aac_pgs.mkv"

// pgsCorpusDir returns the corpus directory, skipping the test when the fixture
// has not been built.
func pgsCorpusDir(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("..", "..", "..", "tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, pgsFixture)); err != nil {
		t.Skipf("%s is missing; run `make -C tests corpus`", pgsFixture)
	}
	return dir
}

// pgsShowTimes are the caption starts and clears the fixture generator writes,
// in 90 kHz ticks (2.5, 5.0, 9.0, 11.0, 13.0 and 14.5 s): one Matroska block
// per display set, so one served PTS per group.
var pgsShowTimes = []uint32{225000, 450000, 810000, 990000, 1170000, 1305000}

// pgsSegment is one parsed record of a served .sup body.
type pgsSegment struct {
	pts  uint32
	dts  uint32
	typ  byte
	size int
}

// parseSUP splits a .sup body into its records, failing on a malformed header
// or a size that runs past the body. It is the tool-free structural check: a
// byte-identity comparison alone would not say the body is a .sup stream.
func parseSUP(t *testing.T, body []byte) []pgsSegment {
	t.Helper()
	var out []pgsSegment
	for off := 0; off < len(body); {
		if len(body)-off < 13 {
			t.Fatalf("record at %d: %d trailing bytes, want at least the 13-byte header", off, len(body)-off)
		}
		if string(body[off:off+2]) != "PG" {
			t.Fatalf("record at %d: magic %q, want PG", off, body[off:off+2])
		}
		seg := pgsSegment{
			pts:  binary.BigEndian.Uint32(body[off+2 : off+6]),
			dts:  binary.BigEndian.Uint32(body[off+6 : off+10]),
			typ:  body[off+10],
			size: int(binary.BigEndian.Uint16(body[off+11 : off+13])),
		}
		off += 13
		if off+seg.size > len(body) {
			t.Fatalf("record %d: size %d runs past the body (%d bytes left)", len(out), seg.size, len(body)-off)
		}
		off += seg.size
		out = append(out, seg)
	}
	if len(out) == 0 {
		t.Fatal("served body has no segments")
	}
	return out
}

// pgsTrackID returns the id mkvextract uses for the fixture's PGS track. For
// Matroska that is the track's 0-based position among all streams (mkvextract's
// "track ID for mkvmerge & mkvextract"), which ffprobe reports as the stream
// index; it is not the per-type subtitle number the route uses.
func pgsTrackID(t *testing.T, path string) int {
	t.Helper()
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not on PATH")
	}
	out, err := exec.Command(ffprobe, "-v", "error",
		"-show_entries", "stream=index,codec_name", "-of", "json", path).Output()
	if err != nil {
		t.Skipf("ffprobe cannot read %s: %v", path, err)
	}
	var probe struct {
		Streams []struct {
			Index     int    `json:"index"`
			CodecName string `json:"codec_name"`
		} `json:"streams"`
	}
	if err := json.Unmarshal(out, &probe); err != nil {
		t.Skipf("ffprobe output for %s: %v", path, err)
	}
	for _, s := range probe.Streams {
		if s.CodecName == "hdmv_pgs_subtitle" {
			return s.Index
		}
	}
	t.Skipf("%s has no hdmv_pgs_subtitle stream", path)
	return 0
}

// mkvextractSUP returns mkvextract's own .sup for the fixture's PGS track.
func mkvextractSUP(t *testing.T, path string, trackID int) []byte {
	t.Helper()
	mkvextract, err := exec.LookPath("mkvextract")
	if err != nil {
		mkvextract = "/opt/homebrew/bin/mkvextract"
		if _, serr := os.Stat(mkvextract); serr != nil {
			t.Skip("mkvextract not on PATH")
		}
	}
	out := filepath.Join(t.TempDir(), "oracle.sup")
	args := []string{"tracks", path, strconv.Itoa(trackID) + ":" + out}
	if msg, err := exec.Command(mkvextract, args...).CombinedOutput(); err != nil {
		t.Fatalf("mkvextract: %v: %s", err, msg)
	}
	b, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// TestSubtitlePGSBody pins the 200 response under every prefix: the body is
// byte-identical to mkvextract's track (skipped without the tool), its records
// parse as .sup with the fixture's PTS values and types, the Content-Type is
// application/octet-stream, and the RequestEvent kind is subtitle_pgs.
func TestSubtitlePGSBody(t *testing.T) {
	dir := pgsCorpusDir(t)
	fixture := filepath.Join(dir, pgsFixture)
	oracle := mkvextractSUP(t, fixture, pgsTrackID(t, fixture))
	rig := newAttachmentRig(t, dir)

	for _, prefix := range attachmentPrefixes {
		rec := rig.serve(http.MethodGet, "/"+prefix+"/"+pgsFixture+"/sub-t1.sup", "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d: %s", prefix, rec.Code, rec.Body.String())
		}
		if got := rec.Header().Get("Content-Type"); got != "application/octet-stream" {
			t.Errorf("%s: Content-Type = %q, want application/octet-stream", prefix, got)
		}
		body := rec.Body.Bytes()
		if string(body) != string(oracle) {
			t.Errorf("%s: body differs from mkvextract (%d vs %d bytes)", prefix, len(body), len(oracle))
		}
		segs := parseSUP(t, body)
		// One Matroska block is one display set: all its segments share the
		// block's PTS, DTS is 0, and the six display sets start at the fixture's
		// caption times.
		var pts []uint32
		for i, s := range segs {
			if s.dts != 0 {
				t.Errorf("%s: segment %d DTS = %d, want 0", prefix, i, s.dts)
			}
			if s.typ == 0x16 && (len(pts) == 0 || pts[len(pts)-1] != s.pts) {
				pts = append(pts, s.pts)
			}
			if i > 0 && s.pts < segs[i-1].pts {
				t.Errorf("%s: PTS goes backwards at segment %d (%d after %d)", prefix, i, s.pts, segs[i-1].pts)
			}
		}
		if len(pts) != len(pgsShowTimes) {
			t.Fatalf("%s: %d display sets, want %d (%v)", prefix, len(pts), len(pgsShowTimes), pts)
		}
		for i := range pts {
			if pts[i] != pgsShowTimes[i] {
				t.Errorf("%s: display set %d PTS = %d, want %d", prefix, i, pts[i], pgsShowTimes[i])
			}
		}
		// Every display set ends with an END segment; the fixture's shows start
		// with a PCS and its clears are PCS+WDS+END.
		for i, s := range segs {
			if s.typ != 0x16 && s.typ != 0x14 && s.typ != 0x15 && s.typ != 0x17 && s.typ != 0x80 {
				t.Errorf("%s: segment %d has unknown type %#x", prefix, i, s.typ)
			}
		}
		if last := segs[len(segs)-1]; last.typ != 0x80 {
			t.Errorf("%s: last segment type %#x, want END (0x80)", prefix, last.typ)
		}
	}

	// The body is built on demand from the same blocks, so two requests are
	// byte-identical (nothing is cached or mutated).
	a := rig.serve(http.MethodGet, "/dash/"+pgsFixture+"/sub-t1.sup", "")
	b := rig.serve(http.MethodGet, "/dash/"+pgsFixture+"/sub-t1.sup", "")
	if a.Code != http.StatusOK || b.Code != http.StatusOK || a.Body.String() != b.Body.String() {
		t.Errorf("repeated requests differ (status %d/%d)", a.Code, b.Code)
	}

	if n := len(rig.events); n != len(attachmentPrefixes)+2 {
		t.Fatalf("got %d events, want %d", n, len(attachmentPrefixes)+2)
	}
	for _, ev := range rig.events {
		if ev.Kind != "subtitle_pgs" {
			t.Errorf("event kind %q, want subtitle_pgs", ev.Kind)
		}
	}
}

// TestSubtitlePGSFFmpegDemux decodes the served .sup as a subtitle stream rather
// than as our own record format: ffprobe must accept it with -f sup and report
// one packet per segment, with the fixture's six display-set PTS values in
// order. mkvextract's own .sup gives the same 24 packets with this command.
func TestSubtitlePGSFFmpegDemux(t *testing.T) {
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not on PATH")
	}
	dir := pgsCorpusDir(t)
	rig := newAttachmentRig(t, dir)
	rec := rig.serve(http.MethodGet, "/hls/"+pgsFixture+"/sub-t1.sup", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body.String())
	}
	body := rec.Body.Bytes()
	path := filepath.Join(t.TempDir(), "o.sup")
	if err := os.WriteFile(path, body, 0o644); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command(ffprobe, "-v", "error", "-f", "sup",
		"-show_packets", "-show_entries", "packet=pts", "-of", "csv", path).Output()
	if err != nil {
		t.Fatalf("ffprobe cannot demux the served body: %v", err)
	}
	var pts []uint32
	for _, line := range strings.Split(strings.TrimSpace(string(out)), "\n") {
		if line == "" {
			continue
		}
		fields := strings.Split(line, ",")
		if len(fields) != 2 || fields[0] != "packet" {
			t.Fatalf("ffprobe line %q, want packet,<pts>", line)
		}
		v, err := strconv.ParseUint(fields[1], 10, 32)
		if err != nil {
			t.Fatalf("ffprobe line %q: %v", line, err)
		}
		pts = append(pts, uint32(v))
	}
	if segs := parseSUP(t, body); len(pts) != len(segs) {
		t.Errorf("ffprobe saw %d packets, want %d segments", len(pts), len(segs))
	}
	// One packet per record, so the repeats are the segments of a display set;
	// the distinct PTS values are the caption starts and clears.
	var distinct []uint32
	for _, p := range pts {
		if len(distinct) == 0 || distinct[len(distinct)-1] != p {
			distinct = append(distinct, p)
		}
	}
	if len(distinct) != len(pgsShowTimes) {
		t.Fatalf("ffprobe saw %d distinct PTS values, want %d (%v)", len(distinct), len(pgsShowTimes), distinct)
	}
	for i := range distinct {
		if distinct[i] != pgsShowTimes[i] {
			t.Errorf("ffprobe packet group %d PTS = %d, want %d", i, distinct[i], pgsShowTimes[i])
		}
	}
}

// TestSubtitlePGSRange pins the Range behaviour the .ass route also inherits
// from writeResponse: a byte range is a 206 slice of the same body.
func TestSubtitlePGSRange(t *testing.T) {
	dir := pgsCorpusDir(t)
	rig := newAttachmentRig(t, dir)
	full := rig.serve(http.MethodGet, "/hls/"+pgsFixture+"/sub-t1.sup", "")
	if full.Code != http.StatusOK {
		t.Fatalf("full: status %d: %s", full.Code, full.Body.String())
	}
	rec := rig.serve(http.MethodGet, "/hls/"+pgsFixture+"/sub-t1.sup", "bytes=0-9")
	if rec.Code != http.StatusPartialContent {
		t.Fatalf("range: status %d, want 206", rec.Code)
	}
	want := "bytes 0-9/" + strconv.Itoa(full.Body.Len())
	if got := rec.Header().Get("Content-Range"); got != want {
		t.Errorf("Content-Range = %q, want %q", got, want)
	}
	if got := rec.Body.String(); got != full.Body.String()[:10] {
		t.Errorf("range body = %q, want the first 10 bytes of the full body", got)
	}
}

// TestSubtitlePGS404s: a non-PGS subtitle track, a missing track, a non-Matroska
// container and an MP4 asset are all 404 - the same refusals as the .ass route.
func TestSubtitlePGS404s(t *testing.T) {
	dir := pgsCorpusDir(t)
	rig := newAttachmentRig(t, dir)
	for _, target := range []string{
		"/hls/avc_aac_subs.mkv/sub-t1.sup",  // the SRT track
		"/dash/avc_aac_subs.mkv/sub-t2.sup", // the ASS track
		"/hls/avc_aac_subs.mkv/sub-t9.sup",  // no such subtitle track
		"/hls/avc_aac_pgs.mkv/sub-t2.sup",   // only one subtitle track
		"/hls/avc_aac.mp4/sub-t1.sup",       // MP4 has no embedded subtitle track
		"/dash/avc_aac_pgs.mkv/sub-t0.sup",  // 0 is not a track
	} {
		if rec := rig.serve(http.MethodGet, target, ""); rec.Code != http.StatusNotFound {
			t.Errorf("%s: status %d, want 404 (%s)", target, rec.Code, rec.Body.String())
		}
	}
}

// TestSubtitlePGSAuthorizer runs the Authorizer on the PGS route and honours its
// refusal: the status follows the error class and no bytes are sent.
func TestSubtitlePGSAuthorizer(t *testing.T) {
	dir := pgsCorpusDir(t)
	rig := newAttachmentRig(t, dir)

	rig.authErr = verr.ErrForbidden
	rec := rig.serve(http.MethodGet, "/dash/"+pgsFixture+"/sub-t1.sup", "")
	if rec.Code != http.StatusForbidden {
		t.Errorf("denied: status %d, want 403", rec.Code)
	}
	if strings.Contains(rec.Body.String(), "PG") {
		t.Error("denied: .sup bytes leaked into the response")
	}
	if last := rig.events[len(rig.events)-1]; last.Status != http.StatusForbidden || last.Kind != "subtitle_pgs" || last.Err == nil {
		t.Errorf("denied event = %+v, want status 403, Kind subtitle_pgs, Err set", last)
	}
	if len(rig.authIDs) != 1 || rig.authIDs[0] != pgsFixture {
		t.Errorf("authorizer saw %v, want the fixture id", rig.authIDs)
	}

	rig.authErr = nil
	if rec := rig.serve(http.MethodGet, "/hls/"+pgsFixture+"/sub-t1.sup", ""); rec.Code != http.StatusOK {
		t.Errorf("allowed: status %d, want 200", rec.Code)
	}
}

// TestSubtitlePGSNotInManifests: the PGS route is served beside the manifests,
// never listed in them (the PGS track stays subtitle_image_based there).
func TestSubtitlePGSNotInManifests(t *testing.T) {
	dir := pgsCorpusDir(t)
	rig := newAttachmentRig(t, dir)
	for _, target := range []string{
		"/hls/" + pgsFixture + "/master.m3u8",
		"/hls/" + pgsFixture + "/index.m3u8",
		"/dash/" + pgsFixture + "/manifest.mpd",
	} {
		rec := rig.serve(http.MethodGet, target, "")
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status %d", target, rec.Code)
		}
		if strings.Contains(rec.Body.String(), ".sup") || strings.Contains(rec.Body.String(), "sub-t") {
			t.Errorf("%s lists a raw subtitle URL", target)
		}
	}
}
