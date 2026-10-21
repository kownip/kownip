//go:build unix

package source

import (
	"fmt"
	"os"
	"syscall"
)

// fileVersion identifies content by size, modification time and inode. The
// inode catches a replaced file whose size and mtime happen to match.
func fileVersion(fi os.FileInfo) string {
	var inode uint64
	if st, ok := fi.Sys().(*syscall.Stat_t); ok {
		inode = uint64(st.Ino)
	}
	return fmt.Sprintf("%d-%d-%d", fi.Size(), fi.ModTime().UnixNano(), inode)
}
