// Package ebml implements the EBML primitives the Matroska reader needs.
//
// Port of vod/mkv/ebml.c (383 lines) + ebml.h. The C threads an
// ebml_context_t{cur_pos, end_pos} through a table of ebml_spec_t entries and
// dispatches on element type; Go keeps the same table-driven shape, but the
// per-element destination is a closure (Set/Master/Custom) instead of a struct
// offset, since Go has no offsetof assignment.
package ebml

import (
	"encoding/binary"
	"errors"
	"math"
)

// ErrBadData is the Go spelling of VOD_BAD_DATA: the bytes are not valid
// EBML. Every parse failure in this package returns it (wrapped with the
// element id for context).
var ErrBadData = errors.New("ebml: bad data")

// Type ports ebml_type_t (vod/mkv/ebml.h:13-21).
type Type uint8

const (
	TypeNone   Type = iota // unknown element: skip by size
	TypeUint               // big-endian accumulate (ebml.c:138)
	TypeFloat              // byte-swapped, Matroska is big-endian (ebml.c:154)
	TypeString             // zero-copy view into the read buffer (ebml.c:259)
	TypeBinary             // zero-copy view into the read buffer (ebml.c:260)
	TypeMaster             // recurse into children (ebml.c:263)
	TypeCustom             // call a parser (ebml.c:278)
)

// MaxSizes ports ebml_max_sizes[] (vod/mkv/ebml.c:31-38): per-type size caps.
// Master is uncapped (0).
const (
	MaxUintSize   = 8
	MaxFloatSize  = 8
	MaxStringSize = 0x1000000  // 16MB
	MaxBinarySize = 0x10000000 // 256MB
)

// Value is one parsed scalar, handed to a Spec's Set closure.
type Value struct {
	Uint  uint64
	Float float64
	Str   []byte // view into the parsed buffer; do not retain past it
}

// CustomParser ports ebml_parser_t (vod/mkv/ebml.h:45). It runs with the
// cursor scoped to the element payload ([pos, end)); whatever it does not
// consume is skipped by the caller, exactly as the C resets
// *context = next_context after the callback returns (ebml.c:291).
type CustomParser func(c *Cursor, end int) error

// Spec ports one ebml_spec_t row (vod/mkv/ebml.h:30-35): the id, the type,
// and where the value goes. Truncate ports EBML_TRUNCATE_SIZE (ebml.h:10):
// an over-long size is clamped to the enclosing scope instead of failing,
// which is how Cluster/Block payloads survive short reads.
type Spec struct {
	ID       uint32
	Type     Type
	Set      func(v Value)
	Children []*Spec
	Custom   CustomParser
	Truncate bool
}

// Cursor ports ebml_context_t (vod/mkv/ebml.h:23-28): a position in a buffer.
// End bounds the enclosing scope; unknown-size elements consume the rest of
// it (ebml.c:100-135).
type Cursor struct {
	Buf []byte
	Pos int
	End int
}

// NewCursor scopes a cursor to buf[off:off+length].
func NewCursor(buf []byte, off, length int) *Cursor {
	return &Cursor{Buf: buf, Pos: off, End: off + length}
}

// Remaining returns the bytes left in the scope.
func (c *Cursor) Remaining() int { return c.End - c.Pos }

// floorLog2First ports the log2_byte macro (vod/mkv/ebml.c:4): position of the
// highest set bit, with log2(0) defined as 0 (table row 0 yields 0x10 & 0xf).
func floorLog2First(b byte) int {
	if b == 0 {
		return 0
	}
	n := 0
	for v := b; v > 1; v >>= 1 {
		n++
	}
	return n
}

// ReadNum ports ebml_read_num (vod/mkv/ebml.c:55-97): a variable-length
// integer whose first byte's MSB position sets the total length (1..8
// bytes). IDs keep the marker bit (removeFirstBit=false); sizes strip it.
// It returns the value and the byte length of the encoding.
func (c *Cursor) ReadNum(maxSize int, removeFirstBit bool) (uint64, int, error) {
	if c.Pos >= c.End {
		return 0, 0, wrapErr(0, "ebml_read_num: stream overflow (1)")
	}
	first := c.Buf[c.Pos]
	c.Pos++
	numSize := 8 - floorLog2First(first)
	if numSize > maxSize {
		return 0, 0, wrapErr(0, "ebml_read_num: number size greater than the limit")
	}
	if numSize-1 > c.End-c.Pos {
		return 0, 0, wrapErr(0, "ebml_read_num: stream overflow (2)")
	}
	var value uint64
	if removeFirstBit {
		value = uint64(first) & ^(uint64(1) << uint(floorLog2First(first)))
	} else {
		value = uint64(first)
	}
	for i := 0; i < numSize-1; i++ {
		value = (value << 8) | uint64(c.Buf[c.Pos])
		c.Pos++
	}
	return value, numSize, nil
}

