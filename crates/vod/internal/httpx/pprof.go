// Package-level helper for the optional profiling listener (backlog C3).
//
// This is a Go-runtime facility, not part of the reference: the nginx module
// has no equivalent. It is deliberately kept OFF the serving mux - profiling
// endpoints must never be reachable on the content port - and is wired only
// when cmd/vod is given -pprof <addr>.
package httpx

import (
	"net/http"
	"net/http/pprof"
)

// PprofHandler returns the standard net/http/pprof endpoints on their own mux.
// Callers serve it on a separate listener (cmd/vod -pprof).
func PprofHandler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/debug/pprof/", pprof.Index)
	mux.HandleFunc("/debug/pprof/cmdline", pprof.Cmdline)
	mux.HandleFunc("/debug/pprof/profile", pprof.Profile)
	mux.HandleFunc("/debug/pprof/symbol", pprof.Symbol)
	mux.HandleFunc("/debug/pprof/trace", pprof.Trace)
	return mux
}
