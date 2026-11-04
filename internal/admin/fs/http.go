package fs

import (
	"log/slog"
	"net"
	"net/http"

	"github.com/kownip/moss/internal/platform/api"
)

// Handler serves GET /api/v1/admin/fs.
type Handler struct {
	svc *Service
	log *slog.Logger
}

// New builds the handler with the default entry cap. log may be nil.
func New(log *slog.Logger) *Handler {
	return &Handler{svc: NewService(MaxEntries), log: log}
}

// Routes registers the endpoint on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/fs", api.Handle(h.list, h.log))
}

// entryJSON is the wire shape of one Entry.
type entryJSON struct {
	Name string `json:"name"`
	Path string `json:"path"`
}

type listingJSON struct {
	Path      string      `json:"path"`
	Parent    *string     `json:"parent"`
	Entries   []entryJSON `json:"entries"`
	Truncated bool        `json:"truncated"`
}

func (h *Handler) list(w http.ResponseWriter, r *http.Request) error {
	// Until accounts exist, a directory listing is served only to the machine
	// running moss, like settings writes. It names host directories.
	if !peerLoopback(r.RemoteAddr) {
		return api.Errorf(http.StatusForbidden, "loopback_only",
			"the directory browser is available only from a loopback address until accounts exist")
	}
	p := "/"
	if q := r.URL.Query(); q.Has("path") {
		p = q.Get("path")
	}
	listing, err := h.svc.List(p)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, toJSON(listing))
	return nil
}

func toJSON(l Listing) listingJSON {
	entries := make([]entryJSON, 0, len(l.Entries))
	for _, e := range l.Entries {
		entries = append(entries, entryJSON{Name: e.Name, Path: e.Path})
	}
	return listingJSON{Path: l.Path, Parent: l.Parent, Entries: entries, Truncated: l.Truncated}
}

// peerLoopback reports whether addr (an http.Request RemoteAddr) is a loopback
// peer. It mirrors internal/admin/settings, which keeps its copy unexported.
func peerLoopback(addr string) bool {
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		host = addr
	}
	if host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}

// PeerLoopback reports whether addr (an http.Request RemoteAddr) is a loopback
// peer, for endpoints that name host directories until accounts exist.
func PeerLoopback(addr string) bool { return peerLoopback(addr) }
