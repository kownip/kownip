//go:build windows

package store

import "errors"

// statfs is unsupported on Windows, so New uses the 4 GiB disk default without
// scaling it to the volume. That keeps the package free of a new dependency.
func statfs(string) (uint64, bool, error) {
	return 0, false, errors.ErrUnsupported
}
