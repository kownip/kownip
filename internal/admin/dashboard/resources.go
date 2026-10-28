package dashboard

import (
	"context"
	"os"
	"runtime"
	"syscall"

	"github.com/kownip/moss/internal/catalog"
)

// Resources is the process and storage part of the dashboard. A nil part is
// omitted from the response, so one unreadable path does not hide the rest.
type Resources struct {
	// Memory is the process's memory use from runtime.MemStats.
	Memory *Memory
	// DataDir is free and total space of the configured data directory.
	DataDir *DataDirSpace
	// LibraryRoots has one entry per library, in list order.
	LibraryRoots []LibraryRoot
}

// Memory is alloc_bytes and sys_bytes from runtime.MemStats. CPU usage is not
// part of the section: moss does not sample it.
type Memory struct {
	AllocBytes uint64
	SysBytes   uint64
}

// DataDirSpace is the data directory's filesystem, as syscall.Statfs reports
// it. FreeBytes is space available to this process, not just unallocated.
type DataDirSpace struct {
	FreeBytes  int64
	TotalBytes int64
}

// LibraryRoot describes whether a library's root path can be read.
type LibraryRoot struct {
	LibraryID string
	Readable  bool
}

// ResourcesSource returns a Source that gathers the resources section. A
// library lister is needed for library_roots; nil leaves them out. The source
// itself never fails: each part that cannot be read is left nil.
func ResourcesSource(dataDir string, libraries func(ctx context.Context) ([]catalog.Library, error)) func(ctx context.Context) (Resources, error) {
	return func(ctx context.Context) (Resources, error) {
		var res Resources

		var stats runtime.MemStats
		runtime.ReadMemStats(&stats)
		res.Memory = &Memory{AllocBytes: stats.Alloc, SysBytes: stats.Sys}

		if dataDir != "" {
			if free, total, err := diskSpace(dataDir); err == nil {
				res.DataDir = &DataDirSpace{FreeBytes: free, TotalBytes: total}
			}
		}

		if libraries != nil {
			libs, err := libraries(ctx)
			if err == nil {
				roots := make([]LibraryRoot, 0, len(libs))
				for _, lib := range libs {
					roots = append(roots, LibraryRoot{LibraryID: lib.ID, Readable: dirReadable(lib.RootPath)})
				}
				res.LibraryRoots = roots
			}
		}

		return res, nil
	}
}

// diskSpace reports free and total bytes of the filesystem holding path.
func diskSpace(path string) (free, total int64, err error) {
	var stat syscall.Statfs_t
	if err := syscall.Statfs(path, &stat); err != nil {
		return 0, 0, err
	}
	blockSize := int64(stat.Bsize)
	return int64(stat.Bavail) * blockSize, int64(stat.Blocks) * blockSize, nil
}

// dirReadable reports whether path is a directory that can be opened. A missing
// or unreadable root is not an error: it is simply not readable.
func dirReadable(path string) bool {
	if path == "" {
		return false
	}
	info, err := os.Stat(path)
	if err != nil || !info.IsDir() {
		return false
	}
	dir, err := os.Open(path)
	if err != nil {
		return false
	}
	return dir.Close() == nil
}
