package mkv

// Probe-only Matroska metadata (task B1): the Info strings, Tags, Chapters and
// Attachments. These sections are read by Probe alone. The serving path never
// calls ReadExtra, and nothing here is stored in the index blob or the cache.
//
// Reads are bounded. Element headers are read 12 bytes at a time, so the walks
// never touch a payload they do not parse. Attachment payloads are never read
// at all: FileData is located by its header and its size is recorded. Each
// other section is read whole, up to extraSectionLimit.
//
// A corrupt or truncated section contributes nothing and never fails the
// caller. A section cut at the limit keeps whatever parsed before the cut.

import (
	"errors"
	"io"
	"math"
	"math/bits"
	"time"
	"unicode/utf8"

	"github.com/kownip/vod/internal/ebml"
)

// Extra is the Matroska metadata Probe reports beyond the tracks (task B1):
// the Info strings, Tags, Chapters and Attachments. Its shape mirrors the
// public DTOs in api_types.go, which the root package converts into.
type Extra struct {
	Title, MuxingApp, WritingApp string
	DateUTC                      time.Time // zero when Info has no DateUTC
	Tags                         []Tag
	Chapters                     []Chapter
	Attachments                  []Attachment
}

// Tag is one Tags/Tag element. TrackNumber is the Matroska TrackNumber the
// tag targets, 0 when it targets the whole file (or a chapter, edition or
// attachment, which TargetTypeValue tells apart).
type Tag struct {
	TargetType      string
	TargetTypeValue int
	TrackNumber     int
	Items           []SimpleTag
}

// SimpleTag is one SimpleTag, with its nested children.
type SimpleTag struct {
	Name, Value, Language string
	Default               bool
	Children              []SimpleTag
}

// Chapter is one ChapterAtom. Edition is the 1-based ordinal of its
// EditionEntry; Title and Language come from its first ChapterDisplay.
type Chapter struct {
	Edition         int
	UID             uint64
	StartMS, EndMS  uint64
	Title, Language string
	Hidden          bool
	Children        []Chapter
}

// Attachment is one AttachedFile with a FileData payload. Index is its
// position in Extra.Attachments; Offset is the absolute file offset of the
// payload, which is never read by ReadExtra.
type Attachment struct {
	Index                       int
	Name, MimeType, Description string
	SizeBytes                   int64
	Offset                      int64
}

// Caps for the extras (task B1). Exceeding one truncates and parsing goes on;
// none of them is an error.
const (
	extraSectionLimit   = 16 << 20 // bytes read per section payload
	extraMaxSimpleTags  = 10000
	extraMaxChapters    = 10000
	extraMaxAttachments = 1000
	extraMaxString      = 64 << 10 // bytes kept per string value
	extraMaxDepth       = 8        // nesting levels of SimpleTag and ChapterAtom
	extraMaxElements    = 100000   // element headers visited per ReadExtra
)

// maxHeaderLen is the longest element header: a 4-byte id and an 8-byte size.
const maxHeaderLen = 12

// extraDateEpoch is the origin of Matroska DateUTC: 2001-01-01T00:00:00 UTC.
var extraDateEpoch = time.Date(2001, time.January, 1, 0, 0, 0, 0, time.UTC)

// errExtra is a malformed or truncated element, or the element cap. The
// reader that hits it drops the section it was in.
var errExtra = errors.New("mkv: extras: malformed or truncated element")

