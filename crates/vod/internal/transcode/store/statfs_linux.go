//go:build linux

package store

import "syscall"

// Filesystem magic numbers from linux/magic.h. Some distributions mount /tmp as
// tmpfs, so a disk cache there is RAM in practice.
const (
	tmpfsMagic = 0x01021994
	ramfsMagic = 0x858458f6
)

func statfs(path string) (total uint64, ramBacked bool, err error) {
	var st syscall.Statfs_t
	if err := syscall.Statfs(path, &st); err != nil {
		return 0, false, err
	}
	ram := int64(st.Type) == tmpfsMagic || int64(st.Type) == ramfsMagic
	return st.Blocks * uint64(st.Bsize), ram, nil
}
