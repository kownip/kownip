// Command vod is the VOD server: content root + listen address in, HLS/DASH
// out. All request logic lives in internal/httpx; this file only parses
// flags, logs startup, and shuts down gracefully.
package main

import (
	"context"
	"crypto/subtle"
	"database/sql"
	"flag"
	"fmt"
	"log"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"github.com/kownip/vod"
	"github.com/kownip/vod/internal/httpx"

	_ "modernc.org/sqlite"
)

// legacyGrammarHandler rewrites the pre-stage-2b URL grammar
//
//	/local/<proto>/content/<id>/<artifact>
//
// to the library grammar
//
//	/<proto>/<id>/<artifact>
//
// so the dev curl commands in docs/request-flow.md keep working against the
// binary. It works on the escaped path, so an escaped slash inside an ID stays
// one segment. Paths in the new grammar pass through untouched.
type legacyGrammarHandler struct {
	next http.Handler
}

func (h legacyGrammarHandler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if escaped, ok := rewriteLegacyPath(r.URL.EscapedPath()); ok {
		if p, err := url.PathUnescape(escaped); err == nil {
			r = r.Clone(r.Context())
			r.URL.Path = p
			if escaped == p {
				r.URL.RawPath = ""
			} else {
				r.URL.RawPath = escaped
			}
		}
	}
	h.next.ServeHTTP(w, r)
}

// rewriteLegacyPath maps an escaped legacy path to the escaped new-grammar
// path. It reports false for anything that is not exactly the legacy shape,
// leaving the router to answer 404 for it.
func rewriteLegacyPath(escapedPath string) (string, bool) {
	parts := strings.Split(strings.TrimPrefix(escapedPath, "/"), "/")
	if len(parts) != 5 || parts[0] != "local" || parts[2] != "content" ||
		parts[1] == "" || parts[3] == "" || parts[4] == "" {
		return "", false
	}
	return "/" + parts[1] + "/" + parts[3] + "/" + parts[4], true
}

func main() {
	if len(os.Args) > 1 && os.Args[1] == "hwtest" {
		os.Exit(hwtestMain(os.Args[2:], os.Stdout, os.Stderr))
	}
	root := flag.String("root", "tests/corpus/files", "content root serving the source files")
	listen := flag.String("listen", "127.0.0.1:8080", "listen address")
	segmentDuration := flag.Uint64("segment-duration", 4000, "segment duration in milliseconds (vod_segment_duration)")
	pprofAddr := flag.String("pprof", "",
		"serve net/http/pprof on this address (e.g. 127.0.0.1:6060); off by default (backlog C3)")
	cacheValidate := flag.Bool("cache-validate", false,
		"deprecated: accepted and ignored; cache validation is always on (see -revalidate)")
	revalidate := flag.Duration("revalidate", 2*time.Second,
		"re-check a cached file's File.Version after this interval; negative = every request")
	indexDB := flag.String("index-db", "",
		"path to a SQLite database for the persistent MKV index (empty = memory tier only)")
	closeTimeout := flag.Duration("close-timeout", 30*time.Second,
		"how long shutdown waits for in-flight requests before force-closing their files")
	authToken := flag.String("auth-token", "",
		"test/dev only: when set, every request must carry `Authorization: Bearer <token>` (401 without, 403 for a wrong token)")
	ffmpeg := flag.String("ffmpeg", "",
		"ffmpeg binary for transcoding (empty disables it; a bare name is resolved through PATH)")
	transcodeStorage := flag.String("transcode-storage", "",
		"where transcoded segments live: disk or memory (empty = disk)")
	transcodeDir := flag.String("transcode-dir", "",
		"work directory for disk segment storage (empty = os.TempDir()/vod-transcode)")
	transcodeCache := flag.Int64("transcode-cache", 0,
		"segment cache cap in bytes (0 = 4 GiB from disk, 512 MiB in memory)")
	transcodeMax := flag.Int("transcode-max", 0,
		"maximum concurrent ffmpeg processes (0 = unlimited)")
	hwaccel := flag.String("hwaccel", "",
		"hardware encoding: none, smart (probe, use when it works and is fast enough) or a backend name such as videotoolbox")
	hwaccelDevice := flag.String("hwaccel-device", "", "device for the hardware backend, e.g. /dev/dri/renderD128 or a CUDA index (default: the backend's own)")
	hwaccelDecode := flag.String("hwaccel-decode", "", "hardware decode: on or off (default on where supported)")
	hwaccelMax := flag.Int("hwaccel-max", 0, "maximum concurrent hardware streams; more fall to software (0 = unlimited)")
	hwaccelPrefer := flag.String("hwaccel-prefer", "", "efficiency (default: use hardware to save CPU) or speed (use whichever encoder measured fastest)")
	logLevel := flag.String("log-level", "info",
		"minimum level of vod's own log: debug, info, warn or error (debug logs every request)")
	flag.Parse()

	logger := log.New(os.Stderr, "vod: ", log.LstdFlags|log.Lmicroseconds)
	level, err := parseLogLevel(*logLevel)
	if err != nil {
		logger.Fatalf("%v", err)
	}
	slogger := slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: level}))
	if *cacheValidate {
		logger.Printf("-cache-validate is deprecated: cache validation is always on (see -revalidate)")
	}

	var db *sql.DB
	if *indexDB != "" {
		var err error
		db, err = openIndexDB(*indexDB)
		if err != nil {
			logger.Fatalf("index database %q: %v", *indexDB, err)
		}
		defer db.Close()
	}

	transcode, err := transcodeOptions(*ffmpeg, *transcodeStorage, *transcodeDir, *transcodeCache, *transcodeMax, *hwaccel, *hwaccelDevice, *hwaccelDecode, *hwaccelMax, *hwaccelPrefer)
	if err != nil {
		logger.Fatalf("%v", err)
	}

	engine, err := vod.New(vod.Options{
		Root:              *root,
		SegmentDurationMS: *segmentDuration,
		RevalidateAfter:   *revalidate,
		IndexDB:           db,
		IndexDialect:      vod.IndexSQLite,
		Logger:            slogger,
		CloseTimeout:      *closeTimeout,
		Authorizer:        bearerAuthorizer(*authToken),
		Transcode:         transcode,
	})
	if err != nil {
		logger.Fatalf("%v", err)
	}
	srv := &http.Server{
		Addr:              *listen,
		Handler:           legacyGrammarHandler{next: engine.Handler()},
		ReadHeaderTimeout: 10 * time.Second,
		IdleTimeout:       60 * time.Second,
	}

	var pprofSrv *http.Server
	if *pprofAddr != "" {
		pprofSrv = &http.Server{
			Addr:              *pprofAddr,
			Handler:           httpx.PprofHandler(),
			ReadHeaderTimeout: 10 * time.Second,
		}
		go func() {
			logger.Printf("pprof on http://%s (not exposed on the content listener)", *pprofAddr)
			if err := pprofSrv.ListenAndServe(); err != nil && err != http.ErrServerClosed {
				logger.Fatalf("pprof listen: %v", err)
			}
		}()
	}

	go func() {
		logger.Printf("listening on http://%s serving %s (segment %dms)", *listen, *root, *segmentDuration)
		if err := srv.ListenAndServe(); err != nil && err != http.ErrServerClosed {
			logger.Fatalf("listen: %v", err)
		}
	}()

	stop := make(chan os.Signal, 1)
	signal.Notify(stop, syscall.SIGINT, syscall.SIGTERM)
	<-stop
	logger.Printf("shutting down")

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := srv.Shutdown(ctx); err != nil {
		logger.Fatalf("shutdown: %v", err)
	}
	if pprofSrv != nil {
		if err := pprofSrv.Shutdown(ctx); err != nil {
			logger.Printf("pprof shutdown: %v", err)
		}
	}
	if err := engine.Close(); err != nil {
		logger.Printf("close: %v", err)
	}
	logger.Printf("stopped")
}