// ReadExtra reads the Probe-only sections of the Matroska file r of the given
// size. It never fails: a section that is missing, truncated or corrupt
// contributes nothing and the rest is still returned. A file that is not
// Matroska yields an empty Extra.
//
// The SeekHead names Tags, Chapters and Attachments by Segment-relative
// position. An entry is used only when the element at that position has the
// id it names, so a SeekHead that omits a section, or points at the wrong
// place, falls back to a walk over the Segment's top-level children.
func ReadExtra(r io.ReaderAt, size int64) *Extra {
	ex := &Extra{}
	x := &extraReader{r: r, size: size}
	start, end, ok := x.segment()
	if !ok {
		return ex
	}
	x.scope = end

	// Info, Tracks and SeekHead come before the first Cluster in any file this
	// reader is for, so this walk stops there.
	top := x.children(start, end, map[uint32]bool{IDSeekHead: true, IDInfo: true, IDTracks: true}, true)
	if h, ok := top[IDInfo]; ok {
		x.info(h, ex)
	}
	var tracks map[uint64]int
	if h, ok := top[IDTracks]; ok {
		tracks = x.trackNumbers(h)
	}

	found := map[uint32]elemHdr{}
	if h, ok := top[IDSeekHead]; ok {
		for id, pos := range x.seekHead(h, start) {
			if eh, err := x.header(pos, end); err == nil && eh.id == id {
				found[id] = eh
			}
		}
	}
	missing := map[uint32]bool{}
	for _, id := range []uint32{IDTags, IDChapters, IDAttachments} {
		if _, ok := found[id]; !ok {
			missing[id] = true
		}
	}
	if len(missing) > 0 {
		for id, h := range x.children(start, end, missing, false) {
			found[id] = h
		}
	}

	if h, ok := found[IDTags]; ok {
		ex.Tags = x.tags(h, tracks)
	}
	if h, ok := found[IDChapters]; ok {
		ex.Chapters = x.chapters(h)
	}
	if h, ok := found[IDAttachments]; ok {
		ex.Attachments = x.attachments(h)
	}
	return ex
}

// extraReader reads element headers and bounded payloads from a file.
type extraReader struct {
	r      io.ReaderAt
	size   int64
	scope  int64 // end of the Segment: section payloads must fit inside it
	visits int   // element headers read, capped at extraMaxElements
}

// elemHdr is one element: its id, its payload position and its size. For an
// unknown size, end is the end of the scope the header was read in.
type elemHdr struct {
	id      uint32
	off     int64 // payload start
	size    int64
	end     int64 // payload end
	unknown bool
}

// fits reports whether the element ends inside limit. An unknown-size element
// always fits: it ends where its scope does.
func (h elemHdr) fits(limit int64) bool {
	return h.unknown || h.end <= limit
}

// read returns n bytes at off, or an error when they are not all there.
func (x *extraReader) read(off, n int64) ([]byte, error) {
	if off < 0 || n < 0 || off+n > x.size {
		return nil, errExtra
	}
	buf := make([]byte, n)
	m, err := x.r.ReadAt(buf, off)
	if m == len(buf) {
		return buf, nil
	}
	if err == nil {
		err = errExtra
	}
	return nil, err
}

// visit counts one element header against the cap and rejects an offset
// outside its scope.
func (x *extraReader) visit(off, limit int64) error {
	x.visits++
	if x.visits > extraMaxElements || off < 0 || off >= limit {
		return errExtra
	}
	return nil
}

// header reads the element header at off, inside a scope that ends at limit,
// in one read of up to 12 bytes. That read can run past the header into the
// payload, so it is used only where the payload is small or is walked anyway
// (the top-level walk). The payload is not read, and a known size is not
// checked against limit: the caller decides with fits.
func (x *extraReader) header(off, limit int64) (elemHdr, error) {
	if err := x.visit(off, limit); err != nil {
		return elemHdr{}, err
	}
	buf, err := x.read(off, min(int64(maxHeaderLen), limit-off))
	if err != nil {
		return elemHdr{}, err
	}
	return parseHeader(off, buf, limit)
}

// exactHeader reads the element header at off with reads that cover the
// header and nothing after it. The attachment walk uses it, because a
// FileData header read in one go would also read the start of its payload.
// It costs up to three small reads.
func (x *extraReader) exactHeader(off, limit int64) (elemHdr, error) {
	if err := x.visit(off, limit); err != nil {
		return elemHdr{}, err
	}
	first, err := x.read(off, 1)
	if err != nil {
		return elemHdr{}, err
	}
	idLen := int64(bits.LeadingZeros8(first[0])) + 1 // a VInt's length: its leading zeros + 1
	if idLen > 4 {
		return elemHdr{}, errExtra
	}
	mid, err := x.read(off+1, idLen) // the rest of the id, then the first size byte
	if err != nil {
		return elemHdr{}, err
	}
	sizeLen := int64(bits.LeadingZeros8(mid[idLen-1])) + 1
	if sizeLen > 8 {
		return elemHdr{}, errExtra
	}
	tail, err := x.read(off+1+idLen, sizeLen-1)
	if err != nil {
		return elemHdr{}, err
	}
	buf := append(append([]byte{first[0]}, mid...), tail...)
	return parseHeader(off, buf, limit)
}

