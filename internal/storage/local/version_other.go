//go:build !unix

package local

import "os"

func version(info os.FileInfo) string { return versionNoInode(info) }
