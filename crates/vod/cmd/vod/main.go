// Command vod is the VOD server: content root + listen address in, HLS/DASH
// out. All request logic lives in internal/httpx; this file only parses
// flags, logs startup, and shuts down gracefully.
package main

import (
	"context"
	"flag"
	"log"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/kownip/vod"
	"github.com/kownip/vod/internal/httpx"
)

func main() {
	root := flag.String("root", "tests/corpus/files", "content root serving the source files")
	listen := flag.String("listen", "127.0.0.1:8080", "listen address")
	segmentDuration := flag.Uint64("segment-duration", 4000, "segment duration in milliseconds (vod_segment_duration)")
	pprofAddr := flag.String("pprof", "",
		"serve net/http/pprof on this address (e.g. 127.0.0.1:6060); off by default (backlog C3)")
	cacheValidate := flag.Bool("cache-validate", false,
		"reparse a cached file when its size or mtime changed (PLAN.md D5; off by default because the "+
			"reference validates nothing and the fidelity gates measure that staleness)")
	flag.Parse()

	logger := log.New(os.Stderr, "vod: ", log.LstdFlags|log.Lmicroseconds)

	handler, err := vod.New(vod.Options{
		Root:              *root,
		SegmentDurationMS: *segmentDuration,
		CacheValidation:   *cacheValidate,
		Logger:            logger,
	})
	if err != nil {
		logger.Fatalf("%v", err)
	}
	if *cacheValidate {
		logger.Printf("metadata cache validation ON (size+mtime); the reference default is OFF")
	}
	srv := &http.Server{
		Addr:              *listen,
		Handler:           handler,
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
	logger.Printf("stopped")
}