// parseHeader decodes an element header that starts at off.
func parseHeader(off int64, buf []byte, limit int64) (elemHdr, error) {
	eh, err := ebml.ReadElementHeader(buf)
	if err != nil {
		return elemHdr{}, err
	}
	h := elemHdr{id: eh.ID, off: off + int64(eh.Len), unknown: eh.Unknown}
	if eh.Unknown {
		h.end = limit
	} else {
		h.size = int64(eh.Size)
		h.end = h.off + h.size
	}
	return h, nil
}

// payload reads the payload of h, which must fit in the Segment. A payload
// over extraSectionLimit is cut to the limit and reported truncated.
func (x *extraReader) payload(h elemHdr) (buf []byte, truncated bool, err error) {
	if h.unknown || h.end > x.scope {
		return nil, false, errExtra
	}
	n := h.size
	if n > extraSectionLimit {
		n, truncated = extraSectionLimit, true
	}
	buf, err = x.read(h.off, n)
	return buf, truncated, err
}

// text reads a string element, at most extraMaxString bytes of it.
func (x *extraReader) text(h elemHdr) (string, error) {
	if h.unknown {
		return "", errExtra
	}
	buf, err := x.read(h.off, min(h.size, extraMaxString))
	if err != nil {
		return "", err
	}
	return trimText(buf), nil
}

// trimText is the value of a string element. Matroska strings may be padded
// with trailing NULs, which are dropped. The value is cut to extraMaxString
// bytes, backing off to a rune boundary.
func trimText(b []byte) string {
	for len(b) > 0 && b[len(b)-1] == 0 {
		b = b[:len(b)-1]
	}
	if len(b) > extraMaxString {
		cut := extraMaxString
		for cut > 0 && !utf8.RuneStart(b[cut]) {
			cut--
		}
		b = b[:cut]
	}
	return string(b)
}

// parseEach runs specs over a whole section payload. A payload cut at the
// section limit is expected to end in a malformed element, so what parsed
// before the cut is kept. Any other error is returned and drops the section.
func parseEach(buf []byte, truncated bool, specs []*ebml.Spec) error {
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	err := c.ParseMaster(specs)
	if err != nil && truncated {
		return nil
	}
	return err
}

// segment locates the Segment payload, [start, end). An unknown size runs to
// the end of the file, and a size past the end is clipped to it.
func (x *extraReader) segment() (start, end int64, ok bool) {
	eb, err := x.header(0, x.size)
	if err != nil || eb.id != IDEBML || !eb.fits(x.size) {
		return 0, 0, false
	}
	seg, err := x.header(eb.end, x.size)
	if err != nil || seg.id != IDSegment {
		return 0, 0, false
	}
	end = seg.end
	if seg.unknown || end > x.size {
		end = x.size
	}
	return seg.off, end, true
}

// children returns the first elements of the scope [start, end) whose ids are
// in want, reading headers only. It stops when every wanted id is found, at
// the first Cluster when stopAtCluster is set, at an element that does not
// fit, and at the element cap.
func (x *extraReader) children(start, end int64, want map[uint32]bool, stopAtCluster bool) map[uint32]elemHdr {
	found := map[uint32]elemHdr{}
	for off := start; off < end && len(found) < len(want); {
		h, err := x.header(off, end)
		if err != nil || !h.fits(end) {
			break
		}
		if want[h.id] {
			found[h.id] = h
		}
		if (stopAtCluster && h.id == IDCluster) || h.unknown {
			break
		}
		off = h.end
	}
	return found
}

