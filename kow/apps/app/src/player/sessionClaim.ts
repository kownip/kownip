/** The playback session a stream link belongs to. The link is `/video/<token>/...`; the token is base64url of
    `<len>:<fileId>:<expiry>:<session>` followed by a 32-byte MAC. Undefined when the link has none. */
export function sessionOf(url: string): string | undefined {
  const token = /\/video\/([^/?#]+)/.exec(url)?.[1]
  if (!token) return undefined
  try {
    const bin = atob(token.replace(/-/g, '+').replace(/_/g, '/'))
    const text = new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0)).slice(0, -32))
    const size = /^(\d+):/.exec(text)
    if (!size) return undefined
    // The length counts bytes of the file id; ids are ASCII.
    const rest = text.slice(size[0].length + Number(size[1]))
    return /^:\d+:([^:]+)$/.exec(rest)?.[1]
  } catch {
    return undefined
  }
}
