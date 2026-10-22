package vod_test

// Stage 6 Part C: the public sentinels are the internal ones, so errors.Is
// works across the package boundary.

import (
	"errors"
	"testing"

	"github.com/kownip/vod"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/verr"
)

func TestPublicErrorAliases(t *testing.T) {
	for _, tc := range []struct {
		name   string
		public error
		within error
	}{
		{"ErrNotFound", vod.ErrNotFound, source.ErrNotFound},
		{"ErrUnsupportedFormat", vod.ErrUnsupportedFormat, verr.ErrUnsupportedFormat},
		{"ErrUnsupportedCodec", vod.ErrUnsupportedCodec, verr.ErrUnsupportedCodec},
		{"ErrUnauthorized", vod.ErrUnauthorized, verr.ErrUnauthorized},
		{"ErrForbidden", vod.ErrForbidden, verr.ErrForbidden},
	} {
		if !errors.Is(tc.public, tc.within) || !errors.Is(tc.within, tc.public) {
			t.Errorf("%s is not the internal sentinel (public=%v internal=%v)", tc.name, tc.public, tc.within)
		}
	}
}
