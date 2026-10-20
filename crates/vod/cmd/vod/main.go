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

	"vodserver/internal/httpx"
	"vodserver/internal/httpx/server"
)

func main() {
	root := flag.String("root", "tests/corpus/files", "content root serving the source files")
	listen := flag.String("listen", "127.0.0.1:8080", "listen address")
	segmentDuration := flag.Uint64("segment-duration", 4000, "segment duration in milliseconds (vod_segment_duration)")
	cacheValidate := flag.Bool("cache-validate", false,
		"reparse a cached file when its size or mtime changed (PLAN.md D5; off by default because the "+
			"reference validates nothing and the fidelity gates measure that staleness)")
	flag.Parse()

	logger := log.New(os.Stderr, "vod: ", log.LstdFlags|log.Lmicroseconds)

	abs := *root
	if st, err := os.Stat(abs); err != nil || !st.IsDir() {
		logger.Fatalf("content root %q is not a directory: %v", abs, err)
	}

	engine, err := httpx.NewEngine(abs, *segmentDuration)
	if err != nil {
		logger.Fatalf("invalid segment configuration: %v", err)
	}
	engine.SetCacheValidation(*cacheValidate)
	if *cacheValidate {
		logger.Printf("metadata cache validation ON (size+mtime); the reference default is OFF")
	}
	srv := &http.Server{
		Addr:              *listen,
		Handler:           server.New(engine, logger).Mux(),
		ReadHeaderTimeout: 10 * time.Second,
		IdleTimeout:       60 * time.Second,
	}

	go func() {
		logger.Printf("listening on http://%s serving %s (segment %dms)", *listen, abs, *segmentDuration)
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
	logger.Printf("stopped")
}
