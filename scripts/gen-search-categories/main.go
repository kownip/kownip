// Command gen-search-categories writes moss's search-category table from Go's
// own Unicode package.
//
// `catalog::search::fold` must agree with the Go oracle byte for byte, and the
// Go version moss is ported from ships an older Unicode version than the Rust
// crates' tables. The table this writes therefore comes from the oracle's
// `unicode` package, not from a Rust crate:
//
//	- 0 separator (Go keeps it out of the folded text)
//	- 1 Mn (Go drops it)
//	- 2 letter (Lu, Ll, Lt, Lm, Lo)
//	- 3 Nd digit
//
// Rerun it whenever the oracle's Go version changes (that is, when the Go
// toolchain in go.mod moves to a release with a new Unicode version):
//
//	go run ./scripts/gen-search-categories > crates/moss/src/catalog/search/categories.rs
//
// and then run `cargo test -p moss fold_table_matches_go_for_every_scalar` to
// prove the fold still matches the oracle for every scalar value.
package main

import (
	"bufio"
	"fmt"
	"os"
	"unicode"
)

const header = `//! Go's Unicode general categories, as ranges.
//!
//! ` + "`fold`" + ` must agree with the Go oracle byte for byte, and Go 1.26 ships
//! Unicode 15.0.0 while the Rust crates' tables are newer: characters assigned
//! in Unicode 16-18 are letters to Rust and separators to Go. This table is
//! generated from Go's own ` + "`unicode`" + ` package (a throwaway program in ` + "`/tmp`" + `
//! calling ` + "`unicode.Is`" + `, ` + "`unicode.IsLetter`" + ` and ` + "`unicode.IsDigit`" + ` for every
//! scalar value) so the two agree by construction:
//!
//! - 0 separator (Go keeps it out of the folded text)
//! - 1 ` + "`Mn`" + ` (Go drops it)
//! - 2 letter (` + "`Lu`, `Ll`, `Lt`, `Lm`, `Lo`" + `)
//! - 3 ` + "`Nd`" + ` digit
//!
//! ` + "`fold_table_matches_go_for_every_scalar`" + ` checks the result against Go's own
//! fold output for all 1,112,064 scalar values.

// Go 15.0.0's Unicode general categories, as ranges.
// Generated from Go's unicode package: 0 separator, 1 Mn, 2 letter, 3 Nd.
pub(crate) static CATEGORY_RANGES: &[(u32, u32, u8)] = &[
`

// category is the table's code for one scalar value. The order matters: Mn is
// checked before the general letter test, because a combining mark can also be
// a letter in Go's tables.
func category(r rune) uint8 {
	switch {
	case unicode.Is(unicode.Mn, r):
		return 1
	case unicode.IsLetter(r):
		return 2
	case unicode.IsDigit(r):
		return 3
	default:
		return 0
	}
}

func main() {
	out := bufio.NewWriterSize(os.Stdout, 1<<16)
	defer out.Flush()
	fmt.Fprint(out, header)

	start := rune(0)
	current := category(0)
	emit := func(first, last rune, code uint8) {
		fmt.Fprintf(out, "    (0x%X, 0x%X, %d),\n", first, last, code)
	}
	for r := rune(1); r <= 0x10FFFF; r++ {
		code := category(r)
		if code == current {
			continue
		}
		emit(start, r-1, current)
		start, current = r, code
	}
	emit(start, 0x10FFFF, current)
	fmt.Fprint(out, "];\n")
}
