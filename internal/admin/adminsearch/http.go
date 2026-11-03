// Package adminsearch serves GET /api/v1/admin/search, the search box of the
// admin site (search decisions Q1, Q2, Q3; task 13.8). It is a separate
// endpoint from the in-app search and only administrators may call it. It
// finds admin settings and pages (by name and label, then description, with
// typos tolerated), files by raw path, users, roles and jobs.
package adminsearch

import (
	"context"
	"log/slog"
	"net/http"
	"net/url"
	"path"
	"sort"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/registry"
)

const (
	defaultLimit = 8
	maxLimit     = 50
	maxQueryLen  = 200
)

// Kinds the admin search returns, in response order.
var Kinds = []string{"page", "setting", "user", "role", "file", "job"}

// File, User, Role and Job are the records the sources return.
type File struct {
	ID, LibraryID, LibraryName, Path, OwnerKind, OwnerID string
	Removed                                              bool
}

type User struct {
	ID, Username, DisplayName string
	IsAdmin, Disabled         bool
}

type Role struct{ ID, Name string }

type Job struct {
	ID, Kind, Key, State string
	CreatedAt            time.Time
}

// Sources are the data the admin search reads. internal/app wires them.
type Sources struct {
	Settings []registry.Entry // admin.settings.*
	Pages    []registry.Entry // admin.pages.*
	Files    func(ctx context.Context, query string, limit int) ([]File, error)
	Users    func(ctx context.Context) ([]User, error)
	Roles    func(ctx context.Context) ([]Role, error)
	Jobs     func() []Job
	// LibraryName names a library id, so a job reads "Scan · Films".
	LibraryName func(ctx context.Context, id string) string
}

type Handler struct {
	src Sources
	log *slog.Logger
}

func New(src Sources, log *slog.Logger) *Handler { return &Handler{src: src, log: log} }

func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/search", api.Handle(h.search, h.log))
}

type segment struct {
	Text  string `json:"text"`
	Match bool   `json:"match"`
}

type hit struct {
	Kind     string    `json:"kind"`
	ID       string    `json:"id"`
	Title    string    `json:"title"`
	Subtitle string    `json:"subtitle"`
	Matched  string    `json:"matched"`
	Page     string    `json:"page,omitempty"`
	Snippet  []segment `json:"snippet,omitempty"`
}

