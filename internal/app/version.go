package app

import "runtime/debug"

// Version is the moss build version. Release builds set it at link time:
//
//	go build -ldflags "-X github.com/kownip/moss/internal/app.Version=1.2.3"
//
// It is empty unless set that way, so BuildVersion resolves the fallbacks.
var Version string

// BuildVersion returns Version, or the main module version from the build
// info when Version was not set, and "dev" when that is empty too.
func BuildVersion() string {
	if Version != "" {
		return Version
	}
	if bi, ok := debug.ReadBuildInfo(); ok {
		if v := bi.Main.Version; v != "" && v != "(devel)" {
			return v
		}
	}
	return "dev"
}
