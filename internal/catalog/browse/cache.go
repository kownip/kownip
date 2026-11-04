package browse

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"hash"
	"net/http"
	"strings"

	"github.com/kownip/moss/internal/catalog"
)

// titleCacheControl is what a title or row response may be cached for. It is
// private: the result depends on the libraries the user may see.
const titleCacheControl = "private, max-age=60"

// revalidate sets the caching headers of a title or row response and, when the
// client already holds the response, writes a 304 and reports true. The ETag
// comes from the stamps of the libraries in scope and the request, so a 304
// needs no title query. Call it after the request is validated: a 304 must
// stand for a 200.
func (h *Handler) revalidate(w http.ResponseWriter, r *http.Request, scope catalog.TitleScope) (bool, error) {
	stamps, err := h.store.LibraryStamps(r.Context(), scope.All, scope.Libraries)
	if err != nil {
		return false, err
	}
	etag := titleETag(r.URL.Path, r.URL.RawQuery, stamps)
	w.Header().Set("ETag", etag)
	w.Header().Set("Cache-Control", titleCacheControl)
	if !ifNoneMatch(r, etag) {
		return false, nil
	}
	w.WriteHeader(http.StatusNotModified)
	return true, nil
}

// titleETag hashes the route, its query string and the stamp of each library in
// scope. Any change to those changes the tag.
func titleETag(path, rawQuery string, stamps []catalog.LibraryStamp) string {
	var h hash.Hash = sha256.New()
	fmt.Fprintf(h, "%s?%s\n", path, rawQuery)
	for _, st := range stamps {
		fmt.Fprintf(h, "%s %d\n", st.ID, st.UpdatedAt)
	}
	return `"` + hex.EncodeToString(h.Sum(nil))[:32] + `"`
}

// ifNoneMatch reports whether the request's If-None-Match names etag, under
// the weak comparison GET uses.
func ifNoneMatch(r *http.Request, etag string) bool {
	for _, header := range r.Header.Values("If-None-Match") {
		for _, tag := range strings.Split(header, ",") {
			tag = strings.TrimPrefix(strings.TrimSpace(tag), "W/")
			if tag == "*" || tag == etag {
				return true
			}
		}
	}
	return false
}
