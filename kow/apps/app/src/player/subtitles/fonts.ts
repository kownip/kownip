/** The fonts a Matroska file carries, for libass. vod serves each attachment at `attachment-<N>` (0-based) beside the
    subtitle and the manifest, but nothing lists them: ask for the next number until the server says there is none. */

const MAX_ATTACHMENTS = 64

/** Whether the bytes open like a font file: TrueType, OpenType, a collection, or WOFF. The attachments' own media types are
    not trusted (a file may leave it empty, and an image or a text file can be an attachment too). */
function isFont(b: Uint8Array): boolean {
  if (b.length < 4) return false
  const tag = String.fromCharCode(b[0]!, b[1]!, b[2]!, b[3]!)
  return tag === 'OTTO' || tag === 'true' || tag === 'ttcf' || tag === 'wOFF' || tag === '\u0000\u0001\u0000\u0000'
}

/** `base` is the signed folder the subtitle sits in (no trailing slash). A failed request ends the search with what was found,
    so a flaky network costs a font, never the subtitles. */
export async function attachmentFonts(base: string, signal: AbortSignal): Promise<Uint8Array[]> {
  const fonts: Uint8Array[] = []
  for (let n = 0; n < MAX_ATTACHMENTS; n++) {
    try {
      const res = await fetch(`${base}/attachment-${n}`, { signal })
      // A server that answers every path with its page (a dev server) has no attachment here either.
      if (!res.ok || res.headers.get('content-type')?.startsWith('text/html')) break
      const bytes = new Uint8Array(await res.arrayBuffer())
      if (isFont(bytes)) fonts.push(bytes)
    } catch {
      break
    }
  }
  return fonts
}

/** The folder of a URL: everything before the last slash of its path, without the query. */
export function folderOf(url: string): string {
  const u = new URL(url, document.baseURI)
  u.search = ''
  u.hash = ''
  return u.href.slice(0, u.href.lastIndexOf('/'))
}