// seekHead maps the SeekHead entries for Tags, Chapters and Attachments to
// their absolute file positions. The positions are not trusted yet.
func (x *extraReader) seekHead(h elemHdr, segStart int64) map[uint32]int64 {
	buf, truncated, err := x.payload(h)
	if err != nil {
		return nil
	}
	out := map[uint32]int64{}
	var id, pos uint64
	entry := func(c *ebml.Cursor, end int) error {
		id, pos = 0, 0
		err := c.ParseMaster([]*ebml.Spec{
			{ID: IDSeekID, Type: ebml.TypeUint, Set: func(v ebml.Value) { id = v.Uint }},
			{ID: IDSeekPosition, Type: ebml.TypeUint, Set: func(v ebml.Value) { pos = v.Uint }},
		})
		if err != nil {
			return err
		}
		if id > math.MaxUint32 {
			return nil
		}
		switch uint32(id) {
		case IDTags, IDChapters, IDAttachments:
			out[uint32(id)] = segStart + int64(pos)
		}
		return nil
	}
	if parseEach(buf, truncated, []*ebml.Spec{{ID: IDSeekEntry, Type: ebml.TypeCustom, Custom: entry}}) != nil {
		return nil
	}
	return out
}

// info reads the Info strings and DateUTC. A corrupt Info drops all of them.
func (x *extraReader) info(h elemHdr, ex *Extra) {
	buf, truncated, err := x.payload(h)
	if err != nil {
		return
	}
	var title, muxing, writing string
	var date time.Time
	specs := []*ebml.Spec{
		{ID: IDTitle, Type: ebml.TypeString, Set: func(v ebml.Value) { title = trimText(v.Str) }},
		{ID: IDMuxingApp, Type: ebml.TypeString, Set: func(v ebml.Value) { muxing = trimText(v.Str) }},
		{ID: IDWritingApp, Type: ebml.TypeString, Set: func(v ebml.Value) { writing = trimText(v.Str) }},
		{ID: IDDateUTC, Type: ebml.TypeBinary, Set: func(v ebml.Value) { date = dateUTC(v.Str) }},
	}
	if parseEach(buf, truncated, specs) != nil {
		return
	}
	ex.Title, ex.MuxingApp, ex.WritingApp, ex.DateUTC = title, muxing, writing, date
}

// dateUTC decodes a DateUTC: a signed big-endian integer of nanoseconds since
// 2001-01-01 UTC. Any length other than 1 to 8 bytes is absent.
func dateUTC(b []byte) time.Time {
	if len(b) == 0 || len(b) > 8 {
		return time.Time{}
	}
	var u uint64
	for _, c := range b {
		u = u<<8 | uint64(c)
	}
	if b[0]&0x80 != 0 && len(b) < 8 {
		u |= ^uint64(0) << (8 * len(b))
	}
	return extraDateEpoch.Add(time.Duration(int64(u)))
}

// trackNumbers maps each TrackUID to its TrackNumber. Tags name tracks by UID.
func (x *extraReader) trackNumbers(h elemHdr) map[uint64]int {
	buf, truncated, err := x.payload(h)
	if err != nil {
		return nil
	}
	out := map[uint64]int{}
	var num, uid uint64
	entry := func(c *ebml.Cursor, end int) error {
		num, uid = 0, 0
		err := c.ParseMaster([]*ebml.Spec{
			{ID: IDTrackNumber, Type: ebml.TypeUint, Set: func(v ebml.Value) { num = v.Uint }},
			{ID: IDTrackUID, Type: ebml.TypeUint, Set: func(v ebml.Value) { uid = v.Uint }},
		})
		if err != nil {
			return err
		}
		if num != 0 && uid != 0 {
			out[uid] = int(num)
		}
		return nil
	}
	if parseEach(buf, truncated, []*ebml.Spec{{ID: IDTrackEntry, Type: ebml.TypeCustom, Custom: entry}}) != nil {
		return nil
	}
	return out
}

