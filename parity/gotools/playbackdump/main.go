// Command playbackdump records what Go moss serves on /video/ for a fixed set
// of playback starts, so the Rust port's answers can be compared with it.
//
// It copies two vod corpus files into a temporary library, scans them through
// the real vod engine, starts playback for the hls/fmp4, hls/mpegts and
// dash/fmp4 profiles plus a subtitle profile, and follows the signed links:
// master (or DASH manifest), media playlist, init, one segment and one subtitle
// file. For each request it records the status, the Content-Type and the
// SHA-256 of the body; nothing random (ids, tokens, timestamps) is recorded.
//
// Usage: playbackdump <corpus-dir> <output.json>
package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"

	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/server"
)

type step struct {
	Role        string `json:"role"`
	Status      int    `json:"status"`
	ContentType string `json:"content_type"`
	SHA256      string `json:"sha256"`
}

type playbackCase struct {
	Name     string `json:"name"`
	Requests []step `json:"requests"`
}

type fixture struct {
	Note  string         `json:"note"`
	Cases []playbackCase `json:"cases"`
}

const (
	// mainFile and subtitleFile are the two corpus files and the names they are
	// copied to, so both sides resolve the same movie.
	mainFile     = "avc_aac.mkv"
	subtitleFile = "avc_aac_subs.mkv"
	mainTitle    = "Example Movie"
	subsTitle    = "Subtitle Movie"

	profileHLSFMP4   = `{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}`
	profileHLSMPEGTS = `{"protocols":["hls"],"packagers":["mpegts"],"video_codecs":["h264"],"audio_codecs":["aac"]}`
	profileDASHFMP4  = `{"protocols":["dash"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}`
)

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "usage: playbackdump <corpus-dir> <output.json>")
		os.Exit(2)
	}
	corpus, output := os.Args[1], os.Args[2]
	if err := run(corpus, output); err != nil {
		fmt.Fprintln(os.Stderr, "playbackdump:", err)
		os.Exit(1)
	}
}

