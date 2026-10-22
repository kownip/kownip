//go:build unix

package local

import (
	"fmt"
	"os"
	"syscall"
)

// version is size, mtime, device and inode: any of them changing means the
// content may have changed.
func version(info os.FileInfo) string {
	st, ok := info.Sys().(*syscall.Stat_t)
	if !ok {
		return versionNoInode(info)
	}
	return fmt.Sprintf("%d-%d-%d-%d", info.Size(), info.ModTime().UnixNano(), st.Dev, st.Ino)
}
