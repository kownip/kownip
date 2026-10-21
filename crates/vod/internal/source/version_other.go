//go:build !unix

package source

import (
	"fmt"
	"os"
)

// fileVersion identifies content by size and modification time; this platform
// exposes no portable inode number.
func fileVersion(fi os.FileInfo) string {
	return fmt.Sprintf("%d-%d", fi.Size(), fi.ModTime().UnixNano())
}