func (h *Handler) search(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	q := strings.TrimSpace(values.Get("q"))
	if q == "" {
		return api.BadRequest("invalid_query", "q is required")
	}
	if utf8.RuneCountInString(q) > maxQueryLen {
		return api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}
	limit := defaultLimit
	if raw := values.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > maxLimit {
			return api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLimit)
		}
		limit = n
	}
	want := map[string]bool{}
	if raw, ok := values["kind"]; ok {
		for _, v := range raw {
			for _, k := range strings.Split(v, ",") {
				want[strings.TrimSpace(k)] = true
			}
		}
	} else {
		for _, k := range Kinds {
			want[k] = true
		}
	}

	ctx := r.Context()
	items := []hit{}
	add := func(hs []hit) {
		if len(hs) > limit {
			hs = hs[:limit]
		}
		items = append(items, hs...)
	}
	if want["page"] {
		add(registryHits(h.src.Pages, q))
	}
	if want["setting"] {
		add(registryHits(h.src.Settings, q))
	}
	terms := strings.Fields(strings.ToLower(q))
	contains := func(s string) bool {
		s = strings.ToLower(s)
		for _, t := range terms {
			if !strings.Contains(s, t) {
				return false
			}
		}
		return true
	}
	if want["user"] && h.src.Users != nil {
		users, err := h.src.Users(ctx)
		if err != nil {
			return err
		}
		var hs []hit
		for _, u := range users {
			if !contains(u.Username + " " + u.DisplayName) {
				continue
			}
			sub := []string{}
			if u.DisplayName != "" && u.DisplayName != u.Username {
				sub = append(sub, u.DisplayName)
			}
			if u.IsAdmin {
				sub = append(sub, "Administrator")
			}
			if u.Disabled {
				sub = append(sub, "Disabled")
			}
			hs = append(hs, hit{Kind: "user", ID: u.ID, Title: u.Username, Subtitle: strings.Join(append(sub, "User"), " · "), Matched: "name"})
		}
		add(hs)
	}
	if want["role"] && h.src.Roles != nil {
		roles, err := h.src.Roles(ctx)
		if err != nil {
			return err
		}
		var hs []hit
		for _, ro := range roles {
			if contains(ro.Name) {
				hs = append(hs, hit{Kind: "role", ID: ro.ID, Title: ro.Name, Subtitle: "Role", Matched: "name"})
			}
		}
		add(hs)
	}
	if want["file"] && h.src.Files != nil {
		files, err := h.src.Files(ctx, q, limit)
		if err != nil {
			return err
		}
		var hs []hit
		for _, f := range files {
			sub := f.LibraryName + " · " + path.Dir(f.Path)
			if f.Removed {
				sub += " · Removed"
			}
			hs = append(hs, hit{Kind: "file", ID: f.ID, Title: path.Base(f.Path), Subtitle: sub, Matched: "path"})
		}
		add(hs)
	}
	if want["job"] && h.src.Jobs != nil {
		jobs := h.src.Jobs()
		sort.SliceStable(jobs, func(i, j int) bool { return jobs[i].CreatedAt.After(jobs[j].CreatedAt) })
		var hs []hit
		for _, j := range jobs {
			name := j.Key
			if h.src.LibraryName != nil {
				if n := h.src.LibraryName(ctx, j.Key); n != "" {
					name = n
				}
			}
			if !contains(j.Kind + " " + name + " " + j.State) {
				continue
			}
			hs = append(hs, hit{Kind: "job", ID: j.ID, Title: strings.ToUpper(j.Kind[:1]) + j.Kind[1:] + " · " + name,
				Subtitle: "Job · " + j.State, Matched: "name"})
		}
		add(hs)
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func registryHits(entries []registry.Entry, q string) []hit {
	var out []hit
	for _, m := range registry.Search(entries, q) {
		sub := "Settings"
		if m.Kind == "page" {
			sub = "Page"
		}
		if m.Page != "" && m.Kind == "setting" {
			sub += " · " + strings.ToUpper(m.Page[:1]) + m.Page[1:]
		}
		h := hit{Kind: m.Kind, ID: m.Name, Title: m.Label, Subtitle: sub, Matched: m.Matched, Page: m.Page}
		if m.Matched == registry.FieldDescription {
			h.Snippet = []segment{{Text: m.Description}}
		}
		out = append(out, h)
	}
	return out
}

// Pages is the admin pages registry (admin.pages.*). The admin site owns the
// pages; the entries only name them so the search can find them.
var Pages = []registry.Entry{
	{Kind: "page", Name: "admin.pages.dashboard", Label: "Dashboard", Page: "dashboard", Description: "Server health, resources, active streams and recent activity."},
	{Kind: "page", Name: "admin.pages.libraries", Label: "Libraries", Page: "libraries", Description: "Add, scan and refresh media libraries."},
	{Kind: "page", Name: "admin.pages.jobs", Label: "Jobs", Page: "jobs", Description: "Scans, metadata refreshes and search reindexes, with their logs."},
	{Kind: "page", Name: "admin.pages.activity", Label: "Activity", Page: "activity", Description: "Recent server events."},
	{Kind: "page", Name: "admin.pages.streams", Label: "Streams", Page: "streams", Description: "Who is watching what, and transcoding."},
	{Kind: "page", Name: "admin.pages.users", Label: "Users", Page: "users", Description: "Accounts, passwords, administrators and disabled users."},
	{Kind: "page", Name: "admin.pages.roles", Label: "Roles", Page: "roles", Description: "Roles and the libraries they grant."},
	{Kind: "page", Name: "admin.pages.settings", Label: "Settings", Page: "settings", Description: "Server configuration."},
}
