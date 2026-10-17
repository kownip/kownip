package server

import "testing"

// TestRangeNotSatisfiableBodyLen pins the 416 page length the H3 suite
// asserts via the Content-Length header (goldens/range_past_eof.json:
// '197', nginx's page length). The page bytes are ours; only the length is
// coupled to the golden, and this test keeps that coupling explicit.
func TestRangeNotSatisfiableBodyLen(t *testing.T) {
	if got := len(rangeNotSatisfiableBody()); got != 197 {
		t.Errorf("rangeNotSatisfiableBody = %d bytes, want 197 (H3 golden pins Content-Length)", got)
	}
}

// TestVodETag pins the reference's ETag form ("-1-<hexlen>", measured:
// 695 bytes -> "-1-2b7", 1170 -> "-1-492").
func TestVodETag(t *testing.T) {
	cases := map[int]string{
		695:     "\"-1-2b7\"",
		1170:    "\"-1-492\"",
		572:     "\"-1-23c\"",
		1070452: "\"-1-105574\"",
		0:       "\"-1-0\"",
	}
	for n, want := range cases {
		if got := vodETag(n); got != want {
			t.Errorf("vodETag(%d) = %s, want %s", n, got, want)
		}
	}
}

// TestSingleRange pins the Range parsing the H3 suite exercises, including
// the 416 boundary (start >= length) and the serve-200 fallbacks.
func TestSingleRange(t *testing.T) {
	const length = 1070452
	cases := []struct {
		header     string
		start, end int
		ok, unsat  bool
	}{
		{"bytes=0-0", 0, 0, true, false},
		{"bytes=100-200", 100, 200, true, false},
		{"bytes=-100", length - 100, length - 1, true, false},
		{"bytes=0-9", 0, 9, true, false},
		{"bytes=0-", 0, length - 1, true, false},
		{"bytes=999999999-1000000000", 0, 0, false, true},
		{"bytes=1070452-", 0, 0, false, true},
		{"bytes=5-3", 0, 0, false, true},
		{"bytes=0-9999999999", 0, length - 1, true, false},
		{"bytes=-9999999999", 0, length - 1, true, false},
		{"items=0-10", 0, 0, false, false},
		{"bytes=0-1,3-4", 0, 0, false, false},
		{"garbage", 0, 0, false, false},
	}
	for _, c := range cases {
		s, e, ok, unsat := singleRange(c.header, length)
		if s != c.start || e != c.end || ok != c.ok || unsat != c.unsat {
			t.Errorf("singleRange(%q) = (%d,%d,%v,%v), want (%d,%d,%v,%v)",
				c.header, s, e, ok, unsat, c.start, c.end, c.ok, c.unsat)
		}
	}
}
