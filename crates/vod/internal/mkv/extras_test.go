package mkv

// Tests for the Probe-only extras (task B1): Info strings, Tags, Chapters and
// Attachments. Each file is hand-built with the testEBML helpers from
// probe_fields_test.go; sizedEBML lifts their 126-byte payload limit.

import (
	"bytes"
	"io"
	"testing"
	"time"
)

// sizedEBML wraps payload in one element whose size VInt is the shortest that
// holds it.
func sizedEBML(id uint32, payload []byte) []byte {
	out := testEBMLID(id)
	n := uint64(len(payload))
	w := 1
	for w < 8 && n >= (uint64(1)<<(7*w))-1 {
		w++
	}
	v := n | uint64(1)<<(7*w)
	for i := w - 1; i >= 0; i-- {
		out = append(out, byte(v>>(8*i)))
	}
	return append(out, payload...)
}

// unknownSizeEBML is an element with the all-ones 8-byte size a pipe-written
// Segment carries.
func unknownSizeEBML(id uint32, payload []byte) []byte {
	out := append(testEBMLID(id), 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF)
	return append(out, payload...)
}

// fixed4 is a 4-byte big-endian uint, so a SeekPosition's width does not
// depend on its value and the SeekHead size is known before the offsets are.
func fixed4(v uint64) []byte {
	return []byte{byte(v >> 24), byte(v >> 16), byte(v >> 8), byte(v)}
}

func testUint(id uint32, v uint64) []byte {
	return sizedEBML(id, testEBMLUint(v))
}

// mkvBytes is an EBML header plus a sized Segment around children.
func mkvBytes(children ...[]byte) []byte {
	header := sizedEBML(IDEBML, sizedEBML(0x4282, []byte("matroska")))
	return append(header, sizedEBML(IDSegment, testEBMLConcat(children...))...)
}

func testInfo(extra ...[]byte) []byte {
	parts := append([][]byte{
		testUint(0x2AD7B1, 1000000),
		sizedEBML(IDTitle, []byte("Feature title")),
		sizedEBML(IDMuxingApp, []byte("mux")),
		sizedEBML(IDWritingApp, []byte("write")),
	}, extra...)
	return sizedEBML(IDInfo, testEBMLConcat(parts...))
}

func testTracks() []byte {
	video := sizedEBML(IDTrackEntry, testEBMLConcat(
		testUint(IDTrackNumber, 1),
		testUint(IDTrackUID, 0x1111),
		testUint(IDTrackType, TrackTypeVideo),
	))
	audio := sizedEBML(IDTrackEntry, testEBMLConcat(
		testUint(IDTrackNumber, 2),
		testUint(IDTrackUID, 0x2222),
		testUint(IDTrackType, TrackTypeAudio),
	))
	return sizedEBML(IDTracks, testEBMLConcat(video, audio))
}

func testCluster() []byte {
	return sizedEBML(IDCluster, testUint(IDClusterTimecode, 0))
}

// simpleTag is one SimpleTag holding name, value and nested children.
func simpleTag(name, value string, children ...[]byte) []byte {
	parts := [][]byte{
		sizedEBML(IDTagName, []byte(name)),
		sizedEBML(IDTagString, []byte(value)),
	}
	return sizedEBML(IDSimpleTag, testEBMLConcat(append(parts, children...)...))
}

// testTags has a global tag (no Targets) and a tag on the audio track
// (TagTrackUID 0x2222 is TrackNumber 2) with one nested SimpleTag.
func testTags() []byte {
	global := sizedEBML(IDTag, testEBMLConcat(
		sizedEBML(IDTargets, nil),
		simpleTag("ARTIST", "vod corpus"),
	))
	audio := sizedEBML(IDTag, testEBMLConcat(
		sizedEBML(IDTargets, sizedEBML(IDTagTrackUID, testEBMLUint(0x2222))),
		simpleTag("COMMENT", "per-stream", simpleTag("PARENT", "p", simpleTag("CHILD", "c"))),
	))
	return sizedEBML(IDTags, testEBMLConcat(global, audio))
}

