package search

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
)

// Online search (decision Q1a, task 13.7) asks every configured metadata
// provider, stores each result in titles_metadata, and answers once all of
// them have replied. Type-ahead never calls it: it runs only when a user asks
// to search online.

// OnlineProvider searches one remote metadata source. kind is KindMovie or
// KindSeries.
type OnlineProvider interface {
	Name() string
	Search(ctx context.Context, kind, query string, year int) ([]OnlineResult, error)
}

// ErrProviderNotConfigured is what an OnlineProvider returns when it has no
// credentials; it is skipped rather than counted as a failure.
var ErrProviderNotConfigured = errors.New("search: provider not configured")

// OnlineResult is one search result from a provider.
type OnlineResult struct {
	ProviderID       string
	Title            string
	OriginalTitle    string
	OriginalLanguage string
	Year             int
	Date             string
	Overview         string
	PosterURL        string
	Popularity       float64
}

// OnlineStore stores provider results as titles_metadata rows.
type OnlineStore interface {
	UpsertTitleMetadata(ctx context.Context, t *catalog.TitleMetadata) error
}

// OnlinePolicy is the part of online search an administrator configures.
type OnlinePolicy struct {
	// UsersAllowed lets users who are not administrators search online. It is
	// the online search permission, granted to everyone by default.
	UsersAllowed bool
	// PerMinute caps the requests one user sends to the providers in a
	// minute; cached answers do not count. 0 means no cap.
	PerMinute int
}

// DefaultOnlinePolicy is the policy without stored settings.
var DefaultOnlinePolicy = OnlinePolicy{UsersAllowed: true, PerMinute: 10}

// OnlineCacheTTL is how long the answer to one query is reused, so the same
// query repeated does not spend provider quota again.
const OnlineCacheTTL = 10 * time.Minute

var (
	errOnlineForbidden = errors.New("search: online search is not allowed for this user")
	errNoProviders     = errors.New("search: no metadata provider is configured")
)

// rateLimited carries how long to wait.
type rateLimited struct{ wait time.Duration }

func (e rateLimited) Error() string { return "search: online search rate limit reached" }

// Online runs online searches.
type Online struct {
	index     *Index
	store     OnlineStore
	providers []OnlineProvider
	policy    func() OnlinePolicy
	now       func() time.Time

	mu    sync.Mutex
	cache map[string]cached // provider|kind|query|year -> answer
	sent  map[string][]time.Time
}

type cached struct {
	ids []string // titles_metadata ids in provider order
	at  time.Time
}

// NewOnline builds an online search over providers. policy is read on every
// request; nil means DefaultOnlinePolicy.
func NewOnline(index *Index, store OnlineStore, providers []OnlineProvider, policy func() OnlinePolicy) *Online {
	if policy == nil {
		policy = func() OnlinePolicy { return DefaultOnlinePolicy }
	}
	return &Online{index: index, store: store, providers: providers, policy: policy, now: time.Now,
		cache: map[string]cached{}, sent: map[string][]time.Time{}}
}

// WithOnline serves GET /api/v1/search/online from o.
func (h *Handler) WithOnline(o *Online) *Handler {
	h.online = o
	return h
}

// ProviderStatus reports how one provider answered.
type ProviderStatus struct {
	Name    string `json:"name"`
	OK      bool   `json:"ok"`
	Cached  bool   `json:"cached"`
	Results int    `json:"results"`
	Error   string `json:"error,omitempty"`
}

type onlineAnswer struct {
	ids       []string
	providers []ProviderStatus
}

