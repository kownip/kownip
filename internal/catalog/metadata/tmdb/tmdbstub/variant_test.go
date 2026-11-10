package tmdbstub

import (
	"bytes"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestPosterVariantControl(t *testing.T) {
	s := httptest.NewServer(Handler(nil))
	defer s.Close()
	poster := func() string {
		t.Helper()
		r, err := http.Get(s.URL + "/3/movie/268")
		if err != nil {
			t.Fatal(err)
		}
		defer r.Body.Close()
		var body struct {
			Images struct {
				Posters []struct {
					Path string `json:"file_path"`
				} `json:"posters"`
			} `json:"images"`
		}
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
			t.Fatal(err)
		}
		return body.Images.Posters[0].Path
	}
	a := poster()
	req, _ := http.NewRequest(http.MethodPut, s.URL+"/__stub/poster/movie/268", bytes.NewBufferString(`{"variant":"b"}`))
	response, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	response.Body.Close()
	if response.StatusCode != http.StatusNoContent {
		t.Fatal(response.Status)
	}
	b := poster()
	if a == b {
		t.Fatal("poster path did not change")
	}
	getImage := func(p string) []byte {
		r, err := http.Get(s.URL + "/t/p/w500" + p)
		if err != nil {
			t.Fatal(err)
		}
		defer r.Body.Close()
		data, err := io.ReadAll(r.Body)
		if err != nil {
			t.Fatal(err)
		}
		return data
	}
	if bytes.Equal(getImage(a), getImage(b)) {
		t.Fatal("poster bytes did not change")
	}
}
