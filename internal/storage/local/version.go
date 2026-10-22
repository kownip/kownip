package local

import (
	"fmt"
	"os"
)

// versionNoInode is the fallback where inode numbers are unavailable.
func versionNoInode(info os.FileInfo) string {
	return fmt.Sprintf("%d-%d", info.Size(), info.ModTime().UnixNano())
}