// search asks the providers (or the cache) and stores the results.
func (o *Online) search(ctx context.Context, user identity.User, query string, kinds []string, year int) (onlineAnswer, error) {
	policy := o.policy()
	if !user.IsAdmin && !policy.UsersAllowed {
		return onlineAnswer{}, errOnlineForbidden
	}
	folded := fold(query)
	type job struct {
		provider OnlineProvider
		kind     string
		key      string
	}
	var jobs []job
	misses := 0
	o.mu.Lock()
	now := o.now()
	for k, c := range o.cache {
		if now.Sub(c.at) > OnlineCacheTTL {
			delete(o.cache, k)
		}
	}
	for _, p := range o.providers {
		for _, kind := range kinds {
			key := p.Name() + "|" + kind + "|" + folded + "|" + strconv.Itoa(year)
			jobs = append(jobs, job{p, kind, key})
			if _, ok := o.cache[key]; !ok {
				misses++
			}
		}
	}
	if misses > 0 && policy.PerMinute > 0 {
		recent := o.sent[user.ID][:0]
		for _, t := range o.sent[user.ID] {
			if now.Sub(t) < time.Minute {
				recent = append(recent, t)
			}
		}
		o.sent[user.ID] = recent
		if len(recent) >= policy.PerMinute {
			wait := time.Minute - now.Sub(recent[0])
			o.mu.Unlock()
			return onlineAnswer{}, rateLimited{wait: wait}
		}
		o.sent[user.ID] = append(recent, now)
	}
	o.mu.Unlock()

	type outcome struct {
		job     job
		ids     []string
		cached  bool
		skipped bool
		err     error
	}
	results := make([]outcome, len(jobs))
	var wg sync.WaitGroup
	for i, j := range jobs {
		o.mu.Lock()
		c, ok := o.cache[j.key]
		o.mu.Unlock()
		if ok {
			results[i] = outcome{job: j, ids: c.ids, cached: true}
			continue
		}
		wg.Add(1)
		go func(i int, j job) {
			defer wg.Done()
			res, err := j.provider.Search(ctx, j.kind, query, year)
			if errors.Is(err, ErrProviderNotConfigured) {
				results[i] = outcome{job: j, skipped: true}
				return
			}
			if err != nil {
				results[i] = outcome{job: j, err: err}
				return
			}
			ids, err := o.storeResults(ctx, j.provider.Name(), j.kind, res)
			results[i] = outcome{job: j, ids: ids, err: err}
			if err == nil {
				o.mu.Lock()
				o.cache[j.key] = cached{ids: ids, at: o.now()}
				o.mu.Unlock()
			}
		}(i, j)
	}
	wg.Wait()

	var ans onlineAnswer
	status := map[string]*ProviderStatus{}
	var order []string
	failed, answered := 0, 0
	seen := map[string]bool{}
	for _, r := range results {
		name := r.job.provider.Name()
		st := status[name]
		if st == nil {
			st = &ProviderStatus{Name: name, OK: true, Cached: true}
			status[name] = st
			order = append(order, name)
		}
		switch {
		case r.skipped:
			st.OK, st.Cached, st.Error = false, false, "not configured"
			continue
		case r.err != nil:
			failed++
			st.OK, st.Cached, st.Error = false, false, r.err.Error()
			continue
		}
		answered++
		st.Cached = st.Cached && r.cached
		st.Results += len(r.ids)
		for _, id := range r.ids {
			if !seen[id] {
				seen[id] = true
				ans.ids = append(ans.ids, id)
			}
		}
	}
	for _, name := range order {
		ans.providers = append(ans.providers, *status[name])
	}
	if answered == 0 && failed == 0 {
		return ans, errNoProviders
	}
	if answered == 0 {
		return ans, fmt.Errorf("search: every provider failed")
	}
	return ans, nil
}

// storeResults upserts results as titles_metadata rows (search results never
// overwrite a row filled from a details call) and returns their ids.
func (o *Online) storeResults(ctx context.Context, provider, kind string, res []OnlineResult) ([]string, error) {
	sort.SliceStable(res, func(i, j int) bool { return res[i].Popularity > res[j].Popularity })
	ids := make([]string, 0, len(res))
	for _, r := range res {
		if r.ProviderID == "" || strings.TrimSpace(r.Title) == "" {
			continue
		}
		t := catalog.TitleMetadata{
			Kind: kind, Provider: provider, ProviderID: r.ProviderID, Title: r.Title,
			OriginalTitle: r.OriginalTitle, OriginalLanguage: r.OriginalLanguage, Year: r.Year, Date: r.Date,
			Overview: r.Overview, PosterURL: r.PosterURL, Popularity: r.Popularity, FetchedAt: o.now(),
		}
		if err := o.store.UpsertTitleMetadata(ctx, &t); err != nil {
			return nil, err
		}
		ids = append(ids, t.ID)
	}
	return ids, nil
}