// tagParser reads the Tags section. The counters are shared by every Tag, so
// the caps hold across the whole section.
type tagParser struct {
	tracks map[uint64]int
	simple int // SimpleTags kept, capped at extraMaxSimpleTags
	out    []Tag
}

func (x *extraReader) tags(h elemHdr, tracks map[uint64]int) []Tag {
	buf, truncated, err := x.payload(h)
	if err != nil {
		return nil
	}
	p := &tagParser{tracks: tracks}
	if parseEach(buf, truncated, []*ebml.Spec{{ID: IDTag, Type: ebml.TypeCustom, Custom: p.tag}}) != nil {
		return nil
	}
	return p.out
}

// tag parses one Tag. A track target is kept as its TrackNumber; a target
// naming a track that Tracks does not have is dropped, since it could only be
// misread as the whole file. A Tag with no SimpleTag is dropped too.
func (p *tagParser) tag(c *ebml.Cursor, end int) error {
	t := Tag{TargetTypeValue: 50} // the Matroska default for TargetTypeValue
	var uid uint64
	hasUID := false
	targets := &ebml.Spec{ID: IDTargets, Type: ebml.TypeMaster, Children: []*ebml.Spec{
		{ID: IDTargetValue, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.TargetTypeValue = int(v.Uint) }},
		{ID: IDTargetType, Type: ebml.TypeString, Set: func(v ebml.Value) { t.TargetType = trimText(v.Str) }},
		{ID: IDTagTrackUID, Type: ebml.TypeUint, Set: func(v ebml.Value) { uid, hasUID = v.Uint, true }},
	}}
	if err := c.ParseMaster([]*ebml.Spec{targets, p.simpleTag(&t.Items, 1)}); err != nil {
		return err
	}
	if hasUID {
		n, ok := p.tracks[uid]
		if !ok {
			return nil
		}
		t.TrackNumber = n
	}
	if len(t.Items) > 0 {
		p.out = append(p.out, t)
	}
	return nil
}

// simpleTag is the SimpleTag row for a nesting depth (1 is directly under a
// Tag). Children are read only below extraMaxDepth; deeper ones are skipped
// as unknown elements.
func (p *tagParser) simpleTag(dst *[]SimpleTag, depth int) *ebml.Spec {
	return &ebml.Spec{ID: IDSimpleTag, Type: ebml.TypeCustom, Custom: func(c *ebml.Cursor, end int) error {
		if p.simple >= extraMaxSimpleTags {
			return nil
		}
		p.simple++
		s := SimpleTag{Default: true} // the Matroska default for TagDefault
		specs := []*ebml.Spec{
			{ID: IDTagName, Type: ebml.TypeString, Set: func(v ebml.Value) { s.Name = trimText(v.Str) }},
			{ID: IDTagString, Type: ebml.TypeString, Set: func(v ebml.Value) { s.Value = trimText(v.Str) }},
			{ID: IDTagLanguage, Type: ebml.TypeString, Set: func(v ebml.Value) { s.Language = trimText(v.Str) }},
			{ID: IDTagDefault, Type: ebml.TypeUint, Set: func(v ebml.Value) { s.Default = v.Uint != 0 }},
		}
		if depth < extraMaxDepth {
			specs = append(specs, p.simpleTag(&s.Children, depth+1))
		}
		if err := c.ParseMaster(specs); err != nil {
			return err
		}
		*dst = append(*dst, s)
		return nil
	}}
}

// chapterParser reads the Chapters section. The atom counter is shared by
// every edition, so the cap holds across the whole section.
type chapterParser struct {
	atoms    int // ChapterAtoms kept, capped at extraMaxChapters
	editions int
	out      []Chapter
}

func (x *extraReader) chapters(h elemHdr) []Chapter {
	buf, truncated, err := x.payload(h)
	if err != nil {
		return nil
	}
	p := &chapterParser{}
	if parseEach(buf, truncated, []*ebml.Spec{{ID: IDEditionEntry, Type: ebml.TypeCustom, Custom: p.edition}}) != nil {
		return nil
	}
	return p.out
}

