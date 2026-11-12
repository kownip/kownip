// Package tmdb is a metadata.Provider backed by The Movie Database (TMDB) API v3.
package tmdb

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/platform/secrets"
)

const (
	defaultBaseURL  = "https://api.themoviedb.org/3"
	maxBody         = 10 << 20
	maxRetryAfter   = 10 * time.Second
	max429Retries   = 3
	max5xxRetries   = 2
	defaultBackoff  = 300 * time.Millisecond
	userAgent       = "moss"
	posterSize      = "w780"
	backdropSize    = "original"
	fallbackImgSize = "original"
)

// Config configures a Client.
type Config struct {
	APIKey     secrets.Secret // v3 API key or v4 read access token; unset => ErrNotConfigured
	BaseURL    string         // default "https://api.themoviedb.org/3"; tests point it at httptest
	HTTPClient *http.Client   // default: 15s timeout
	Language   string         // default "en-US"
	Region     string         // ISO 3166-1, default "US"; used to pick the certification
	// Limiter holds requests back to the configured rate (Q15); nil means no
	// limit. Requests whose ctx carries metadata.WithTaskTraffic use the
	// task share.
	Limiter *Limiter
}

// Client implements metadata.Provider.
type Client struct {
	key      secrets.Secret
	base     string
	hc       *http.Client
	language string
	region   string
	backoff  time.Duration // base delay between 5xx retries
	limiter  *Limiter

	cfgMu sync.Mutex
	imgs  *imageConfig // cached /configuration; only set on success

	collMu    sync.Mutex
	overviews map[int]string // collection id -> overview, cached on success
}

var _ metadata.Provider = (*Client)(nil)

// New applies defaults to cfg and returns a Client.
func New(cfg Config) *Client {
	c := &Client{
		key:       cfg.APIKey,
		base:      strings.TrimRight(cfg.BaseURL, "/"),
		hc:        cfg.HTTPClient,
		language:  cfg.Language,
		region:    cfg.Region,
		backoff:   defaultBackoff,
		limiter:   cfg.Limiter,
		overviews: map[int]string{},
	}
	if c.base == "" {
		c.base = defaultBaseURL
	}
	if c.hc == nil {
		c.hc = &http.Client{Timeout: 15 * time.Second}
	}
	if c.language == "" {
		c.language = "en-US"
	}
	if c.region == "" {
		c.region = "US"
	}
	return c
}

func (c *Client) Name() string { return "tmdb" }

// get performs an authenticated GET and returns the body of a 200 response.
// Errors never contain the API key: transport errors are unwrapped from
// *url.Error (which embeds the full URL, including api_key) and the status
// errors only mention the path.
func (c *Client) get(ctx context.Context, path string, q url.Values) ([]byte, error) {
	if !c.key.IsSet() {
		return nil, metadata.ErrNotConfigured
	}
	key := c.key.Reveal()
	bearer := strings.HasPrefix(key, "eyJ") // v4 read access token (JWT)
	if q == nil {
		q = url.Values{}
	}
	if !bearer {
		q.Set("api_key", key)
	}
	u := c.base + path + "?" + q.Encode()

	var n429, n5xx int
	for {
		req, err := http.NewRequestWithContext(ctx, http.MethodGet, u, nil)
		if err != nil {
			// Not wrapped: a *url.Error here would carry the URL.
			return nil, fmt.Errorf("tmdb: build request for %s", path)
		}
		req.Header.Set("User-Agent", userAgent)
		req.Header.Set("Accept", "application/json")
		if bearer {
			req.Header.Set("Authorization", "Bearer "+key)
		}
		if c.limiter != nil {
			if err := c.limiter.Wait(ctx, metadata.IsTaskTraffic(ctx)); err != nil {
				return nil, err
			}
		}
		resp, err := c.hc.Do(req)
		if err != nil {
			var ue *url.Error
			if errors.As(err, &ue) {
				err = ue.Err
			}
			if ctx.Err() != nil {
				return nil, fmt.Errorf("tmdb: GET %s: %w", path, err)
			}
			return nil, fmt.Errorf("tmdb: GET %s: %w: %w", path, metadata.ErrUnavailable, err)
		}
		body, rerr := io.ReadAll(io.LimitReader(resp.Body, maxBody+1))
		resp.Body.Close()
		if rerr != nil {
			return nil, fmt.Errorf("tmdb: read %s: %w", path, rerr)
		}
		if len(body) > maxBody {
			return nil, fmt.Errorf("tmdb: GET %s: response exceeds %d bytes", path, maxBody)
		}

		switch sc := resp.StatusCode; {
		case sc == http.StatusOK:
			return body, nil
		case sc == http.StatusNotFound:
			return nil, fmt.Errorf("tmdb: GET %s: %w", path, metadata.ErrNotFound)
		case sc == http.StatusUnauthorized || sc == http.StatusForbidden:
			return nil, fmt.Errorf("tmdb: GET %s: HTTP %d: API key or token rejected", path, sc)
		case sc == http.StatusTooManyRequests && n429 < max429Retries:
			n429++
			if err := sleep(ctx, retryAfter(resp.Header.Get("Retry-After"))); err != nil {
				return nil, err
			}
		case sc >= 500 && n5xx < max5xxRetries:
			n5xx++
			if err := sleep(ctx, c.backoff*time.Duration(n5xx)); err != nil {
				return nil, err
			}
		case sc == http.StatusTooManyRequests || sc >= 500:
			return nil, fmt.Errorf("tmdb: GET %s: HTTP %d: %w", path, sc, metadata.ErrUnavailable)
		default:
			return nil, fmt.Errorf("tmdb: GET %s: HTTP %d", path, sc)
		}
	}
}