// testChapters has two editions: edition 1 has a chapter with a child and
// a German display after the first (ignored); edition 2 has a hidden chapter.
func testChapters() []byte {
	child := sizedEBML(IDChapterAtom, testEBMLConcat(
		testUint(IDChapterUID, 2),
		testUint(IDChapterStart, 1000000000),
		testUint(IDChapterEnd, 2000000000),
		sizedEBML(IDChapterDisplay, testEBMLConcat(
			sizedEBML(IDChapString, []byte("Sub")),
		)),
	))
	first := sizedEBML(IDChapterAtom, testEBMLConcat(
		testUint(IDChapterUID, 1),
		testUint(IDChapterStart, 0),
		testUint(IDChapterEnd, 5000000000),
		sizedEBML(IDChapterDisplay, testEBMLConcat(
			sizedEBML(IDChapString, []byte("Intro")),
			sizedEBML(IDChapLanguage, []byte("eng")),
		)),
		sizedEBML(IDChapterDisplay, sizedEBML(IDChapString, []byte("ignored second display"))),
		child,
	))
	edition1 := sizedEBML(IDEditionEntry, first)
	hidden := sizedEBML(IDChapterAtom, testEBMLConcat(
		testUint(IDChapterUID, 3),
		testUint(IDChapterStart, 6000000000),
		testUint(IDChapterEnd, 7000000000),
		testUint(IDChapterHidden, 1),
		sizedEBML(IDChapterDisplay, sizedEBML(IDChapString, []byte("Other"))),
	))
	edition2 := sizedEBML(IDEditionEntry, hidden)
	return sizedEBML(IDChapters, testEBMLConcat(edition1, edition2))
}

// attachedFile is one AttachedFile; data is the FileData payload.
func attachedFile(name, mime, desc string, data []byte) []byte {
	parts := [][]byte{
		sizedEBML(IDFileName, []byte(name)),
		sizedEBML(IDFileMediaType, []byte(mime)),
		sizedEBML(IDFileData, data),
		testUint(0x46AE, 7),
	}
	if desc != "" {
		parts = append(parts, sizedEBML(IDFileDescription, []byte(desc)))
	}
	return sizedEBML(IDAttachedFile, testEBMLConcat(parts...))
}

func testAttachments() []byte {
	return sizedEBML(IDAttachments, testEBMLConcat(
		attachedFile("cover.jpg", "image/jpeg", "front", make([]byte, 225)),
		attachedFile("tiny.ttf", "font/ttf", "", make([]byte, 1024)),
	))
}

// richParts selects which sections a file carries and which of the optional
// ones its SeekHead names.
type richParts struct {
	tags, chapters, attachments []byte // nil: section absent
	seek                        map[uint32]bool
	noSeekHead                  bool
	bogusSeek                   bool // SeekHead names the optional sections at offset 0
}

// richFile is richChildren in a sized Segment.
func richFile(p richParts) []byte {
	return mkvBytes(richChildren(p))
}

// richChildren is the Segment payload: SeekHead (Info, Tracks and the seeked
// optional sections), Info, Tracks, Cluster, then the optional sections in
// that order. Seek positions are segment-relative, as in real files.
func richChildren(p richParts) []byte {
	type section struct {
		id   uint32
		body []byte
	}
	secs := []section{{IDInfo, testInfo()}, {IDTracks, testTracks()}, {IDCluster, testCluster()}}
	if p.chapters != nil {
		secs = append(secs, section{IDChapters, p.chapters})
	}
	if p.tags != nil {
		secs = append(secs, section{IDTags, p.tags})
	}
	if p.attachments != nil {
		secs = append(secs, section{IDAttachments, p.attachments})
	}
	seekhead := func(at map[uint32]uint64) []byte {
		var entries [][]byte
		for _, s := range secs {
			if s.id == IDCluster || (p.noSeekHead) {
				continue
			}
			optional := s.id == IDChapters || s.id == IDTags || s.id == IDAttachments
			if optional && !p.seek[s.id] {
				continue
			}
			entries = append(entries, sizedEBML(IDSeekEntry, testEBMLConcat(
				testUint(IDSeekID, uint64(s.id)),
				sizedEBML(IDSeekPosition, fixed4(at[s.id])),
			)))
		}
		if p.noSeekHead {
			return nil
		}
		return sizedEBML(IDSeekHead, testEBMLConcat(entries...))
	}
	// Pass one measures the SeekHead (its size does not depend on the values).
	zero := map[uint32]uint64{}
	for _, s := range secs {
		zero[s.id] = 0
	}
	head := seekhead(zero)
	at := map[uint32]uint64{}
	off := uint64(len(head))
	for _, s := range secs {
		at[s.id] = off
		off += uint64(len(s.body))
	}
	if p.bogusSeek {
		for _, s := range secs {
			if s.id == IDChapters || s.id == IDTags || s.id == IDAttachments {
				at[s.id] = 0
			}
		}
	}
	out := append([]byte(nil), seekhead(at)...)
	for _, s := range secs {
		out = append(out, s.body...)
	}
	return out
}

