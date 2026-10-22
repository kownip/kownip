// Matroska attachment payloads for the attachment-<N> route (backlog B4a).
//
// The payload is located with mkv.ReadExtra on the asset's held File, then read
// range by range when the response is written, so a request costs the bytes it
// sends and nothing is retained beyond it. The cached Asset does not keep the
// attachment table, so ReadExtra runs per request: a player that fetches five
// fonts parses the file's Tags and Chapters five times. A memo on Asset would
// have to count its strings against the metadata cache's byte cap, which is not
// worth it for a table this small.
package httpx

import (
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/source"
)

// maxAttachmentBytes caps the payload a request will serve. A larger attachment
// is a 404 rather than a response, which bounds the bytes one request can
// buffer while it is written.
const maxAttachmentBytes = 64 << 20

// defaultAttachmentMIME is the Content-Type of an attachment whose Matroska
// FileMediaType is absent or empty.
const defaultAttachmentMIME = "application/octet-stream"

// AttachmentPayload is one Matroska attachment of an asset, located but not
// read: its Content-Type, its size, and ReadRange for the bytes a response
// carries.
type AttachmentPayload struct {
	MimeType string
	Size     int64

	engine *Engine
	id     string
	file   source.File
	offset int64 // absolute file offset of the payload
}

// ReadRange returns the payload bytes [off, off+n), read from the asset's File.
// It is NotFound when the source cannot supply them, ErrChanged-mapped like any
// other sample read.
func (p *AttachmentPayload) ReadRange(off, n int64) ([]byte, error) {
	if off < 0 || n < 0 || off+n > p.Size {
		return nil, NotFound("attachment range %d+%d outside %d bytes of %q", off, n, p.Size, p.id)
	}
	buf, err := p.engine.readAt(p.file, uint64(p.offset+off), uint64(n), true, media.ReadFlagAllowEmptyRead)
	if err != nil {
		return nil, p.engine.sourceError(p.id, err)
	}
	if int64(len(buf)) != n {
		return nil, NotFound("attachment of %q is truncated", p.id)
	}
	return buf, nil
}

// AttachmentPayload locates attachment index, the 0-based position in
// Extra.Attachments, of a Matroska asset. It is NotFound for any other
// container (MP4 and WebVTT carry no Matroska attachments), an index out of
// range, a payload over maxAttachmentBytes, or an asset with no source handle.
// A Matroska file ReadExtra cannot make sense of simply has no attachments.
func (e *Engine) AttachmentPayload(asset *Asset, index int) (*AttachmentPayload, error) {
	if asset.Format != media.FormatIDMKV || asset.file == nil {
		return nil, NotFound("no attachments in %q", asset.ID)
	}
	extra := mkv.ReadExtra(asset.file, asset.file.Size())
	if index < 0 || index >= len(extra.Attachments) {
		return nil, NotFound("attachment %d of %q", index, asset.ID)
	}
	a := extra.Attachments[index]
	if err := checkAttachmentSize(a.SizeBytes); err != nil {
		return nil, err
	}
	return &AttachmentPayload{
		MimeType: attachmentMIME(a.MimeType),
		Size:     a.SizeBytes,
		engine:   e,
		id:       asset.ID,
		file:     asset.file,
		offset:   a.Offset,
	}, nil
}

// checkAttachmentSize refuses a payload size the server will not serve. A
// negative size is a corrupt FileData length, which the walk can produce from a
// size field above MaxInt64.
func checkAttachmentSize(size int64) error {
	if size < 0 || size > maxAttachmentBytes {
		return NotFound("attachment payload of %d bytes is not served (limit %d)", size, maxAttachmentBytes)
	}
	return nil
}

// attachmentMIME is the Content-Type of an attachment: its Matroska MimeType,
// or the octet-stream default when the file gives none.
func attachmentMIME(mime string) string {
	if mime == "" {
		return defaultAttachmentMIME
	}
	return mime
}
