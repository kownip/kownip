// Package vod embeds the VOD server in another Go program.
//
// Everything except this package lives under internal/, which Go's import
// rules make unreachable from a different module - so a media server cannot
// import the engine or the HTTP layer directly, by design. This package is the
// supported entry point: New returns an Engine whose Handler serves the same
// URL grammar and the same bytes as the vod binary, which is byte-verified
// against the reference implementation (see docs/parity-report.md).
//
// The handler owns one namespace: paths of the form
// /<hls|hlsfmp4|dash>/<id>/<artifact> (docs/api.md §6). It serves them without
// a prefix, so mount it where you like:
//
//	e, err := vod.New(vod.Options{Source: vod.DirSource{Root: "/srv/vod"}})
//	if err != nil {
//		log.Fatal(err)
//	}
//	defer e.Close()
//	mux.Handle("/video/", http.StripPrefix("/video", e.Handler()))
//
// Manifests contain only relative URLs (the bare artifact names, e.g.
// "index-v1-a1.m3u8"), so the mount prefix and origin never leak into a
// playlist. Location returns such a relative path for a Target; the media
// server prepends its own mount and signs it. Playlists are safe behind TLS
// termination because they carry no scheme at all.
package vod

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/indexstore"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/initcache"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/policy"
	"github.com/kownip/vod/internal/transcode/session"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/transcode/store"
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

// Options configures the Engine returned by New.
type Options struct {
	// Root is the directory holding the source files.
	//
	// Only files directly inside it are addressable: the URL grammar treats
	// the file name as a single path component (/<proto>/<id>/<artifact>), so
	// a nested library tree needs a flat publication directory of links.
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

	// CacheSize is the metadata cache capacity in parsed-asset entries. Zero
	// means 64. The cache holds frame tables (plus the moov for MP4), never
	// media bytes.
	CacheSize int

	// CacheBytes caps the metadata cache by the estimated bytes of its parsed
	// assets (frame tables, moov, codec extra data, subtitle cues), in
	// addition to CacheSize. Zero or negative means no byte cap, the default.
	// The estimate is approximate: it omits slice headers and allocator
	// overhead. A single asset larger than the cap is still cached alone so it
	// can be served.
	CacheBytes int64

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

	// IndexDB is an optional SQL handle for the persistent caches (stage 4b,
	// B6 T10): the MKV index and the pinned fMP4 init segments of transcoded
	// streams, both with memory cache -> IndexDB -> cold parse/generate. vod
	// owns the tables but imports no driver, so the caller opens the database.
	// Nil means the memory tiers only.
	IndexDB *sql.DB

	// IndexDialect is the SQL flavour of IndexDB. It is required (and must be
	// IndexSQLite or IndexPostgres) whenever IndexDB is set; without
	// IndexDB it is ignored.
	IndexDialect IndexDialect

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

	// Logger receives vod's own diagnostics, at their levels. Requests make
	// one structured line each: 2xx and 304 Debug, 4xx Info, 5xx Error, and a
	// body write that failed after a success status Warn. Transcoding logs the
	// ffmpeg spawn at Debug, a run's start and end at Info, and a run that
	// failed at Warn with its redacted stderr tail; a refused (busy) run is
	// Info. A recovered Hook panic is Error. Attributes never carry a URL
	// token, a storage identifier or the ffmpeg argument list. A handler's own
	// level decides how much is emitted; Debug shows every request. Nil means
	// slog.Default().
	Logger *slog.Logger

	// CloseTimeout bounds how long Close waits for in-flight leases and index
	// writes. Zero means 30 s. A normal Close returns as soon as they finish;
	// when the timeout expires, remaining Files are force-closed and Close
	// returns an error wrapping ErrCloseTimeout.
	CloseTimeout time.Duration

	// Transcode configures on-demand transcoding (B6). The zero value
	// disables it: CanServe refuses transcode Targets with
	// transcode_unavailable and the handler answers 404 for -q URLs.
	Transcode TranscodeOptions
}