// countingReaderAt records every range read, so a test can assert which file
// bytes Probe touched.
type countingReaderAt struct {
	data  []byte
	read  int64
	spans [][2]int64
}

func (c *countingReaderAt) ReadAt(p []byte, off int64) (int, error) {
	if off >= int64(len(c.data)) {
		return 0, io.EOF
	}
	n := copy(p, c.data[off:])
	c.read += int64(n)
	c.spans = append(c.spans, [2]int64{off, off + int64(n)})
	if n < len(p) {
		return n, io.EOF
	}
	return n, nil
}

func readExtraBytes(data []byte) *Extra {
	return ReadExtra(bytes.NewReader(data), int64(len(data)))
}

// checkRichExtra asserts every field of the fixture richFile was built from.
func checkRichExtra(t *testing.T, x *Extra) {
	t.Helper()
	if x.Title != "Feature title" || x.MuxingApp != "mux" || x.WritingApp != "write" {
		t.Errorf("Info strings = %q/%q/%q", x.Title, x.MuxingApp, x.WritingApp)
	}
	if !x.DateUTC.IsZero() {
		t.Errorf("DateUTC = %v, want zero (Info has none)", x.DateUTC)
	}
	if len(x.Tags) != 2 {
		t.Fatalf("tags = %d, want 2", len(x.Tags))
	}
	global := x.Tags[0]
	if global.TrackNumber != 0 || global.TargetTypeValue != 50 || len(global.Items) != 1 ||
		global.Items[0].Name != "ARTIST" || global.Items[0].Value != "vod corpus" || !global.Items[0].Default {
		t.Errorf("global tag = %+v, want ARTIST=vod corpus at target 50", global)
	}
	audio := x.Tags[1]
	if audio.TrackNumber != 2 || audio.TargetTypeValue != 50 || len(audio.Items) != 1 {
		t.Fatalf("audio tag = %+v, want TrackNumber 2 with one item", audio)
	}
	comment := audio.Items[0]
	if comment.Name != "COMMENT" || comment.Value != "per-stream" || len(comment.Children) != 1 {
		t.Fatalf("COMMENT = %+v", comment)
	}
	parent := comment.Children[0]
	if parent.Name != "PARENT" || len(parent.Children) != 1 || parent.Children[0].Name != "CHILD" ||
		parent.Children[0].Value != "c" {
		t.Errorf("nested tags = %+v", parent)
	}
	if len(x.Chapters) != 2 {
		t.Fatalf("chapters = %d, want 2 top-level", len(x.Chapters))
	}
	c1 := x.Chapters[0]
	if c1.Edition != 1 || c1.UID != 1 || c1.StartMS != 0 || c1.EndMS != 5000 || c1.Title != "Intro" ||
		c1.Language != "eng" || c1.Hidden {
		t.Errorf("chapter 1 = %+v", c1)
	}
	if len(c1.Children) != 1 || c1.Children[0].Title != "Sub" || c1.Children[0].StartMS != 1000 ||
		c1.Children[0].EndMS != 2000 || c1.Children[0].Edition != 1 {
		t.Errorf("chapter 1 child = %+v", c1.Children)
	}
	c2 := x.Chapters[1]
	if c2.Edition != 2 || c2.StartMS != 6000 || c2.Title != "Other" || !c2.Hidden {
		t.Errorf("chapter 2 = %+v, want edition 2, hidden", c2)
	}
	if len(x.Attachments) != 2 {
		t.Fatalf("attachments = %d, want 2", len(x.Attachments))
	}
	a0, a1 := x.Attachments[0], x.Attachments[1]
	if a0.Index != 0 || a0.Name != "cover.jpg" || a0.MimeType != "image/jpeg" || a0.Description != "front" ||
		a0.SizeBytes != 225 {
		t.Errorf("attachment 0 = %+v", a0)
	}
	if a1.Index != 1 || a1.Name != "tiny.ttf" || a1.MimeType != "font/ttf" || a1.SizeBytes != 1024 {
		t.Errorf("attachment 1 = %+v", a1)
	}
}

