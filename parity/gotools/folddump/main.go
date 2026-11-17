// Command folddump writes moss's search folding for every Unicode scalar value.
//
// The fold function is unexported, so it is reached through //go:linkname from
// inside the module: the table is Go's own answer, not a reimplementation.
//
// Two files are written:
//
//   - the target file holds one "<code point hex> <folded utf-8 hex>" line for
//     every scalar value whose folded form differs from the input, for
//     diagnosis when the hash below does not match;
//   - "<target>.sha256" holds the SHA-256 of the full table, one "<cp hex>\t
//     <folded utf-8 hex>\n" line per scalar value including the unchanged
//     ones, so a port can prove it matches every code point, not only the
//     differing ones.
package main

import (
	"bufio"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"os"
	_ "unsafe"

	_ "github.com/kownip/moss/internal/catalog/search"
)

//go:linkname fold github.com/kownip/moss/internal/catalog/search.fold
func fold(string) string

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: folddump <output.jsonl>")
		os.Exit(2)
	}
	out, err := os.Create(os.Args[1])
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	defer out.Close()
	w := bufio.NewWriterSize(out, 1<<20)
	defer w.Flush()

	digest := sha256.New()
	summary := bufio.NewWriterSize(digest, 1<<20)
	differing := 0
	scalars := 0
	for cp := 0; cp <= 0x10FFFF; cp++ {
		if cp >= 0xD800 && cp <= 0xDFFF {
			continue // not scalar values
		}
		input := string(rune(cp))
		folded := fold(input)
		scalars++
		fmt.Fprintf(summary, "%X\t%s\n", cp, hex.EncodeToString([]byte(folded)))
		if folded == input {
			continue
		}
		differing++
		fmt.Fprintf(w, "%X %s\n", cp, hex.EncodeToString([]byte(folded)))
	}
	summary.Flush()
	sum := digest.Sum(nil)
	shaPath := os.Args[1] + ".sha256"
	line := fmt.Sprintf("%s  %d scalars, %d differing\n", hex.EncodeToString(sum), scalars, differing)
	if err := os.WriteFile(shaPath, []byte(line), 0o644); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
