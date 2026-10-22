// The attachment-<N> route (task B4a): grammar under all three prefixes, the
// 404 class for a name that is not an index, and the size cap and MIME
// fallback that the serving path applies. The bytes themselves are pinned at
// the HTTP boundary in internal/httpx/server/attachment_test.go.
package httpx

import (
	"net/http"
	"testing"
)

func TestParseAttachmentRoute(t *testing.T) {
	for _, uri := range []string{
		"/hls/font.mkv/attachment-0",
		"/hlsfmp4/font.mkv/attachment-0",
		"/dash/font.mkv/attachment-0",
	} {
		r := mustRoute(t, uri)
		if r.Kind != KindAttachment || r.AttachmentIndex != 0 || r.ID != "font.mkv" {
			t.Errorf("%s: kind=%v index=%d id=%q, want KindAttachment index 0 id font.mkv",
				uri, r.Kind, r.AttachmentIndex, r.ID)
		}
	}

	// N is the 0-based Extra.Attachments position: attachment-12 is index 12.
	r := mustRoute(t, "/dash/font.mkv/attachment-12")
	if r.AttachmentIndex != 12 {
		t.Errorf("attachment-12: AttachmentIndex = %d, want 12", r.AttachmentIndex)
	}
}

// A name that is not a plain index is a 404, like any name the router does not
// know. The attachment route takes no track tokens and no extension.
func TestParseAttachmentRouteRejectsNonIndex(t *testing.T) {
	for _, name := range []string{
		"attachment-",
		"attachment-x",
		"attachment--1",
		"attachment-+1",
		"attachment-1.ttf",
		"attachment-1-v1",
		"attachment-99999999999999999999999",
	} {
		mustStatus(t, "/hls/font.mkv/"+name, http.StatusNotFound)
	}
}

func TestAttachmentMIME(t *testing.T) {
	if got := attachmentMIME("font/ttf"); got != "font/ttf" {
		t.Errorf("attachmentMIME(font/ttf) = %q", got)
	}
	if got := attachmentMIME(""); got != defaultAttachmentMIME {
		t.Errorf("attachmentMIME(\"\") = %q, want %q", got, defaultAttachmentMIME)
	}
}

func TestCheckAttachmentSize(t *testing.T) {
	for _, size := range []int64{0, 1, maxAttachmentBytes} {
		if err := checkAttachmentSize(size); err != nil {
			t.Errorf("checkAttachmentSize(%d) = %v, want nil", size, err)
		}
	}
	for _, size := range []int64{-1, maxAttachmentBytes + 1} {
		err := checkAttachmentSize(size)
		if StatusCode(err) != http.StatusNotFound {
			t.Errorf("checkAttachmentSize(%d) = %v, want a 404", size, err)
		}
	}
}