func run(corpus, output string) error {
	libraryDir, err := os.MkdirTemp("", "playback-lib-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(libraryDir)
	dataDir, err := os.MkdirTemp("", "playback-data-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(dataDir)
	for _, file := range []struct{ from, to string }{
		{mainFile, mainTitle + ".mkv"},
		{subtitleFile, subsTitle + ".mkv"},
	} {
		raw, err := os.ReadFile(filepath.Join(corpus, file.from))
		if err != nil {
			return fmt.Errorf("read %s: %w", file.from, err)
		}
		if err := os.WriteFile(filepath.Join(libraryDir, file.to), raw, 0o644); err != nil {
			return err
		}
	}

	ctx := context.Background()
	cfg := config.Config{
		HTTPAddr:   "127.0.0.1:0",
		DataDir:    dataDir,
		DBDriver:   "sqlite",
		DBDSN:      filepath.Join(dataDir, "moss.db"),
		LogLevel:   "error",
		SigningKey: secrets.New("playback-parity-signing-key"),
		// FFmpegPath "" keeps transcoding off; every case remuxes.
		SegmentDurationMS: 4000,
	}
	a, err := app.New(ctx, cfg, app.Deps{Logger: slog.New(slog.NewTextHandler(io.Discard, nil))})
	if err != nil {
		return err
	}
	defer a.Close()
	ts := httptest.NewServer(server.New(a))
	defer ts.Close()

	// Playback start needs a signed-in user; /video/ answers to the signed link.
	user, err := a.Users.Create(ctx, "admin", "", "correct horse battery", true)
	if err != nil {
		return err
	}
	session, err := a.Users.CreateSession(ctx, user.ID, time.Hour)
	if err != nil {
		return err
	}
	client := &http.Client{Transport: bearer{token: session.Token, next: http.DefaultTransport}}

	library := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: libraryDir}
	if err := a.Store.CreateLibrary(ctx, &library); err != nil {
		return err
	}
	job, _, err := a.Scans.Start(ctx, library.ID, "")
	if err != nil {
		return err
	}
	deadline := time.Now().Add(2 * time.Minute)
	for {
		current, err := a.Tasks.Store().GetJob(ctx, job.ID)
		if err != nil {
			return err
		}
		if !current.State.Active() {
			if current.State != tasksJobCompleted {
				return fmt.Errorf("scan job ended %s: %s", current.State, current.Error)
			}
			break
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("scan job still %s", current.State)
		}
		time.Sleep(20 * time.Millisecond)
	}

	movies, err := a.Store.ListMovies(ctx, library.ID)
	if err != nil {
		return err
	}
	byTitle := map[string]catalog.Movie{}
	for _, movie := range movies {
		byTitle[movie.Title] = movie
	}
	main, ok := byTitle[mainTitle]
	if !ok {
		return fmt.Errorf("no movie %q after the scan: %v", mainTitle, titles(byTitle))
	}
	subs, ok := byTitle[subsTitle]
	if !ok {
		return fmt.Errorf("no movie %q after the scan: %v", subsTitle, titles(byTitle))
	}

	cases := []struct {
		name    string
		movie   catalog.Movie
		profile string
		subs    bool
	}{
		{"hls-fmp4", main, profileHLSFMP4, false},
		{"hls-mpegts", main, profileHLSMPEGTS, false},
		{"dash-fmp4", main, profileDASHFMP4, false},
		{"subtitle", subs, profileHLSFMP4, true},
	}

	var out fixture
	out.Note = "Go moss /video/ answers for the playback parity check (scripts/playback-parity.md)"
	for _, c := range cases {
		body := fmt.Sprintf(`{"profile":%s,"preferences":{"subtitle_mode":"%s","subtitle_languages":["eng"]}}`,
			c.profile, map[bool]string{true: "on", false: "off"}[c.subs])
		started, err := startPlayback(client, ts.URL, c.movie.ID, body)
		if err != nil {
			return fmt.Errorf("%s: %w", c.name, err)
		}
		steps, err := follow(ts.URL, started, c.subs)
		if err != nil {
			return fmt.Errorf("%s: %w", c.name, err)
		}
		out.Cases = append(out.Cases, playbackCase{Name: c.name, Requests: steps})
	}

	raw, err := json.MarshalIndent(out, "", " ")
	if err != nil {
		return err
	}
	raw = append(raw, '\n')
	return os.WriteFile(output, raw, 0o644)
}

const tasksJobCompleted = "completed"

func titles(byTitle map[string]catalog.Movie) []string {
	out := make([]string, 0, len(byTitle))
	for title := range byTitle {
		out = append(out, title)
	}
	sort.Strings(out)
	return out
}

type startResponse struct {
	URL      string `json:"url"`
	Protocol string `json:"protocol"`
	Packager string `json:"packager"`
	Subtitle *struct {
		URL string `json:"url"`
	} `json:"subtitle"`
}

func startPlayback(client *http.Client, base, movieID, body string) (startResponse, error) {
	resp, err := client.Post(base+"/api/v1/items/"+movieID+"/playback", "application/json", strings.NewReader(body))
	if err != nil {
		return startResponse{}, err
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(resp.Body)
	if err != nil {
		return startResponse{}, err
	}
	if resp.StatusCode != http.StatusOK {
		return startResponse{}, fmt.Errorf("playback = %d: %s", resp.StatusCode, raw)
	}
	var started startResponse
	if err := json.Unmarshal(raw, &started); err != nil {
		return startResponse{}, err
	}
	return started, nil
}

// follow fetches the master (or manifest), the media playlist, the init, one
// segment and, when asked, the subtitle document.
func follow(base string, started startResponse, wantSubtitle bool) ([]step, error) {
	steps := make([]step, 0, 6)
	master, err := fetch(base, started.URL)
	if err != nil {
		return nil, err
	}
	steps = append(steps, master.step)

	text := string(master.body)
	switch started.Protocol {
	case "hls":
		if media := hlsMedia(text); media != "" {
			mediaURL := resolve(started.URL, media)
			fetched, err := fetch(base, mediaURL)
			if err != nil {
				return nil, err
			}
			steps = append(steps, fetched.step)
			text = string(fetched.body)
			masterPath = mediaURL
		}
		if init := hlsInit(text); init != "" {
			fetched, err := fetch(base, resolve(masterPath, init))
			if err != nil {
				return nil, err
			}
			steps = append(steps, fetched.step)
		}
		if segment := hlsSegment(text); segment != "" {
			fetched, err := fetch(base, resolve(masterPath, segment))
			if err != nil {
				return nil, err
			}
			steps = append(steps, fetched.step)
		}
	case "dash":
		init, segment, err := dashArtifacts(text)
		if err != nil {
			return nil, err
		}
		if init != "" {
			fetched, err := fetch(base, resolve(started.URL, init))
			if err != nil {
				return nil, err
			}
			steps = append(steps, fetched.step)
		}
		if segment != "" {
			fetched, err := fetch(base, resolve(started.URL, segment))
			if err != nil {
				return nil, err
			}
			steps = append(steps, fetched.step)
		}
	default:
		return nil, fmt.Errorf("unknown protocol %q", started.Protocol)
	}

	if wantSubtitle {
		if started.Subtitle == nil || started.Subtitle.URL == "" {
			return nil, fmt.Errorf("no subtitle document in the start answer")
		}
		fetched, err := fetch(base, started.Subtitle.URL)
		if err != nil {
			return nil, err
		}
		steps = append(steps, fetched.step)
	}
	return steps, nil
}

// masterPath is the URL of the list the init and segment references resolve
// against. It is a package variable because follow is the only caller.
var masterPath string

// bearer adds the session token to every request.
type bearer struct {
	token string
	next  http.RoundTripper
}

func (b bearer) RoundTrip(request *http.Request) (*http.Response, error) {
	clone := request.Clone(request.Context())
	clone.Header.Set("Authorization", "Bearer "+b.token)
	return b.next.RoundTrip(clone)
}

type fetched struct {
	step step
	body []byte
}

func fetch(base, target string) (fetched, error) {
	resp, err := http.Get(base + target) //nolint:gosec // the URL is the server's own signed link
	if err != nil {
		return fetched{}, err
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return fetched{}, err
	}
	sum := sha256.Sum256(body)
	return fetched{
		step: step{
			Role:        roleOf(target),
			Status:      resp.StatusCode,
			ContentType: resp.Header.Get("Content-Type"),
			SHA256:      hex.EncodeToString(sum[:]),
		},
		body: body,
	}, nil
}

// roleOf names the artifact a URL asks for, without the ids.
func roleOf(target string) string {
	name := path.Base(target)
	switch {
	case strings.HasSuffix(name, ".m3u8"):
		if strings.Contains(name, "master") {
			return "master"
		}
		return "media"
	case strings.HasSuffix(name, ".mpd"):
		return "manifest"
	case strings.HasSuffix(name, ".sup"), strings.HasSuffix(name, ".ass"), strings.HasSuffix(name, ".vtt"):
		return "subtitle"
	case strings.Contains(name, "init"), strings.Contains(name, "init-"):
		return "init"
	default:
		return "segment"
	}
}

// resolve returns ref relative to the directory of from.
func resolve(from, ref string) string {
	parsed, err := url.Parse(ref)
	if err == nil && parsed.IsAbs() {
		return ref
	}
	directory := path.Dir(from)
	return path.Join(directory, ref)
}

var streamInf = regexp.MustCompile(`(?m)^#EXT-X-STREAM-INF`)

// hlsMedia returns the first media playlist a master names, or "".
func hlsMedia(text string) string {
	lines := strings.Split(text, "\n")
	seen := false
	for _, line := range lines {
		line = strings.TrimSpace(line)
		if streamInf.MatchString(line) {
			seen = true
			continue
		}
		if seen && line != "" && !strings.HasPrefix(line, "#") {
			return line
		}
	}
	return ""
}

var extMapURI = regexp.MustCompile(`#EXT-X-MAP:URI="([^"]+)"`)

// hlsInit returns the init segment a media playlist names, or "".
func hlsInit(text string) string {
	if m := extMapURI.FindStringSubmatch(text); len(m) == 2 {
		return m[1]
	}
	return ""
}

// hlsSegment returns the first segment a media playlist lists, or "".
func hlsSegment(text string) string {
	for _, line := range strings.Split(text, "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		return line
	}
	return ""
}

var (
	representation = regexp.MustCompile(`(?s)<Representation\b([^>]*)>`)
	initialization = regexp.MustCompile(`initialization="([^"]+)"`)
	mediaTemplate  = regexp.MustCompile(`media="([^"]+)"`)
	startNumber    = regexp.MustCompile(`startNumber="(\d+)"`)
	timelineStart  = regexp.MustCompile(`<S\b[^>]*\bt="(\d+)"`)
	attribute      = regexp.MustCompile(`(\w+)="([^"]*)"`)
)

// dashArtifacts returns the init and first segment a DASH manifest names.
func dashArtifacts(text string) (init, segment string, err error) {
	m := representation.FindStringSubmatch(text)
	if m == nil {
		return "", "", fmt.Errorf("DASH manifest has no Representation")
	}
	attrs := map[string]string{}
	for _, pair := range attribute.FindAllStringSubmatch(m[1], -1) {
		attrs[pair[1]] = pair[2]
	}
	number := "1"
	if m := startNumber.FindStringSubmatch(text); len(m) == 2 {
		number = m[1]
	}
	timeValue := "0"
	if m := timelineStart.FindStringSubmatch(text); len(m) == 2 {
		timeValue = m[1]
	}
	expand := func(template string) string {
		out := strings.ReplaceAll(template, "$RepresentationID$", attrs["id"])
		out = strings.ReplaceAll(out, "$Bandwidth$", attrs["bandwidth"])
		out = strings.ReplaceAll(out, "$Number$", number)
		out = strings.ReplaceAll(out, "$Time$", timeValue)
		return out
	}
	if m := initialization.FindStringSubmatch(text); len(m) == 2 {
		init = expand(m[1])
	}
	if m := mediaTemplate.FindStringSubmatch(text); len(m) == 2 {
		segment = expand(m[1])
	}
	return init, segment, nil
}