// TranscodeOptions configures on-demand transcoding. Every zero value is the
// documented default; a negative duration or count is an error in New.
type TranscodeOptions struct {
	FFmpegPath     string        // "" disables transcoding; checked by New
	Storage        Storage       // where finished segments live; "" = StorageDisk (D14)
	WorkDir        string        // StorageDisk only: "" = os.TempDir()/vod-transcode; vod owns it (§7.4b)
	MaxConcurrent  int           // running ffmpeg processes; 0 = unlimited
	IdleTimeout    time.Duration // a run no request has used for this long is stopped; 0 = 60 s
	SegmentTimeout time.Duration // longest a request waits for its segment; 0 = 30 s
	CacheBytes     int64         // cap for finished segments; 0 = disk: min(4 GiB, 1/4 of WorkDir's filesystem), memory: 512 MiB (§7.4b)
	MaxAhead       int           // segments a run may get ahead of the last request before it pauses; 0 = 15
	Threads        int           // ffmpeg -threads; 0 = ffmpeg's default
	Preset         string        // x264 preset; "" = "veryfast"
	// HWAccel selects hardware encoding (backlog B8): "" or "none" = software;
	// "smart" = probe at startup and use hardware when it works and is fast
	// enough; or a backend name ("videotoolbox"). A named backend that fails its
	// probe leaves runs in software. The probe runs in the background, so streams
	// started before it ends are software, and a stream keeps its encoder.
	HWAccel string
	// HWDevice is the device the backend uses (a render node such as
	// /dev/dri/renderD128, or a CUDA index); "" = the backend default.
	HWDevice string
	// HWDecode is "" or "on" (decode and scale on the device where supported:
	// VideoToolbox, never with a burned-in subtitle) or "off". "" and "off" use
	// upload mode: software decode and scale, hardware encode.
	HWDecode string
	// HWMaxSessions caps the hardware streams alive at once; a stream that would
	// exceed it is encoded in software. 0 = unlimited.
	HWMaxSessions int
	// HWPrefer is "" or "efficiency" (the default: hardware, to save CPU) or
	// "speed" (every stream uses whichever encoder the probe measured fastest,
	// which can be software). A request with the X-Vod-Intent: bulk header is
	// treated as "speed" for that stream.
	HWPrefer string
}

// Storage is where finished transcoded segments are kept (server-wide). Both
// are caches: nothing is kept past Close.
type Storage string

const (
	StorageDisk   Storage = "disk"   // files under TranscodeOptions.WorkDir
	StorageMemory Storage = "memory" // vod's own memory; WorkDir is unused
)

// x264Presets are the names x264 accepts for --preset.
var x264Presets = map[string]bool{
	"ultrafast": true, "superfast": true, "veryfast": true, "faster": true,
	"fast": true, "medium": true, "slow": true, "slower": true,
	"veryslow": true, "placebo": true,
}

// validateTranscode rejects options that could never mean anything. It does not
// look at ffmpeg: the binary is checked when transcoding is set up (plan D10).
func validateTranscode(o TranscodeOptions) error {
	switch o.Storage {
	case "", StorageDisk, StorageMemory:
	default:
		return fmt.Errorf("vod: Options.Transcode.Storage %q: want %q or %q", o.Storage, StorageDisk, StorageMemory)
	}
	if o.IdleTimeout < 0 {
		return fmt.Errorf("vod: Options.Transcode.IdleTimeout %v is negative", o.IdleTimeout)
	}
	if o.SegmentTimeout < 0 {
		return fmt.Errorf("vod: Options.Transcode.SegmentTimeout %v is negative", o.SegmentTimeout)
	}
	if o.MaxConcurrent < 0 {
		return fmt.Errorf("vod: Options.Transcode.MaxConcurrent %d is negative", o.MaxConcurrent)
	}
	if o.CacheBytes < 0 {
		return fmt.Errorf("vod: Options.Transcode.CacheBytes %d is negative", o.CacheBytes)
	}
	if o.MaxAhead < 0 {
		return fmt.Errorf("vod: Options.Transcode.MaxAhead %d is negative", o.MaxAhead)
	}
	if o.Threads < 0 {
		return fmt.Errorf("vod: Options.Transcode.Threads %d is negative", o.Threads)
	}
	if err := (HWSettings{Accel: o.HWAccel, Device: o.HWDevice, Decode: o.HWDecode, MaxSessions: o.HWMaxSessions, Prefer: o.HWPrefer}).validate(); err != nil {
		return err
	}
	if o.Preset != "" && !x264Presets[o.Preset] {
		return fmt.Errorf("vod: Options.Transcode.Preset %q is not an x264 preset", o.Preset)
	}
	return nil
}