// hitsFor turns titles_metadata ids into hits for the caller: the library's
// hit when a library the caller can see holds the title, a discovery hit
// otherwise. The order of ids is kept.
func (x *Index) hitsFor(ctx context.Context, ids []string, scope Scope) ([]Hit, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	var args []any
	visible := ""
	if !scope.All {
		if len(scope.Libraries) == 0 {
			visible = " AND 1 = 0"
		} else {
			visible = " AND d.library_id IN (" + placeholders(len(scope.Libraries)) + ")"
			args = append(args, anyArgs(scope.Libraries)...)
		}
	}
	query := `SELECT d.kind, d.ref_id, d.library_id, l.name, d.title, d.year, d.discovery, d.metadata_id,
		d.provider, d.provider_id, d.poster_url
		FROM search_docs d LEFT JOIN libraries l ON l.id = d.library_id
		WHERE ((d.discovery = 0 AND d.searchable = 1` + visible + ` AND d.metadata_id IN (` + placeholders(len(ids)) + `))
		   OR (d.discovery = 1 AND d.ref_id IN (` + placeholders(len(ids)) + `)))
		ORDER BY d.kind, d.ref_id`
	args = append(args, anyArgs(ids)...)
	args = append(args, anyArgs(ids)...)
	rows, err := x.db.QueryContext(ctx, x.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("search: online hits: %w", err)
	}
	defer rows.Close()
	local := map[string]Hit{}
	disc := map[string]Hit{}
	for rows.Next() {
		var (
			h                                  Hit
			libName, metaID, prov, pid, poster sql.NullString
			year                               sql.NullInt64
			discovery                          int
		)
		if err := rows.Scan(&h.Kind, &h.ID, &h.LibraryID, &libName, &h.Title, &year, &discovery, &metaID,
			&prov, &pid, &poster); err != nil {
			return nil, fmt.Errorf("search: online hits: %w", err)
		}
		h.LibraryName, h.Year, h.Tier, h.Matched = libName.String, int(year.Int64), TierOther, FieldTitle
		if discovery == 1 {
			h.Discovery, h.Provider, h.ProviderID, h.PosterURL = true, prov.String, pid.String, poster.String
			disc[h.ID] = h
		} else if _, dup := local[metaID.String]; !dup {
			local[metaID.String] = h
		}
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("search: online hits: %w", err)
	}
	var out []Hit
	for _, id := range ids {
		if h, ok := local[id]; ok {
			out = append(out, h)
		} else if h, ok := disc[id]; ok {
			out = append(out, h)
		}
	}
	if err := x.markArt(ctx, out); err != nil {
		return nil, err
	}
	return out, nil
}

// --- GET /api/v1/search/online --------------------------------------------------

type onlineResponse struct {
	Items     []hitJSON        `json:"items"`
	Providers []ProviderStatus `json:"providers"`
}

func (h *Handler) searchOnline(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	text := strings.TrimSpace(values.Get("q"))
	if fold(text) == "" {
		return api.BadRequest("invalid_query", "q is required")
	}
	if utf8.RuneCountInString(text) > maxQueryLen {
		return api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}
	kinds := []string{KindMovie, KindSeries}
	if raw, ok := values["kind"]; ok {
		kinds = nil
		for _, v := range raw {
			for _, k := range strings.Split(v, ",") {
				k = strings.TrimSpace(k)
				if k != KindMovie && k != KindSeries {
					return api.BadRequest("invalid_kind", "kind must be movie or series")
				}
				if !containsKind(kinds, k) {
					kinds = append(kinds, k)
				}
			}
		}
	}
	year := 0
	if raw := values.Get("year"); raw != "" {
		if year, err = strconv.Atoi(raw); err != nil || year < 1800 || year > 2200 {
			return api.BadRequest("invalid_year", "year must be a 4-digit year")
		}
	}
	user, ok := identity.UserFrom(r.Context())
	if !ok {
		return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
	}

	ans, err := h.online.search(r.Context(), user, text, kinds, year)
	var limited rateLimited
	switch {
	case errors.As(err, &limited):
		w.Header().Set("Retry-After", strconv.Itoa(int(limited.wait.Seconds())+1))
		return api.Errorf(http.StatusTooManyRequests, "rate_limited", "too many online searches; try again later")
	case errors.Is(err, errOnlineForbidden):
		return api.Errorf(http.StatusForbidden, "online_search_disabled", "online search is turned off for users")
	case errors.Is(err, errNoProviders):
		return api.Errorf(http.StatusServiceUnavailable, "no_providers", "no metadata provider is configured")
	case err != nil:
		return api.Errorf(http.StatusBadGateway, "provider_error", "no metadata provider answered").WithDetails(ans.providers)
	}
	all, libs, err := identity.VisibleLibraries(r.Context(), h.access)
	if err != nil {
		return err
	}
	hits, err := h.index.hitsFor(r.Context(), ans.ids, Scope{All: all, Libraries: libs})
	if err != nil {
		return err
	}
	out := onlineResponse{Items: make([]hitJSON, 0, len(hits)), Providers: ans.providers}
	for _, hit := range hits {
		out.Items = append(out.Items, toHitJSON(hit))
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}