// The whole file with every section named in the SeekHead.
func TestExtraFullFile(t *testing.T) {
	data := richFile(richParts{
		tags: testTags(), chapters: testChapters(), attachments: testAttachments(),
		seek: map[uint32]bool{IDTags: true, IDChapters: true, IDAttachments: true},
	})
	checkRichExtra(t, readExtraBytes(data))
}

// A SeekHead that omits Tags, Chapters and Attachments still finds them by the
// fallback walk over the Segment's top-level children.
func TestExtraFallbackWalkFindsUnseekedSections(t *testing.T) {
	data := richFile(richParts{
		tags: testTags(), chapters: testChapters(), attachments: testAttachments(),
	})
	checkRichExtra(t, readExtraBytes(data))
}

// Without any SeekHead the walk alone finds everything.
func TestExtraNoSeekHead(t *testing.T) {
	data := richFile(richParts{
		tags: testTags(), chapters: testChapters(), attachments: testAttachments(),
		noSeekHead: true,
	})
	checkRichExtra(t, readExtraBytes(data))
}

// A SeekHead entry that points at the wrong element is not trusted: the walk
// finds the section instead.
func TestExtraBogusSeekEntryFallsBack(t *testing.T) {
	data := richFile(richParts{
		tags: testTags(), chapters: testChapters(), attachments: testAttachments(),
		seek:      map[uint32]bool{IDTags: true, IDChapters: true, IDAttachments: true},
		bogusSeek: true,
	})
	checkRichExtra(t, readExtraBytes(data))
}

// The Segment size is unknown (pipe-written file): the Segment runs to the end
// of the bytes, and the sections are still found.
func TestExtraUnknownSegmentSize(t *testing.T) {
	header := sizedEBML(IDEBML, sizedEBML(0x4282, []byte("matroska")))
	data := append(header, unknownSizeEBML(IDSegment, richChildren(richParts{
		tags: testTags(), chapters: testChapters(), attachments: testAttachments(),
		seek: map[uint32]bool{IDTags: true, IDChapters: true, IDAttachments: true},
	}))...)
	checkRichExtra(t, readExtraBytes(data))
}

func TestExtraNotMatroskaIsEmpty(t *testing.T) {
	for _, data := range [][]byte{
		nil,
		[]byte("not an ebml file at all"),
		sizedEBML(0x66, []byte("mp4-ish")),
	} {
		x := readExtraBytes(data)
		if x == nil || x.Title != "" || len(x.Tags) != 0 || len(x.Chapters) != 0 || len(x.Attachments) != 0 {
			t.Errorf("ReadExtra(%q) = %+v, want empty", data, x)
		}
	}
}

func TestExtraDateUTC(t *testing.T) {
	// 86400 s after 2001-01-01 (one day), in nanoseconds, as an 8-byte int.
	ns := uint64(86400) * 1000000000
	date := sizedEBML(IDDateUTC, []byte{byte(ns >> 56), byte(ns >> 48), byte(ns >> 40), byte(ns >> 32),
		byte(ns >> 24), byte(ns >> 16), byte(ns >> 8), byte(ns)})
	x := readExtraBytes(mkvBytes(testInfo(date), testTracks(), testCluster()))
	want := time.Date(2001, time.January, 2, 0, 0, 0, 0, time.UTC)
	if !x.DateUTC.Equal(want) {
		t.Errorf("DateUTC = %v, want %v", x.DateUTC, want)
	}
}

// A tag that targets a track UID missing from Tracks is dropped, not filed
// under TrackNumber 0 (which means whole file).
func TestExtraTagWithUnknownTrackIsDropped(t *testing.T) {
	orphan := sizedEBML(IDTag, testEBMLConcat(
		sizedEBML(IDTargets, sizedEBML(IDTagTrackUID, testEBMLUint(0x9999))),
		simpleTag("LANGUAGE_NOTE", "lost"),
	))
	data := richFile(richParts{
		tags: sizedEBML(IDTags, testEBMLConcat(orphan)),
		seek: map[uint32]bool{IDTags: true},
	})
	x := readExtraBytes(data)
	if len(x.Tags) != 0 {
		t.Errorf("tags = %+v, want the orphan dropped", x.Tags)
	}
}