// IndexDialect selects the SQL flavour of Options.IndexDB. The zero value is
// invalid, so a forgotten dialect is a construction error rather than a guess.
type IndexDialect string

const (
	IndexSQLite   IndexDialect = "sqlite"
	IndexPostgres IndexDialect = "postgres"
)

// hookSink converts the internal event payloads to the public DTOs and
// delivers them through Hooks.request / Hooks.load. Those helpers recover
// panics; the user callable is wrapped here so the panic can also be logged
// before the helper swallows it.
type hookSink struct {
	hooks  Hooks
	logger *slog.Logger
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
				s.logger.Error(fmt.Sprintf("vod: OnRequest hook panic: %v", r))
			}
		}()
		user(e)
	}
	h.request(pub)
}

// transcodeInternal delivers a transcode event with the same panic logging as
// the other sinks. The engine's own event is converted where it is produced
// (B6 T8), so this takes the public type.
func (s *hookSink) transcodeInternal(ev TranscodeEvent) {
	if s.hooks.OnTranscode == nil {
		return
	}
	user := s.hooks.OnTranscode
	h := s.hooks
	h.OnTranscode = func(e TranscodeEvent) {
		defer func() {
			if r := recover(); r != nil {
				s.logger.Error(fmt.Sprintf("vod: OnTranscode hook panic: %v", r))
			}
		}()
		user(e)
	}
	h.transcode(ev)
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
				s.logger.Error(fmt.Sprintf("vod: OnLoad hook panic: %v", r))
			}
		}()
		user(e)
	}
	h.load(pub)
}

// Engine is a running vod instance. It owns the parsed-metadata cache, the
// source Files it holds, and the HTTP handler; create one with New and release
// it with Close.
type Engine struct {
	handler      http.Handler
	engine       *httpx.Engine
	logger       *slog.Logger
	closeTimeout time.Duration
	// transcodeOn is whether this engine can run transcodes: Options.Transcode
	// named an ffmpeg that passed Detect and Require. When it is false every
	// transcode Target is refused with transcode_unavailable and a -q URL is a
	// 404.
	transcodeOn bool
	// ffmpeg is what the detected binary reports (decoders, encoders); nil
	// unless transcoding is on. CanServe uses it to refuse an audio conversion
	// the binary cannot run.
	ffmpeg *ffargs.Info
	// transcode is nil unless transcoding is on. Close releases these in the
	// order the plan fixes (§7.7): manager first, then the loopback listener,
	// then the segment cache.
	transcode     *session.Manager
	loopServer    *loopback.Server
	segments      *store.Cache
	transcodeCaps *TranscodeCapabilities
	hw            *hwState // nil only when transcoding is off
}

// Handler returns the HTTP handler serving the library URL grammar
// (docs/api.md §6). It serves paths without a prefix, so mount it with
// http.StripPrefix when you need one. One handler serves many requests
// concurrently.
func (e *Engine) Handler() http.Handler { return e.handler }

// Probe reads id and returns its track list and, for Matroska and WebM, its
// Extra (tags, chapters, attachments), without going through the serving
// cache: it neither populates nor evicts a cached asset, and it fires no Hooks
// event. When Options.IndexDB is set, a cold MKV parse also saves its index, so
// a library scan at ingest warms the persistent tier.
//
// Errors match errors.Is: ErrNotFound for an unknown or unreadable ID,
// ErrUnsupportedFormat for a container the engine cannot read, and
// ErrUnsupportedCodec where a codec is the cause.
func (e *Engine) Probe(ctx context.Context, id string) (*MediaInfo, error) {
	asset, version, extra, err := e.engine.ProbeAssetExtra(ctx, id)
	if err != nil {
		return nil, err
	}
	info := mediaInfoFromAsset(asset, version)
	if extra != nil {
		info.Extra = extraFromMKV(extra)
	}
	return info, nil
}

