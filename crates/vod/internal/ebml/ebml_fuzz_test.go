package ebml

import (
	"errors"
	"testing"
)

// FuzzEBML fuzzes the spec-driven element walker (ParseMaster over a table
// covering every element type, mirroring the MKV section/cluster tables)
// with Go native fuzzing.
//
// The walker is total by construction: sizes are validated against the
// scope (or truncated where the spec says so), scalar reads are bounds
// checked, and unknown IDs are skipped by size. Any input must therefore
// parse or fail with ErrBadData (VOD_BAD_DATA -> 404) — a panic, a hang, or
// any other error class fails the run.
func FuzzEBML(f *testing.F) {
	f.Add([]byte{0x2A, 0xD7, 0xB1, 0x83, 0x0F, 0x42, 0x40})
	f.Add([]byte{0x1A, 0x45, 0xDF, 0xA3, 0xA3})
	f.Add([]byte{0xFF, 0xFF, 0xFF, 0xFF})
	f.Fuzz(func(t *testing.T, data []byte) {
		var n uint
		specs := []*Spec{
			{ID: 0x2AD7B1, Type: TypeUint, Set: func(v Value) { n += uint(v.Uint) }},
			{ID: 0x4489, Type: TypeFloat, Set: func(v Value) { n++ }},
			{ID: 0x86, Type: TypeString, Set: func(v Value) { n += uint(len(v.Str)) }},
			{ID: 0x63A2, Type: TypeBinary, Set: func(v Value) { n += uint(len(v.Str)) }},
			{ID: 0xAE, Type: TypeMaster, Children: []*Spec{
				{ID: 0xD7, Type: TypeUint, Set: func(v Value) { n++ }},
			}},
			{ID: 0xBB, Type: TypeCustom, Custom: func(c *Cursor, end int) error {
				n += uint(end - c.Pos)
				return nil
			}},
		}
		c := &Cursor{Buf: data, Pos: 0, End: len(data)}
		if err := c.ParseMaster(specs); err != nil && !errors.Is(err, ErrBadData) {
			t.Fatalf("undocumented error class: %v", err)
		}
	})
}