// retryAfter parses a Retry-After header (seconds or HTTP date), capped at
// maxRetryAfter. A missing or bad value waits one second.
func retryAfter(h string) time.Duration {
	d := time.Second
	if s, err := strconv.Atoi(strings.TrimSpace(h)); err == nil {
		d = time.Duration(s) * time.Second
	} else if t, err := http.ParseTime(h); err == nil {
		d = time.Until(t)
	}
	return min(max(d, 0), maxRetryAfter)
}

func sleep(ctx context.Context, d time.Duration) error {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-t.C:
		return nil
	}
}

type imageConfig struct {
	baseURL       string
	posterSizes   []string
	backdropSizes []string
	stillSizes    []string
}

// images returns the cached /configuration, fetching it on first use. The
// lock is held across the fetch so concurrent callers share one request.
func (c *Client) images(ctx context.Context) (*imageConfig, error) {
	c.cfgMu.Lock()
	defer c.cfgMu.Unlock()
	if c.imgs != nil {
		return c.imgs, nil
	}
	body, err := c.get(ctx, "/configuration", nil)
	if err != nil {
		return nil, err
	}
	var r struct {
		Images struct {
			SecureBaseURL string   `json:"secure_base_url"`
			PosterSizes   []string `json:"poster_sizes"`
			BackdropSizes []string `json:"backdrop_sizes"`
			StillSizes    []string `json:"still_sizes"`
		} `json:"images"`
	}
	if err := json.Unmarshal(body, &r); err != nil {
		return nil, fmt.Errorf("tmdb: decode configuration: %w", err)
	}
	if r.Images.SecureBaseURL == "" {
		return nil, errors.New("tmdb: configuration has no secure_base_url")
	}
	c.imgs = &imageConfig{r.Images.SecureBaseURL, r.Images.PosterSizes, r.Images.BackdropSizes, r.Images.StillSizes}
	return c.imgs, nil
}

// searchPosterSize is the poster size of a search result: a list thumbnail.
const searchPosterSize = "w185"

// PosterURL implements metadata.PosterResolver for the poster_path of a
// search result.
func (c *Client) PosterURL(ctx context.Context, path string) (string, error) {
	if path == "" {
		return "", nil
	}
	ic, err := c.images(ctx)
	if err != nil {
		return "", err
	}
	return strings.TrimRight(ic.baseURL, "/") + "/" + pickSize(ic.posterSizes, searchPosterSize) + "/" + strings.TrimLeft(path, "/"), nil
}

// pickSize returns want if TMDB advertises it, else "original".
func pickSize(sizes []string, want string) string {
	for _, s := range sizes {
		if s == want {
			return s
		}
	}
	return fallbackImgSize
}