// ReadAttachment returns the payload of attachment index, the position in
// MediaInfo.Extra.Attachments that Probe reported for id. The bytes are read
// from the Source on demand and never cached, so a large font costs nothing
// until it is read. The index is valid for the Version Probe reported: a
// changed file is re-read, and an index it no longer has is ErrNotFound. The
// caller must Close the reader.
func (e *Engine) ReadAttachment(ctx context.Context, id string, index int) (io.ReadCloser, error) {
	return e.engine.ReadAttachment(ctx, id, index)
}

// extraFromMKV converts the parsed Matroska extras to the public DTO. The
// DateUTC is RFC 3339 in UTC, or empty when Info has none.
func extraFromMKV(x *mkv.Extra) *Extra {
	out := &Extra{
		Title:       x.Title,
		MuxingApp:   x.MuxingApp,
		WritingApp:  x.WritingApp,
		Tags:        tagsFromMKV(x.Tags),
		Chapters:    chaptersFromMKV(x.Chapters),
		Attachments: attachmentsFromMKV(x.Attachments),
	}
	if !x.DateUTC.IsZero() {
		out.DateUTC = x.DateUTC.UTC().Format(time.RFC3339)
	}
	return out
}

func tagsFromMKV(in []mkv.Tag) []Tag {
	var out []Tag
	for _, t := range in {
		out = append(out, Tag{
			TargetType:      t.TargetType,
			TargetTypeValue: t.TargetTypeValue,
			TrackNumber:     t.TrackNumber,
			Items:           simpleTagsFromMKV(t.Items),
		})
	}
	return out
}

func simpleTagsFromMKV(in []mkv.SimpleTag) []SimpleTag {
	var out []SimpleTag
	for _, s := range in {
		out = append(out, SimpleTag{
			Name:     s.Name,
			Value:    s.Value,
			Language: s.Language,
			Default:  s.Default,
			Children: simpleTagsFromMKV(s.Children),
		})
	}
	return out
}

func chaptersFromMKV(in []mkv.Chapter) []Chapter {
	var out []Chapter
	for _, c := range in {
		out = append(out, Chapter{
			Edition:  c.Edition,
			UID:      c.UID,
			StartMS:  c.StartMS,
			EndMS:    c.EndMS,
			Title:    c.Title,
			Language: c.Language,
			Hidden:   c.Hidden,
			Children: chaptersFromMKV(c.Children),
		})
	}
	return out
}

func attachmentsFromMKV(in []mkv.Attachment) []Attachment {
	var out []Attachment
	for _, a := range in {
		out = append(out, Attachment{
			Index:       a.Index,
			Name:        a.Name,
			MimeType:    a.MimeType,
			Description: a.Description,
			SizeBytes:   a.SizeBytes,
			Offset:      a.Offset,
		})
	}
	return out
}

// Capabilities returns the capability matrix this build advertises: the
// package-level CapabilityMatrix plus, on an engine with transcoding enabled,
// the transcode rows and the Transcode section. The rows are only added when
// ffmpeg was detected and Options.Transcode was set, so an embedder that does
// not want transcoding advertises exactly the remux matrix.
// ErrTranscodeOff is returned by SetHardware when the engine was built without ffmpeg.
var ErrTranscodeOff = errors.New("vod: transcoding is off")

// SetHardware changes the hardware settings of a running engine. Streams that
// start from now on use them; a stream keeps the encoder it began with. Changing
// the device, or naming a backend the probe report does not list, runs a new
// probe in the background, and until it ends streams choose from the old report.
func (e *Engine) SetHardware(s HWSettings) error {
	if e.hw == nil {
		return ErrTranscodeOff
	}
	if err := s.validate(); err != nil {
		return err
	}
	e.hw.configure(s)
	return nil
}

func (e *Engine) Capabilities() Capabilities {
	caps := CapabilityMatrix()
	if e.transcodeCaps == nil {
		return caps
	}
	extra := e.hw.codecs()
	caps.Entries = append(caps.Entries, transcodeEntries(extra)...)
	sortCapabilityEntries(caps.Entries)
	tc := *e.transcodeCaps
	tc.VideoCodecs = append(append([]string{}, tc.VideoCodecs...), extra...)
	tc.HDR = e.hw.toneMapAny()
	tc.HWAccel = string(e.hw.active())
	tc.HWBackends = e.hw.report()
	caps.Transcode = &tc
	return caps
}

