package vod

// Location (stage 5b, docs/api.md §4/§6).
//
// The stream selection travels in the URL, so Location is a pure string
// builder: the media server can sign the returned path and the manifest it
// names carries exactly that selection. The path has no leading slash and no
// mount prefix; the caller prepends its own origin and mount.
//
// The token vocabulary is the handler's own:
//
//	hls+mpegts  hls/<id>/master[-v<V>][-a<A>| -da<A>].m3u8
//	hls+fmp4    hlsfmp4/<id>/master...
//	dash+*      dash/<id>/manifest...mpd
//
// OnlySelected uses the existing v/a tokens and the new t<N> subtitle token (a
// zero Number omits the token, meaning "all tracks of that type"). Without it
// the manifest still lists all tracks and -da<N>/ -dt<N> mark audio N /
// subtitle N as the rendition default; the container's own flags apply when no
// default token is present.
//
// An audio-transcode Target (AudioTranscode set) adds the -qa token in the same
// place, after the selection tokens, and also always spells audio -a<N>.
//
// A transcode Target (Transcode set) adds the -q token after the selection
// tokens, and always spells audio -a<N>: a transcode makes the selection
// explicit (plan D13), so the default-audio spelling never applies.

import (
	"fmt"
	"net/url"

	"github.com/kownip/vod/internal/capability"
)

// Location returns the relative path of the manifest for id and t, e.g.
// "hls/9f3a/master-v1-a2.m3u8". The ID is escaped as one path segment.
func Location(id string, t Target) (string, error) {
	if !capability.Valid(string(t.Protocol), string(t.Packager)) {
		return "", fmt.Errorf("%w: %s+%s target", ErrUnsupportedFormat, t.Protocol, t.Packager)
	}
	for _, sel := range []struct {
		name string
		n    int
	}{
		{"video", t.Video},
		{"audio", t.Audio},
		{"subtitle", t.Subtitle},
	} {
		if sel.n < 0 {
			return "", fmt.Errorf("vod: negative %s track number %d", sel.name, sel.n)
		}
	}
	if t.Transcode != nil {
		if t.AudioTranscode != nil {
			return "", errAudioAndVideoTranscode
		}
		if err := checkTranscodeTarget(t); err != nil {
			return "", err
		}
	}
	if t.AudioTranscode != nil {
		if err := checkAudioTranscodeTarget(t); err != nil {
			return "", err
		}
	}
	var dir, name, ext string
	switch t.Protocol {
	case ProtocolHLS:
		dir, name, ext = "hls", "master", ".m3u8"
		if t.Packager == PackagerFMP4 {
			dir = "hlsfmp4"
		}
	case ProtocolDASH:
		dir, name, ext = "dash", "manifest", ".mpd"
	}

	if t.Video > 0 {
		name += fmt.Sprintf("-v%d", t.Video)
	}
	if t.Audio > 0 {
		if t.OnlySelected || t.Transcode != nil || t.AudioTranscode != nil {
			name += fmt.Sprintf("-a%d", t.Audio)
		} else {
			name += fmt.Sprintf("-da%d", t.Audio)
		}
	}
	if t.Subtitle > 0 {
		// OnlySelected narrows the manifest with t<N>; otherwise the track
		// stays listed and dt<N> makes it the default (task B1b).
		if t.OnlySelected || t.AudioTranscode != nil {
			name += fmt.Sprintf("-t%d", t.Subtitle)
		} else {
			name += fmt.Sprintf("-dt%d", t.Subtitle)
		}
	}
	if t.Transcode != nil {
		name += "-" + t.Transcode.toSpec().Token()
	}
	if t.AudioTranscode != nil {
		name += "-" + t.AudioTranscode.toSpec().AudioToken()
	}
	return dir + "/" + url.PathEscape(id) + "/" + name + ext, nil
}