// edition parses one EditionEntry. Its top-level atoms are the chapters
// reported for it, so the edition ordinal is recorded on each one.
func (p *chapterParser) edition(c *ebml.Cursor, end int) error {
	p.editions++
	return c.ParseMaster([]*ebml.Spec{p.atom(&p.out, p.editions, 1)})
}

// atom is the ChapterAtom row for a nesting depth (1 is directly under an
// EditionEntry). Children are read only below extraMaxDepth.
func (p *chapterParser) atom(dst *[]Chapter, edition, depth int) *ebml.Spec {
	return &ebml.Spec{ID: IDChapterAtom, Type: ebml.TypeCustom, Custom: func(c *ebml.Cursor, end int) error {
		if p.atoms >= extraMaxChapters {
			return nil
		}
		p.atoms++
		ch := Chapter{Edition: edition}
		displayed := false
		specs := []*ebml.Spec{
			{ID: IDChapterUID, Type: ebml.TypeUint, Set: func(v ebml.Value) { ch.UID = v.Uint }},
			{ID: IDChapterStart, Type: ebml.TypeUint, Set: func(v ebml.Value) { ch.StartMS = v.Uint / 1000000 }},
			{ID: IDChapterEnd, Type: ebml.TypeUint, Set: func(v ebml.Value) { ch.EndMS = v.Uint / 1000000 }},
			{ID: IDChapterHidden, Type: ebml.TypeUint, Set: func(v ebml.Value) { ch.Hidden = v.Uint != 0 }},
			{ID: IDChapterDisplay, Type: ebml.TypeCustom, Custom: func(c *ebml.Cursor, end int) error {
				if displayed {
					return nil
				}
				displayed = true
				return c.ParseMaster([]*ebml.Spec{
					{ID: IDChapString, Type: ebml.TypeString, Set: func(v ebml.Value) { ch.Title = trimText(v.Str) }},
					{ID: IDChapLanguage, Type: ebml.TypeString, Set: func(v ebml.Value) { ch.Language = trimText(v.Str) }},
				})
			}},
		}
		if depth < extraMaxDepth {
			specs = append(specs, p.atom(&ch.Children, edition, depth+1))
		}
		if err := c.ParseMaster(specs); err != nil {
			return err
		}
		*dst = append(*dst, ch)
		return nil
	}}
}

// attachments lists the AttachedFile elements by header. It never reads a
// FileData payload: the element is located and its size recorded. The walk
// covers at most extraSectionLimit bytes of the section, and an attachment
// without FileData is skipped.
func (x *extraReader) attachments(h elemHdr) []Attachment {
	if h.unknown || h.end > x.scope {
		return nil
	}
	var out []Attachment
	window := min(h.end, h.off+extraSectionLimit)
	for off := h.off; off < window && len(out) < extraMaxAttachments; {
		ch, err := x.exactHeader(off, h.end)
		if err != nil || !ch.fits(h.end) {
			return nil
		}
		if ch.id == IDAttachedFile {
			a, ok, err := x.attachedFile(ch)
			if err != nil {
				return nil
			}
			if ok {
				a.Index = len(out)
				out = append(out, a)
			}
		}
		off = ch.end
	}
	return out
}

// attachedFile reads the fields of one AttachedFile. FileData is recorded by
// position and size and skipped; the other fields are small strings.
func (x *extraReader) attachedFile(h elemHdr) (Attachment, bool, error) {
	var a Attachment
	hasData := false
	for off := h.off; off < h.end; {
		c, err := x.exactHeader(off, h.end)
		if err != nil || !c.fits(h.end) {
			return a, false, errExtra
		}
		switch c.id {
		case IDFileName:
			a.Name, err = x.text(c)
		case IDFileMediaType:
			a.MimeType, err = x.text(c)
		case IDFileDescription:
			a.Description, err = x.text(c)
		case IDFileData:
			if c.unknown {
				return a, false, errExtra
			}
			a.Offset, a.SizeBytes, hasData = c.off, c.size, true
		}
		if err != nil {
			return a, false, err
		}
		off = c.end
	}
	return a, hasData, nil
}