// CanServe reports whether t can serve info, the same answer as the
// package-level CanServe.
func (e *Engine) CanServe(info *MediaInfo, t Target) (Verdict, error) {
	if err := e.checkCodec(t); err != nil {
		return Verdict{}, err
	}
	return canServe(info, t, e.transcodeOn, e.hw.toneMapAny(), e.ffmpeg)
}

// Location returns the relative path of the manifest for id and t, the same
// answer as the package-level Location.
func (e *Engine) Location(id string, t Target) (string, error) {
	if err := e.checkCodec(t); err != nil {
		return "", err
	}
	return Location(id, t)
}

// Invalidate drops the cached metadata and held File for id. A request that
// already holds a lease keeps reading its own File; that File closes when the
// last lease is released. The next request reparses.
func (e *Engine) Invalidate(id string) { e.engine.Invalidate(id) }

// Close stops serving: it refuses new loads, waits for in-flight leases and
// background index writes, and closes their Files. The wait is bounded by
// Options.CloseTimeout; when it expires, remaining Files are force-closed and
// the returned error wraps ErrCloseTimeout.
//
// A normal Close returns as soon as the leases are released. Do not call
// Handler after Close; it answers 503.
//
// The transcode resources go in a fixed order (plan §7.7): the session Manager
// first, so every ffmpeg run stops and its source lease is released, then the
// loopback listener, then the segment cache, and only then the metadata cache.
// Closing the metadata cache earlier would wait on leases that only the runs
// can drop.
func (e *Engine) Close() error {
	var transcodeErr error
	if e.transcode != nil {
		ctx, cancel := context.WithTimeout(context.Background(), e.closeTimeout)
		e.hw.close()
		transcodeErr = e.transcode.Close(ctx)
		cancel()
	}
	if e.loopServer != nil {
		_ = e.loopServer.Close()
	}
	if e.segments != nil {
		_ = e.segments.Close()
	}
	if err := e.engine.CloseWithTimeout(e.closeTimeout); err != nil {
		return fmt.Errorf("%w: %v", ErrCloseTimeout, err)
	}
	if transcodeErr != nil {
		return fmt.Errorf("vod: close transcode: %w", transcodeErr)
	}
	return nil
}

