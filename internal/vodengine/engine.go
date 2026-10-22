// Package vodengine is the boundary between moss and the vod packaging engine:
// the Engine interface moss codes against, plus vod's public types re-exported
// under this package's name. *vod.Engine implements Engine; stub/ implements it
// for tests.
package vodengine

import (
	"context"
	"net/http"
)

// Engine is the vod contract moss depends on.
type Engine interface {
	Handler() http.Handler                                    // serves /<hls|hlsfmp4|dash>/<id>/<artifact>, NO prefix; mount with http.StripPrefix
	Probe(ctx context.Context, id string) (*MediaInfo, error) // ingest: container facts + tracks; never cached by vod; warms vod's MKV index
	Capabilities() Capabilities
	CanServe(info *MediaInfo, t Target) (Verdict, error)
	Location(id string, t Target) (string, error) // relative path, e.g. "hls/9f3a/master.m3u8"; you prepend mount/origin and sign it
	Invalidate(id string)                         // call when a file changes/is replaced/deleted
	Close() error
}
