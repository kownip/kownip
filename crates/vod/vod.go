// Package vod embeds the VOD server in another Go program.
//
// Everything else in this module lives under internal/, which Go's import
// rules make unreachable from a different module - so a media server cannot
// import the engine or the HTTP layer directly, by design. This package is the
// supported entry point: it returns an ordinary http.Handler that serves the
// same URL grammar and the same bytes as the vod binary, which is byte-verified
// against the reference implementation (see docs/parity-report.md).
//
// The handler owns exactly one namespace: paths beginning with /local/. Mount
// it there and let your own routes own everything else:
//
//	handler, err := vod.New(vod.Options{Root: "/srv/vod"})
//	if err != nil {
//		log.Fatal(err)
//	}
//	mux.Handle("/local/", handler)
//
// Manifests contain absolute URLs built from the request's Host and scheme, so
// the mount path and the Host header must be the ones clients use. If TLS is
// terminated in front of this handler, the playlists will advertise http://
// unless the process itself terminates TLS - see docs/library.md.
package vod

import (
	"errors"
	"fmt"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
)

// Source opens media items by ID. It is an alias of the internal interface,
// so a media server implements vod.Source without importing internal/.
type Source = source.Source

// File is one opened media item (see docs/api.md §1).
type File = source.File

// DirSource serves files directly under Root; the ID is the file name.
type DirSource = source.DirSource

// ErrNotFound is returned (wrapped is fine; use errors.Is) by Source.Open for
// an unknown or unreadable ID.
var ErrNotFound = source.ErrNotFound

// Options configures the handler returned by New.
type Options struct {
	// Root is the directory holding the source files.
	//
	// Only files directly inside it are addressable: the URL grammar treats
	// the file name as a single path component (/local/hls/content/<file>/...),
	// so a nested library tree needs a flat publication directory of links.
	// Anything readable under Root is streamable to anyone who can reach the
	// handler; this directory is the exposure boundary.
	//
	// Exactly one of Root and Source must be set. Root is shorthand for a
	// DirSource over the directory.
	Root string

	// Source opens media items by ID. Exactly one of Root and Source must be
	// set; when Source is set, Root must be empty (there is no filesystem
	// root then).
	Source Source

	// SegmentDurationMS is the target segment length in milliseconds; zero
	// means 4000, the value every test baseline was recorded with.
	SegmentDurationMS uint64

	// RevalidateAfter is the staleness window of the metadata cache: a cached
	// file is re-checked against Source.File.Version once it is older than
	// this. Zero means the default 2 s; a negative value re-checks on every
	// request (tests that must observe a replacement immediately).
	//
	// A file replaced under a running server is therefore visible within this
	// window (or on the next request after it). Inside the window no
	// Source.Open happens, and sample bytes always come from the same File the
	// metadata was parsed from, so responses are never a mix of old tables and
	// new bytes.
	RevalidateAfter time.Duration

	// Authorizer runs on every request the handler serves, including
	// segments, Range, HEAD and conditional (304) requests. It runs after the
	// route has been parsed (the item ID is known) and before the source is
	// opened, so a denial cannot leak whether the item exists. Nil allows
	// every request. Return ErrUnauthorized for 401, ErrForbidden for 403,
	// ErrNotFound for 404; anything else is a 500.
	Authorizer Authorizer

	// Hooks report what the handler did. The zero value is a set of no-ops.
	// Hook panics are recovered, logged through Logger and never fail a
	// request. Events carry no URLs, tokens or storage identifiers.
	Hooks Hooks

	// Logger receives startup-level diagnostics from the handler and panic
	// reports from Hooks. Nil means log.Default().
	Logger *log.Logger
}

// hookSink converts the internal event payloads to the public DTOs and
// delivers them through Hooks.request / Hooks.load. Those helpers recover
// panics; the user callable is wrapped here so the panic can also be logged
// before the helper swallows it.
type hookSink struct {
	hooks  Hooks
	logger *log.Logger
}

func (s *hookSink) requestInternal(ev httpx.RequestEvent) {
	if s.hooks.OnRequest == nil {
		return
	}
	pub := RequestEvent{
		ID: ev.ID, Kind: ev.Kind, Segment: ev.Segment, Status: ev.Status,
		Bytes: ev.Bytes, Range: ev.Range, StartMS: ev.StartMS, EndMS: ev.EndMS,
		Duration: ev.Duration, Err: ev.Err,
	}
	user := s.hooks.OnRequest
	h := s.hooks
	h.OnRequest = func(e RequestEvent) {
		defer func() {
			if r := recover(); r != nil {
				s.logger.Printf("vod: OnRequest hook panic: %v", r)
			}
		}()
		user(e)
	}
	h.request(pub)
}

func (s *hookSink) loadInternal(ev httpx.LoadEvent) {
	if s.hooks.OnLoad == nil {
		return
	}
	pub := LoadEvent{
		ID: ev.ID, Version: ev.Version, Source: ev.Source,
		IndexSaved: ev.IndexSaved, ReadAtCalls: ev.ReadAtCalls,
		BytesRead: ev.BytesRead, Duration: ev.Duration, Err: ev.Err,
	}
	user := s.hooks.OnLoad
	h := s.hooks
	h.OnLoad = func(e LoadEvent) {
		defer func() {
			if r := recover(); r != nil {
				s.logger.Printf("vod: OnLoad hook panic: %v", r)
			}
		}()
		user(e)
	}
	h.load(pub)
}

// New builds an http.Handler over the configured Source (or a DirSource over
// the content root).
//
// The handler reads whole files and caches up to 64 parsed assets, so its
// resident memory grows with the size of recently served files - the v1
// design documented in docs/library.md and docs/backlog.md (performance work).
func New(opts Options) (http.Handler, error) {
	if opts.Root != "" && opts.Source != nil {
		return nil, errors.New("vod: exactly one of Options.Root or Options.Source must be set")
	}
	if opts.Root == "" && opts.Source == nil {
		return nil, errors.New("vod: exactly one of Options.Root or Options.Source must be set")
	}
	var src source.Source
	if opts.Root != "" {
		abs, err := filepath.Abs(opts.Root)
		if err != nil {
			return nil, fmt.Errorf("vod: resolve content root %q: %w", opts.Root, err)
		}
		st, err := os.Stat(abs)
		if err != nil {
			return nil, fmt.Errorf("vod: content root: %w", err)
		}
		if !st.IsDir() {
			return nil, fmt.Errorf("vod: content root %q is not a directory", abs)
		}
		src = source.DirSource{Root: abs}
	} else {
		src = opts.Source
	}

	engine, err := httpx.NewEngine(src, opts.SegmentDurationMS)
	if err != nil {
		return nil, fmt.Errorf("vod: invalid segment configuration: %w", err)
	}
	engine.SetRevalidateAfter(opts.RevalidateAfter)

	logger := opts.Logger
	if logger == nil {
		logger = log.Default()
	}
	sink := &hookSink{hooks: opts.Hooks, logger: logger}

	var cfg server.Config
	if opts.Authorizer != nil {
		cfg.Authorize = func(r *http.Request, id string) error {
			return opts.Authorizer(r, id)
		}
	}
	if opts.Hooks.OnRequest != nil {
		cfg.OnRequest = sink.requestInternal
	}
	if opts.Hooks.OnLoad != nil {
		engine.SetLoadHook(sink.loadInternal)
	}
	return server.NewWithConfig(engine, logger, cfg).Mux(), nil
}