// A Chapters section cut short by the end of the file is dropped whole; Info
// and Tracks still parse. Chapters is the last element, so the cut lands in
// its payload.
func TestExtraTruncatedChaptersDropped(t *testing.T) {
	data := richFile(richParts{
		chapters: testChapters(),
		seek:     map[uint32]bool{IDChapters: true},
	})
	x := readExtraBytes(data[:len(data)-40])
	if x.Title != "Feature title" {
		t.Errorf("Title = %q after a truncated Chapters, want the Info string", x.Title)
	}
	if len(x.Chapters) != 0 {
		t.Errorf("chapters = %+v, want the truncated section dropped", x.Chapters)
	}
}

// A Tags section that is not EBML is dropped; nothing else is lost.
func TestExtraGarbageTagsDropped(t *testing.T) {
	garbage := sizedEBML(IDTags, []byte{0x00, 0x00, 0x00, 0x00})
	data := richFile(richParts{
		tags: garbage, chapters: testChapters(), attachments: testAttachments(),
		seek: map[uint32]bool{IDTags: true, IDChapters: true, IDAttachments: true},
	})
	x := readExtraBytes(data)
	if len(x.Tags) != 0 {
		t.Errorf("tags = %+v, want the garbage section dropped", x.Tags)
	}
	if len(x.Chapters) != 2 || len(x.Attachments) != 2 {
		t.Errorf("chapters/attachments = %d/%d, want 2/2", len(x.Chapters), len(x.Attachments))
	}
	if x.Title != "Feature title" {
		t.Errorf("Title = %q, want the Info string", x.Title)
	}
}

// An attachment's FileData is never read: the counting reader sees no byte of
// the 8 MiB payload, and the bytes read stay small.
func TestExtraAttachmentsHeaderOnly(t *testing.T) {
	const size = 8 << 20
	payload := make([]byte, size)
	for i := range payload {
		payload[i] = 0xAB
	}
	atts := sizedEBML(IDAttachments, attachedFile("big.bin", "application/octet-stream", "", payload))
	data := richFile(richParts{
		attachments: atts,
		seek:        map[uint32]bool{IDAttachments: true},
	})
	dataOff := int64(bytes.Index(data, payload))
	if dataOff < 0 {
		t.Fatal("payload not found in the built file")
	}
	dataEnd := dataOff + size

	c := &countingReaderAt{data: data}
	x := ReadExtra(c, int64(len(data)))
	if len(x.Attachments) != 1 {
		t.Fatalf("attachments = %d, want 1", len(x.Attachments))
	}
	a := x.Attachments[0]
	if a.SizeBytes != size || a.Offset != dataOff {
		t.Errorf("attachment = size %d offset %d, want size %d offset %d", a.SizeBytes, a.Offset, size, dataOff)
	}
	for _, s := range c.spans {
		if s[0] < dataEnd && dataOff < s[1] {
			t.Fatalf("read [%d,%d) overlaps the FileData payload [%d,%d)", s[0], s[1], dataOff, dataEnd)
		}
	}
	if c.read > 4096 {
		t.Errorf("ReadExtra read %d bytes of a %d-byte file, want headers and small strings only", c.read, len(data))
	}
}

// Caps: exceeding one truncates and keeps going, never fails.

func TestExtraCapSimpleTags(t *testing.T) {
	var items [][]byte
	for i := 0; i < 10001; i++ {
		items = append(items, simpleTag("N", "v"))
	}
	tag := sizedEBML(IDTag, testEBMLConcat(append([][]byte{sizedEBML(IDTargets, nil)}, items...)...))
	x := readExtraBytes(richFile(richParts{tags: sizedEBML(IDTags, tag), seek: map[uint32]bool{IDTags: true}}))
	if len(x.Tags) != 1 || len(x.Tags[0].Items) != 10000 {
		t.Fatalf("tags = %+v, want one tag with the cap of 10000 items", x.Tags)
	}
}

func TestExtraCapChapters(t *testing.T) {
	var atoms [][]byte
	for i := 0; i < 10001; i++ {
		atoms = append(atoms, sizedEBML(IDChapterAtom, testUint(IDChapterUID, uint64(i+1))))
	}
	x := readExtraBytes(richFile(richParts{
		chapters: sizedEBML(IDChapters, sizedEBML(IDEditionEntry, testEBMLConcat(atoms...))),
		seek:     map[uint32]bool{IDChapters: true},
	}))
	if len(x.Chapters) != 10000 {
		t.Errorf("chapters = %d, want the cap of 10000", len(x.Chapters))
	}
}