// New builds an Engine over the configured Source (or a DirSource over the
// content root).
//
// The handler reads whole files and caches up to 64 parsed assets, so its
// resident memory grows with the size of recently served files - the v1
// design documented in docs/library.md and docs/backlog.md (performance work).
func New(opts Options) (*Engine, error) {
	if opts.Root != "" && opts.Source != nil {
		return nil, errors.New("vod: exactly one of Options.Root or Options.Source must be set")
	}
	if opts.Root == "" && opts.Source == nil {
		return nil, errors.New("vod: exactly one of Options.Root or Options.Source must be set")
	}
	if err := validateTranscode(opts.Transcode); err != nil {
		return nil, err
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
	engine.SetCacheSize(opts.CacheSize)
	engine.SetCacheBytes(opts.CacheBytes)
	// The dialect is resolved once and shared: the MKV index and the transcode
	// init cache both write into Options.IndexDB, and both must refuse a
	// missing or unknown dialect rather than guess.
	var dialect indexstore.Dialect
	if opts.IndexDB != nil {
		dialect, err = indexStoreDialect(opts.IndexDialect)
		if err != nil {
			return nil, err
		}
		store, err := indexstore.New(opts.IndexDB, dialect)
		if err != nil {
			return nil, fmt.Errorf("vod: open index store: %w", err)
		}
		engine.SetIndexStore(store)
	}

	logger := opts.Logger
	if logger == nil {
		logger = slog.Default()
	}
	engine.SetLogger(logger)
	sink := &hookSink{hooks: opts.Hooks, logger: logger}

	var (
		transcode     *session.Manager
		loopServer    *loopback.Server
		segments      *store.Cache
		transcodeCaps *TranscodeCapabilities
		hwst          *hwState
		ffInfo        *ffargs.Info
	)
	if opts.Transcode.FFmpegPath != "" {
		var err error
		ffInfo = new(ffargs.Info)
		transcode, loopServer, segments, transcodeCaps, hwst, err = newTranscode(
			opts.Transcode, opts.IndexDB, dialect, logger, sink.transcodeInternal, ffInfo)
		if err != nil {
			return nil, err
		}
	}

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
	cfg.Transcode = transcode
	closeTimeout := opts.CloseTimeout
	if closeTimeout <= 0 {
		closeTimeout = defaultCloseTimeout
	}
	return &Engine{
		handler:       server.NewWithConfig(engine, logger, cfg).Mux(),
		engine:        engine,
		logger:        logger,
		closeTimeout:  closeTimeout,
		transcodeOn:   transcode != nil,
		ffmpeg:        ffInfo,
		transcode:     transcode,
		loopServer:    loopServer,
		segments:      segments,
		transcodeCaps: transcodeCaps,
		hw:            hwst,
	}, nil
}

// defaultTranscodeDir is the WorkDir below os.TempDir() when neither
// TranscodeOptions.WorkDir nor an explicit directory is given (§7.4b).
const defaultTranscodeDir = "vod-transcode"

// newTranscode builds the transcode stack an engine owns: the detected ffmpeg,
// the init cache, the loopback listener ffmpeg reads and uploads through, the
// segment cache, and the session Manager. It fails rather than start half a
// stack: a missing binary, encoder, filter or decoder is a configuration error
// at startup (plan D10), not a surprise on the first play.
//
// indexDB and dialect are Options.IndexDB/Opts.IndexDialect already resolved
// (dialect is only meaningful when indexDB is set): the init cache's database
// tier is the same handle the MKV index uses (plan T10).
func newTranscode(o TranscodeOptions, indexDB *sql.DB, dialect indexstore.Dialect,
	logger *slog.Logger, onEvent func(TranscodeEvent), ffOut *ffargs.Info) (
	mgr *session.Manager, loop *loopback.Server, segments *store.Cache, caps *TranscodeCapabilities, hwst *hwState, err error,
) {
	path, err := exec.LookPath(o.FFmpegPath)
	if err != nil {
		return nil, nil, nil, nil, nil, fmt.Errorf("vod: transcode: ffmpeg %q: %w", o.FFmpegPath, err)
	}
	info, err := ffargs.Detect(context.Background(), path)
	if err != nil {
		return nil, nil, nil, nil, nil, fmt.Errorf("vod: transcode: %w", err)
	}
	if err := info.Require(); err != nil {
		return nil, nil, nil, nil, nil, fmt.Errorf("vod: transcode: %w", err)
	}
	*ffOut = info
	// The static decodable set is what CanServe advertises; a binary without one
	// of those decoders must not silently take transcode Targets it cannot run.
	if missing := missingTranscodeDecoders(info); len(missing) > 0 {
		return nil, nil, nil, nil, nil, fmt.Errorf(
			"vod: transcode: ffmpeg cannot decode %s, which the capability matrix advertises",
			strings.Join(missing, ", "))
	}

	loop, err = loopback.New(logger)
	if err != nil {
		return nil, nil, nil, nil, nil, err
	}
	inits, err := newInitCache(indexDB, dialect, logger)
	if err != nil {
		_ = loop.Close()
		return nil, nil, nil, nil, nil, err
	}
	storage := string(o.Storage)
	if storage == "" {
		storage = string(StorageDisk)
	}
	workDir := o.WorkDir
	if storage == string(StorageDisk) && workDir == "" {
		workDir = filepath.Join(os.TempDir(), defaultTranscodeDir)
	}
	segments, err = store.New(store.Config{
		Storage:    storage,
		WorkDir:    workDir,
		CacheBytes: o.CacheBytes,
		Logger:     logger,
	})
	if err != nil {
		_ = loop.Close()
		return nil, nil, nil, nil, nil, fmt.Errorf("vod: transcode: %w", err)
	}
	hwst = newHWState(o.HWAccel, o.HWPrefer, o.HWDevice, o.HWMaxSessions, path, info, logger)
	if hwst != nil {
		hwst.decode = o.HWDecode == "on"
	}
	mgr, err = session.New(session.Config{
		FFmpeg:         path,
		Cache:          segments,
		Inits:          inits,
		FFmpegVersion:  info.Version,
		MaxConcurrent:  o.MaxConcurrent,
		IdleTimeout:    o.IdleTimeout,
		SegmentTimeout: o.SegmentTimeout,
		MaxAhead:       o.MaxAhead,
		Threads:        o.Threads,
		Preset:         o.Preset,
		Policy:         policy.Choose,
		PolicyBase:     hwst.policyBase,
		Loopback:       loop,
		Logger:         logger,
		OnEvent: func(ev session.Event) {
			onEvent(transcodeEventFromSession(ev))
		},
	})
	if err != nil {
		hwst.close()
		_ = segments.Close()
		_ = loop.Close()
		return nil, nil, nil, nil, nil, fmt.Errorf("vod: transcode: %w", err)
	}
	logger.Info("transcode enabled",
		"ffmpeg", info.Version, "storage", storage, "dir", workDir,
		"max_concurrent", o.MaxConcurrent)
	return mgr, loop, segments, transcodeCapabilitiesFor(info), hwst, nil
}

// newInitCache builds the transcode init cache: the memory tier always, the
// database tier only when Options.IndexDB is set (never a requirement for the
// library). An init is one to two kilobytes, every segment of its stream
// depends on it and it must not change under a player that already holds
// segments, so it is pinned apart from the segment cache's byte budget and the
// two tiers are bounded by TTL and row count instead (plan T10, docs/library.md
// "Transcode init cache").
func newInitCache(db *sql.DB, dialect indexstore.Dialect, logger *slog.Logger) (initcache.Store, error) {
	mem := initcache.NewMemory(initcache.MemoryConfig{})
	if db == nil {
		logger.Info("transcode init cache", "tier", "memory")
		return mem, nil
	}
	sqlTier, err := initcache.NewSQL(db, dialect, initcache.SQLConfig{})
	if err != nil {
		return nil, fmt.Errorf("vod: transcode: open init cache: %w", err)
	}
	logger.Info("transcode init cache", "tier", "memory+"+dialect.String())
	return initcache.NewTiered(mem, sqlTier, logger), nil
}

// transcodeEventFromSession converts the session package's event to the public
// DTO. The internal spec.Spec becomes TranscodeSpec field by field, so the
// public type stays free of internal types.
func transcodeEventFromSession(ev session.Event) TranscodeEvent {
	return TranscodeEvent{
		Kind:    ev.Kind,
		ID:      ev.ID,
		Stream:  ev.Stream,
		Encoder: ev.Encoder,
		RunID:   ev.RunID,
		Spec: TranscodeSpec{
			VideoCodec:    ev.Spec.VideoCodec,
			MaxHeight:     ev.Spec.MaxHeight,
			MaxBitrateBPS: ev.Spec.MaxBitrateBPS,
			BurnSubtitle:  ev.Spec.BurnSubtitle,
		},
		StartSegment: ev.StartSegment,
		Segments:     ev.Segments,
		Reason:       ev.Reason,
		Duration:     ev.Duration,
		Err:          ev.Err,
		Running:      ev.Running,
	}
}

// defaultCloseTimeout is Options.CloseTimeout's zero value: long enough for a
// slow remote File to finish, short enough that a stuck lease cannot hang a
// process shutdown forever.
const defaultCloseTimeout = 30 * time.Second

// indexStoreDialect maps the public dialect to the store's. An unset or
// unknown dialect is an error when IndexDB is set, never a silent guess.
func indexStoreDialect(d IndexDialect) (indexstore.Dialect, error) {
	switch d {
	case IndexSQLite:
		return indexstore.SQLite, nil
	case IndexPostgres:
		return indexstore.Postgres, nil
	}
	return 0, fmt.Errorf("vod: Options.IndexDialect is required when IndexDB is set (got %q)", d)
}

// checkCodec refuses a HEVC or AV1 transcode the hardware cannot encode: these
// codecs have no software encoder (backlog B8 P7), so they are offered only
// when a probe passed them.
func (e *Engine) checkCodec(t Target) error {
	if t.Transcode == nil || !spec.FMP4Only(t.Transcode.VideoCodec) {
		return nil
	}
	if slices.Contains(e.hw.codecs(), t.Transcode.VideoCodec) {
		return nil
	}
	return fmt.Errorf("%w: no hardware encoder for %s", ErrUnsupportedFormat, t.Transcode.VideoCodec)
}
