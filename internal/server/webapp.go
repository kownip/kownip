package server

import (
	"net/http"
	"strings"

	"github.com/kownip/moss/internal/platform/api"
)

// mountWebApp serves the built web app at /app/ from dir, and the redirects
// that send the root and the old admin paths into it. It registers nothing when
// dir is empty, so a server without MOSS_WEB_DIR is unchanged.
//
// The app is a hash-router app: every route is index.html plus a fragment, so
// there is no fallback to index.html for unknown paths. The routes are not
// gated: the page itself is public, and it asks the API for the session.
func mountWebApp(mux *api.Mux, dir string) {
	if dir == "" {
		return
	}
	files := webAppHeaders(http.StripPrefix("/app", http.FileServer(http.Dir(dir))))
	mux.Handle("GET /app/", files)
	mux.Handle("GET /app", http.RedirectHandler("/app/", http.StatusPermanentRedirect))
	mux.Handle("GET /{$}", http.RedirectHandler("/app/", http.StatusFound))
	toAdmin := http.RedirectHandler("/app/#/admin/", http.StatusPermanentRedirect)
	mux.Handle("GET /admin", toAdmin)
	mux.Handle("GET /admin/", toAdmin)
}

// webAppHeaders sets the cache policy of the web app's files. index.html and
// config.json change with every deploy, so the browser revalidates them. The
// files under assets/ carry a content hash in their names, so they never change
// and can be cached for good. Anything else is revalidated.
func webAppHeaders(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasPrefix(r.URL.Path, "/app/assets/") {
			w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
		} else {
			w.Header().Set("Cache-Control", "no-cache")
		}
		next.ServeHTTP(w, r)
	})
}