func TestExtraCapAttachments(t *testing.T) {
	var files [][]byte
	for i := 0; i < 1001; i++ {
		files = append(files, attachedFile("a", "x/y", "", nil))
	}
	x := readExtraBytes(richFile(richParts{
		attachments: sizedEBML(IDAttachments, testEBMLConcat(files...)),
		seek:        map[uint32]bool{IDAttachments: true},
	}))
	if len(x.Attachments) != 1000 {
		t.Errorf("attachments = %d, want the cap of 1000", len(x.Attachments))
	}
}

func TestExtraCapString(t *testing.T) {
	long := bytes.Repeat([]byte("a"), 100000)
	tag := sizedEBML(IDTag, testEBMLConcat(sizedEBML(IDTargets, nil), simpleTag("LONG", string(long))))
	x := readExtraBytes(richFile(richParts{tags: sizedEBML(IDTags, tag), seek: map[uint32]bool{IDTags: true}}))
	if len(x.Tags) != 1 || len(x.Tags[0].Items) != 1 || len(x.Tags[0].Items[0].Value) != 64<<10 {
		t.Fatalf("tags = %+v, want one value cut to the 64 KiB cap", x.Tags)
	}
}

func TestExtraCapDepth(t *testing.T) {
	// Ten levels of nesting; only eight may survive.
	inner := simpleTag("L10", "v")
	for lvl := 9; lvl >= 1; lvl-- {
		inner = simpleTag("L"+string(rune('0'+lvl)), "v", inner)
	}
	tag := sizedEBML(IDTag, testEBMLConcat(sizedEBML(IDTargets, nil), inner))
	x := readExtraBytes(richFile(richParts{tags: sizedEBML(IDTags, tag), seek: map[uint32]bool{IDTags: true}}))
	if len(x.Tags) != 1 {
		t.Fatalf("tags = %+v, want one tag", x.Tags)
	}
	depth := 0
	cur := x.Tags[0].Items
	for len(cur) > 0 {
		depth++
		cur = cur[0].Children
	}
	if depth != 8 {
		t.Errorf("nesting depth = %d, want 8", depth)
	}
}

// A Tags section over 16 MiB is read up to the cap: the tag before the cut is
// kept, and the element that straddles the cut is dropped.
func TestExtraCapSectionTruncates(t *testing.T) {
	before := sizedEBML(IDTag, testEBMLConcat(sizedEBML(IDTargets, nil), simpleTag("BEFORE", "1")))
	pad := sizedEBML(0xEC, make([]byte, 17<<20)) // Void, larger than the cap
	after := sizedEBML(IDTag, testEBMLConcat(sizedEBML(IDTargets, nil), simpleTag("AFTER", "2")))
	x := readExtraBytes(richFile(richParts{
		tags: sizedEBML(IDTags, testEBMLConcat(before, pad, after)),
		seek: map[uint32]bool{IDTags: true},
	}))
	if len(x.Tags) != 1 || x.Tags[0].Items[0].Name != "BEFORE" {
		t.Errorf("tags = %+v, want only the tag before the 16 MiB cut", x.Tags)
	}
}

// The fallback walk stops after the element cap, so a Tags section behind
// 100001 top-level elements is not reached and nothing fails.
func TestExtraWalkElementCap(t *testing.T) {
	var voids [][]byte
	for i := 0; i < 100001; i++ {
		voids = append(voids, sizedEBML(0xEC, nil))
	}
	head := []byte(nil)
	for _, v := range voids {
		head = append(head, v...)
	}
	data := mkvBytes(testInfo(), testTracks(), head, sizedEBML(IDTags, testEBMLConcat(
		sizedEBML(IDTag, testEBMLConcat(sizedEBML(IDTargets, nil), simpleTag("LATE", "x"))),
	)))
	x := readExtraBytes(data)
	if x.Title != "Feature title" {
		t.Errorf("Title = %q, want the Info string", x.Title)
	}
	if len(x.Tags) != 0 {
		t.Errorf("tags = %d, want the walk to stop at the element cap", len(x.Tags))
	}
}
