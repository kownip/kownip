package vodengine_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

func TestProbeFixturesRoundTrip(t *testing.T) {
	files, err := filepath.Glob(filepath.Join("..", "..", "testdata", "probe", "*.json"))
	if err != nil {
		t.Fatal(err)
	}
	if len(files) == 0 {
		t.Fatal("no probe fixtures found")
	}
	for _, file := range files {
		t.Run(filepath.Base(file), func(t *testing.T) {
			data, err := os.ReadFile(file)
			if err != nil {
				t.Fatal(err)
			}
			var first vodengine.MediaInfo
			if err := json.Unmarshal(data, &first); err != nil {
				t.Fatalf("decode: %v", err)
			}
			if got, want := first.ID, strings.TrimSuffix(filepath.Base(file), ".json"); got != want {
				t.Errorf("ID = %q, want %q", got, want)
			}
			if len(first.Tracks) == 0 {
				t.Error("no tracks decoded")
			}

			encoded, err := json.Marshal(first)
			if err != nil {
				t.Fatalf("encode: %v", err)
			}
			var second vodengine.MediaInfo
			if err := json.Unmarshal(encoded, &second); err != nil {
				t.Fatalf("re-decode: %v", err)
			}
			if !reflect.DeepEqual(first, second) {
				t.Errorf("round trip changed MediaInfo:\nfirst  = %+v\nsecond = %+v", first, second)
			}
		})
	}
}

func TestReasonConstants(t *testing.T) {
	if got, want := string(vodengine.ReasonSubtitleImageBased), "subtitle_image_based"; got != want {
		t.Errorf("ReasonSubtitleImageBased = %q, want %q", got, want)
	}
}
