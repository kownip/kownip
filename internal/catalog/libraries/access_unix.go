//go:build unix

package libraries

import (
	"path/filepath"
	"syscall"
)

// canDeleteFiles reports whether the server may remove files below root: the folder exists, is
// not the top of the disk, and the server's user can write to it and search it. A read-only mount
// or a folder owned by someone else answers false. Only the root is checked, so a subfolder with
// tighter permissions can still leave some files undeleted; the delete counts those as failed.
func canDeleteFiles(root string) bool {
	return safeRoot(root) && syscall.Access(filepath.Clean(root), 0x2|0x1) == nil // W_OK|X_OK
}
