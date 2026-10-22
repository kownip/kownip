package vod_test

import (
	"crypto/sha256"
	"encoding/hex"
	"net/http/httptest"
	"testing"

	"github.com/kownip/vod"
)

// The WebM init segment embeds a TrackUID hashed from a canonical request
// URI (internal/httpx/webm.go). A URL-grammar change must not move it: a
// player that cached an init segment would otherwise see different bytes under
// the same logical stream. These hashes were measured on the build before the
// grammar cutover (/local/dash/content/<file>/...).
func TestWebMInitBytesStableAcrossGrammar(t *testing.T) {
	dir := snapshotCorpusDir(t)
	e, err := vod.New(vod.Options{Root: dir})
	if err != nil {
		t.Fatal(err)
	}
	h := e.Handler()
	for _, c := range []struct{ file, artifact, sha string }{
		{"vp9_opus.mkv", "init-v1-x3.webm", "670da85d4710853c14ee8455d10cc69a76b86aeeab763c23825ba036ac6d8657"},
		{"vp9_opus.mkv", "init-a1-x3.webm", "824551339e9b6af49bc50367cb2fadfee58ed6a41121c094b6d55432232fb260"},
		{"vp9_opus.mp4", "init-v1-x3.webm", "96ba1a5077f40ce7ed7caf2a0a6984aa6f8a22fb16aefa676d03bc8faef20be8"},
		{"vp9_opus.mp4", "init-a1-x3.webm", "b20fdb4eaef1cfd7360d5817bcf7da2c1f7fcca95369cd715c699c5aef60f57d"},
	} {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest("GET", "http://vod.test/dash/"+c.file+"/"+c.artifact, nil))
		if rec.Code != 200 {
			t.Errorf("%s/%s: status %d", c.file, c.artifact, rec.Code)
			continue
		}
		sum := sha256.Sum256(rec.Body.Bytes())
		if got := hex.EncodeToString(sum[:]); got != c.sha {
			t.Errorf("%s/%s: sha256 %s, want %s (TrackUID moved with the grammar?)", c.file, c.artifact, got, c.sha)
		}
	}
}
