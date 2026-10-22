package local

import (
	"fmt"
	"os"
)

// VersionOf is the Version a File opened from info would report. Scanners use
// it to detect changes without opening the file.
func VersionOf(info os.FileInfo) string { return version(info) }

// versionNoInode is the fallback where inode numbers are unavailable.
func versionNoInode(info os.FileInfo) string {
	return fmt.Sprintf("%d-%d", info.Size(), info.ModTime().UnixNano())
}
