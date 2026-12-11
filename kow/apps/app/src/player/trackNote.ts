type Mode = 'remux' | 'transcode'
type Stream = { mode: Mode; processing?: { video?: Mode; audio?: Mode } }

// Older servers report only the overall mode, so avoid attributing a transcode to either track.
export function trackNote(stream: Stream | undefined, track: 'video' | 'audio', why?: string): string | undefined {
  if (!stream) return undefined
  const mode = stream.processing?.[track]
  if (!mode) return stream.mode === 'remux' ? 'Direct play' : 'Transcoding'
  return mode === 'remux' ? 'Direct play' : `Transcoding ${track}${why ? ` · ${why}` : ''}`
}