// ReadID ports ebml_read_id (vod/mkv/ebml.h:7): a VInt of at most 4 bytes
// with the marker bit kept.
func (c *Cursor) ReadID() (uint32, int, error) {
	v, n, err := c.ReadNum(4, false)
	if err != nil {
		return 0, 0, err
	}
	return uint32(v), n, nil
}

// IsUnknownSize ports is_unknown_size (vod/mkv/ebml.h:8): the value is all
// one-bits for its encoded length.
func IsUnknownSize(num uint64, numBytes int) bool {
	return num+1 == uint64(1)<<(uint(7*numBytes))
}

// ReadSize ports ebml_read_size (vod/mkv/ebml.c:100-135). An unknown (all-1s)
// size consumes the rest of the enclosing scope; otherwise the size must fit
// in the scope unless truncate is set, in which case it is clamped.
func (c *Cursor) ReadSize(truncate bool) (uint64, error) {
	size, numBytes, err := c.ReadNum(8, true)
	if err != nil {
		return 0, err
	}
	left := uint64(c.End - c.Pos)
	if IsUnknownSize(size, numBytes) {
		return left, nil
	}
	if size <= left {
		return size, nil
	}
	if truncate {
		return left, nil
	}
	return 0, wrapErr(0, "ebml_read_size: size greater than the remaining stream bytes")
}

// readUint ports ebml_read_uint (vod/mkv/ebml.c:138-151): big-endian
// accumulation of size bytes. Like the C (which reads through a local src
// copy), it does NOT advance the cursor; ParseElement performs the single
// trailing advance for all scalar types.
func (c *Cursor) readUint(size uint64) (uint64, error) {
	if uint64(c.End-c.Pos) < size {
		return 0, wrapErr(0, "ebml_read_uint: stream overflow")
	}
	var value uint64
	for i := 0; i < int(size); i++ {
		value = (value << 8) | uint64(c.Buf[c.Pos+i])
	}
	return value, nil
}

// readFloat ports ebml_read_float (vod/mkv/ebml.c:154-196). Size 0 yields 0;
// size 4/8 is big-endian wire order converted to host float. binary.BigEndian
// + Float32/64frombits is the portable spelling of the C's byte-swap loop.
// Like readUint it peeks; the caller advances.
func (c *Cursor) readFloat(size uint64) (float64, error) {
	switch size {
	case 0:
		return 0, nil
	case 4:
		if c.End-c.Pos < 4 {
			return 0, wrapErr(0, "ebml_read_float: stream overflow")
		}
		v := binary.BigEndian.Uint32(c.Buf[c.Pos : c.Pos+4])
		return float64(math.Float32frombits(v)), nil
	case 8:
		if c.End-c.Pos < 8 {
			return 0, wrapErr(0, "ebml_read_float: stream overflow")
		}
		v := binary.BigEndian.Uint64(c.Buf[c.Pos : c.Pos+8])
		return math.Float64frombits(v), nil
	}
	return 0, wrapErr(0, "ebml_read_float: invalid float size")
}

// ParseElement ports ebml_parse_element (vod/mkv/ebml.c:199-301): read the
// size, then dispatch on the spec type. spec==nil (or TypeNone) means an
// unknown element id, which is skipped safely by size.
func (c *Cursor) ParseElement(spec *Spec) error {
	if spec == nil {
		spec = &Spec{Type: TypeNone}
	}
	size, err := c.ReadSize(spec.Truncate)
	if err != nil {
		return err
	}
	if spec.Type == TypeNone {
		if uint64(c.End-c.Pos) < size {
			return wrapErr(spec.ID, "ebml_parse_element: skip overflows scope")
		}
		c.Pos += int(size)
		return nil
	}
	var maxSize uint64
	switch spec.Type {
	case TypeUint, TypeFloat:
		maxSize = MaxUintSize
	case TypeString:
		maxSize = MaxStringSize
	case TypeBinary:
		maxSize = MaxBinarySize
	}
	if maxSize != 0 && size > maxSize {
		return wrapErr(spec.ID, "ebml_parse_element: invalid size for element")
	}
	switch spec.Type {
	case TypeUint:
		v, err := c.readUint(size)
		if err != nil {
			return err
		}
		if spec.Set != nil {
			spec.Set(Value{Uint: v})
		}
	case TypeFloat:
		v, err := c.readFloat(size)
		if err != nil {
			return err
		}
		if spec.Set != nil {
			spec.Set(Value{Float: v})
		}
	case TypeString, TypeBinary:
		if uint64(c.End-c.Pos) < size {
			return wrapErr(spec.ID, "ebml_parse_element: string/binary overflows scope")
		}
		if spec.Set != nil {
			spec.Set(Value{Str: c.Buf[c.Pos : c.Pos+int(size)]})
		}
	case TypeMaster:
		subEnd := c.Pos + int(size)
		if subEnd > c.End {
			return wrapErr(spec.ID, "ebml_parse_element: master overflows scope")
		}
		outer := c.End
		c.End = subEnd
		err := c.ParseMaster(spec.Children)
		c.End = outer
		c.Pos = subEnd
		return err
	case TypeCustom:
		subEnd := c.Pos + int(size)
		if subEnd > c.End {
			return wrapErr(spec.ID, "ebml_parse_element: custom overflows scope")
		}
		outer := c.End
		c.End = subEnd
		var perr error
		if spec.Custom != nil {
			perr = spec.Custom(c, subEnd)
		}
		c.End = outer
		c.Pos = subEnd
		return perr
	default:
		return wrapErr(spec.ID, "ebml_parse_element: unsupported type")
	}
	c.Pos += int(size)
	return nil
}

