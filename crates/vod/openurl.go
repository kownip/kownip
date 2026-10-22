package vod

// OpenURL (stage 8 item 4, docs/api.md §1): the media-server pattern is to map
// an ID to a URL and hand it to OpenURL, so remote storage is a Source without
// vod knowing anything about it.
//
// The URL is a bearer credential (a WebDAV or presigned object-store link): it
// is never part of a returned error, a log line or a cache key. The File reads
// with ranged GETs through a small read-ahead window so the MKV cluster scan
// does not become thousands of requests.

import (
	"context"
	"net/http"

	"github.com/kownip/vod/internal/source/httpfile"
)

// ErrRangeUnsupported reports a remote server that answers a ranged GET with
// 200 instead of a partial response; such a server cannot back a File.
var ErrRangeUnsupported = httpfile.ErrRangeUnsupported

// OpenURL returns a File for url. Size, ModTime and Version come from the first
// response (Content-Length, Last-Modified, ETag); a nil client means
// http.DefaultClient.
func OpenURL(ctx context.Context, url string, c *http.Client) (File, error) {
	return httpfile.Open(ctx, url, c)
}
