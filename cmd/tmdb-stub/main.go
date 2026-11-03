// Command tmdb-stub serves a stand-in for the TMDB API from a small built-in
// catalogue (internal/catalog/metadata/tmdb/tmdbstub), so a local moss can
// match titles and run online search without the real API. Point moss at it
// with MOSS_TMDB_BASE_URL and any non-empty MOSS_TMDB_API_KEY.
package main

import (
	"flag"
	"fmt"
	"log"
	"net/http"

	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
)

func main() {
	addr := flag.String("addr", "127.0.0.1:18090", "listen address")
	flag.Parse()
	fmt.Printf("tmdb-stub: serving on http://%s\n", *addr)
	log.Fatal(http.ListenAndServe(*addr, tmdbstub.Handler(nil)))
}
