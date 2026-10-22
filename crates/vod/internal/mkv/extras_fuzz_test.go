package mkv

import (
	"bytes"
	"testing"
)

// FuzzMKVExtra fuzzes the Probe-only extras reader (SeekHead, header walk,
// Info, Tags, Chapters, Attachments) with Go native fuzzing.
//
// Containment argument: every read is a header (at most 12 bytes) or a
// section payload capped at 16 MiB; the walks are bounded by the element cap
// (100000) and every table by its own cap (10000 simple tags, 10000 chapters,
// 1000 attachments, nesting depth 8, 64 KiB strings). ReadExtra never fails,
// so the only assertions are the invariants a consumer relies on: no panic,
// attachment payloads inside the file, indexes in order, and nesting bounded.
//
// Seeds: a synthetic file with every section, and the same file with an
// unknown Segment size and without a SeekHead.
func FuzzMKVExtra(f *testing.F) {
	full := richFile(richParts{
		tags: testTags(), chapters: testChapters(), attachments: testAttachments(),
		seek: map[uint32]bool{IDTags: true, IDChapters: true, IDAttachments: true},
	})
	f.Add(full)
	f.Add(richFile(richParts{tags: testTags(), chapters: testChapters(), attachments: testAttachments(), noSeekHead: true}))
	f.Add(full[:len(full)/2])

	f.Fuzz(func(t *testing.T, data []byte) {
		x := ReadExtra(bytes.NewReader(data), int64(len(data)))
		if x == nil {
			t.Fatal("ReadExtra returned nil")
		}
		for i, a := range x.Attachments {
			if a.Index != i {
				t.Fatalf("attachment %d has Index %d", i, a.Index)
			}
			if a.SizeBytes < 0 || a.Offset < 0 || a.Offset+a.SizeBytes > int64(len(data)) {
				t.Fatalf("attachment %d payload [%d,+%d) escapes the %d-byte file", i, a.Offset, a.SizeBytes, len(data))
			}
		}
		if len(x.Attachments) > extraMaxAttachments {
			t.Fatalf("attachments = %d, over the cap", len(x.Attachments))
		}
		if len(x.Chapters) > extraMaxChapters {
			t.Fatalf("chapters = %d, over the cap", len(x.Chapters))
		}
		for _, tag := range x.Tags {
			checkSimpleDepth(t, tag.Items, 1)
		}
	})
}

func checkSimpleDepth(t *testing.T, items []SimpleTag, depth int) {
	t.Helper()
	if depth > extraMaxDepth {
		t.Fatalf("simple tags nest deeper than %d", extraMaxDepth)
	}
	for _, it := range items {
		checkSimpleDepth(t, it.Children, depth+1)
	}
}
