// Package verr holds the sentinel errors shared by the internal request
// pipeline and the public API (stage 6 Part C).
//
// The root package aliases these values, so a caller can write
//
//	errors.Is(err, vod.ErrUnsupportedCodec)
//
// over an error produced deep inside internal/httpx without either side
// importing the other. Keeping the definitions in one tiny package is what
// makes the aliases identical values rather than lookalikes.
package verr

import "errors"

var (
	// ErrUnsupportedFormat reports a container the demuxers cannot identify.
	ErrUnsupportedFormat = errors.New("vod: unsupported container format")
	// ErrUnsupportedCodec reports a codec the target cannot carry.
	ErrUnsupportedCodec = errors.New("vod: unsupported codec for target")
	// ErrUnauthorized makes the Authorizer answer 401.
	ErrUnauthorized = errors.New("vod: unauthorized")
	// ErrForbidden makes the Authorizer answer 403.
	ErrForbidden = errors.New("vod: forbidden")
)