// parseLogLevel maps -log-level to a slog level. An unknown word is an error,
// not a silent fallback to Info.
func parseLogLevel(s string) (slog.Level, error) {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "debug":
		return slog.LevelDebug, nil
	case "info":
		return slog.LevelInfo, nil
	case "warn":
		return slog.LevelWarn, nil
	case "error":
		return slog.LevelError, nil
	}
	return 0, fmt.Errorf("-log-level %q: want debug, info, warn or error", s)
}

// openIndexDB opens (and creates when absent) the SQLite database behind
// -index-db. cmd/vod is an application, so it may import the driver; the vod
// package does not.
func openIndexDB(path string) (*sql.DB, error) {
	db, err := sql.Open("sqlite", path)
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(4)
	if err := db.Ping(); err != nil {
		_ = db.Close()
		return nil, err
	}
	return db, nil
}

// transcodeOptions turns the transcode flags into Options.Transcode. An empty
// -ffmpeg disables transcoding; any non-empty value enables it, so -ffmpeg
// alone is a complete configuration with the documented defaults. A bare name
// is resolved through PATH and a path is checked here, so a typo fails at
// startup rather than on the first play.
func transcodeOptions(ffmpeg, storage, dir string, cacheBytes int64, maxConcurrent int, hwaccel, hwaccelDevice, hwaccelDecode string, hwaccelMax int, hwaccelPrefer string) (vod.TranscodeOptions, error) {
	o := vod.TranscodeOptions{
		Storage:       vod.Storage(storage),
		WorkDir:       dir,
		CacheBytes:    cacheBytes,
		MaxConcurrent: maxConcurrent,
		HWAccel:       hwaccel,
		HWDevice:      hwaccelDevice,
		HWDecode:      hwaccelDecode,
		HWMaxSessions: hwaccelMax,
		HWPrefer:      hwaccelPrefer,
	}
	if ffmpeg == "" {
		return o, nil
	}
	path, err := exec.LookPath(ffmpeg)
	if err != nil {
		return vod.TranscodeOptions{}, fmt.Errorf("-ffmpeg %q: %w", ffmpeg, err)
	}
	o.FFmpegPath = path
	return o, nil
}

// bearerAuthorizer is a fixed-token Authorizer for tests and local runs (the
// regression suite's token mode). Empty token = no authorizer. A missing or
// malformed Authorization header is 401; a wrong token is 403.
func bearerAuthorizer(token string) vod.Authorizer {
	if token == "" {
		return nil
	}
	return func(r *http.Request, id string) error {
		h := r.Header.Get("Authorization")
		got, ok := strings.CutPrefix(h, "Bearer ")
		if !ok || got == "" {
			return vod.ErrUnauthorized
		}
		if subtle.ConstantTimeCompare([]byte(got), []byte(token)) != 1 {
			return vod.ErrForbidden
		}
		return nil
	}
}
