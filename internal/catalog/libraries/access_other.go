//go:build !unix

package libraries

// canDeleteFiles is false where the server cannot check folder permissions, so deleting files stays off.
func canDeleteFiles(string) bool { return false }
