//go:build unix && !linux

package store

import "syscall"

// statfs reports the size of the filesystem holding path. The RAM-backed check
// uses Linux filesystem magic numbers, so only statfs_linux.go sets it.
func statfs(path string) (total uint64, ramBacked bool, err error) {
	var st syscall.Statfs_t
	if err := syscall.Statfs(path, &st); err != nil {
		return 0, false, err
	}
	return uint64(st.Blocks) * uint64(st.Bsize), false, nil
}