// ParseSingle ports ebml_parse_single (vod/mkv/ebml.c:304-335): read one id,
// find its spec row, dispatch. An id with no row is skipped by size, which is
// how forward-compatible elements (Void, CRC-32, unknown) are ignored.
func (c *Cursor) ParseSingle(specs []*Spec) error {
	id, _, err := c.ReadID()
	if err != nil {
		return err
	}
	for _, s := range specs {
		if s.ID == id {
			return c.ParseElement(s)
		}
	}
	return c.ParseElement(nil)
}

// ParseMaster ports ebml_parse_master (vod/mkv/ebml.c:338-354): walk every
// child of a MASTER scope via its spec table.
func (c *Cursor) ParseMaster(specs []*Spec) error {
	for c.Pos < c.End {
		if err := c.ParseSingle(specs); err != nil {
			return err
		}
	}
	return nil
}

// Header ports ebml_header_t (vod/mkv/ebml.h:37-43).
type Header struct {
	Version        uint64
	MaxSize        uint64
	IDLength       uint64
	DocType        []byte
	DocTypeVersion uint64
}

// ParseHeader ports ebml_parse_header (vod/mkv/ebml.c:357-383): parse the lone
// EBML header element and validate its version/size bounds.
func (c *Cursor) ParseHeader() (*Header, error) {
	h := &Header{}
	syntax := []*Spec{
		{ID: 0x1A45DFA3, Type: TypeMaster, Children: []*Spec{
			{ID: 0x42F7, Type: TypeUint, Set: func(v Value) { h.Version = v.Uint }},
			{ID: 0x42F3, Type: TypeUint, Set: func(v Value) { h.MaxSize = v.Uint }},
			{ID: 0x42F2, Type: TypeUint, Set: func(v Value) { h.IDLength = v.Uint }},
			{ID: 0x4282, Type: TypeString, Set: func(v Value) { h.DocType = v.Str }},
			{ID: 0x4285, Type: TypeUint, Set: func(v Value) { h.DocTypeVersion = v.Uint }},
		}},
	}
	if err := c.ParseSingle(syntax); err != nil {
		return nil, err
	}
	// port of the ebml_parse_header bounds check (ebml.c:371-380)
	if h.Version > 1 || h.MaxSize > 8 || h.IDLength > 4 || h.DocTypeVersion > 3 {
		return nil, wrapErr(0x1A45DFA3, "ebml_parse_header: unsupported header")
	}
	return h, nil
}

// ElementHeader is one element's id and size, read without its payload. The
// B1 extras walk top-level Segment children with it, so a multi-megabyte
// attachment is skipped by size and its bytes are never read.
type ElementHeader struct {
	ID      uint32
	Size    uint64 // payload bytes; meaningless when Unknown
	Unknown bool   // all-ones size: the payload runs to the enclosing scope end
	Len     int    // bytes of id plus size
}

// ReadElementHeader parses the id and size at the start of buf. buf needs only
// the header bytes (at most 12), not the payload.
func ReadElementHeader(buf []byte) (ElementHeader, error) {
	c := &Cursor{Buf: buf, Pos: 0, End: len(buf)}
	id, _, err := c.ReadID()
	if err != nil {
		return ElementHeader{}, err
	}
	size, n, err := c.ReadNum(8, true)
	if err != nil {
		return ElementHeader{}, err
	}
	return ElementHeader{ID: id, Size: size, Unknown: IsUnknownSize(size, n), Len: c.Pos}, nil
}

type badDataError struct {
	id  uint32
	msg string
}

func (e *badDataError) Error() string { return "ebml: bad data: " + e.msg }

func (e *badDataError) Is(target error) bool { return target == ErrBadData }

func wrapErr(id uint32, msg string) error {
	return &badDataError{id: id, msg: msg}
}
