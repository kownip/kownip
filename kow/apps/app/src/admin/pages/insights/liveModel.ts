/* The Live activity tab's words and rules: how an open session is named, searched, sorted and grouped, and how its
   figures are written. Pure functions, so the tab stays a layout. */
import type { StreamSession } from '../../api/queries/liveActivity'

type Item = StreamSession['item']

/** "Heat (1995)" for a movie; "Severance S01E02 · Hello, Ms. Cobel" for an episode. */
export function sessionTitle(item: Item): string {
  if (item.kind === 'movie') return item.year ? `${item.title} (${item.year})` : item.title
  const code = item.season !== undefined && item.episode !== undefined
    ? `S${String(item.season).padStart(2, '0')}E${String(item.episode).padStart(2, '0')}`
    : undefined
  const show = item.series_title ?? item.title
  const head = code ? `${show} ${code}` : show
  return item.series_title && item.title ? `${head} · ${item.title}` : head
}

/** The movie, or the show an episode belongs to: what "Group by title" gathers sessions under. */
export const groupTitle = (item: Item) => (item.kind === 'movie' ? sessionTitle(item) : (item.series_title ?? item.title))

/** Why a transcode is needed, as a short phrase. */
export const REASON_TEXT: Record<NonNullable<StreamSession['transcode_reason']>, string> = {
  codec_unsupported: 'the player does not support the codec',
  resolution: 'the picture is above the resolution the player asked for',
  quality: 'a lower bitrate was asked for',
  burn_subtitle: 'subtitles are burned into the picture',
  codec_profile: 'the player does not support the video\'s codec profile',
  codec_level: 'the player does not support the video\'s codec level',
  bit_depth: 'the player does not support the video\'s bit depth',
  hdr: 'the player cannot show HDR',
  bitrate: 'the file is over the player\'s bitrate limit',
  audio_channels: 'the audio has more channels than the player takes',
}

/** "Direct play", "Direct stream", or "Transcode" with its reason when moss named one. */
export function playbackText(s: StreamSession): { mode: string; reason?: string } {
  if (s.mode === 'direct') return { mode: 'Direct play' }
  if (s.mode === 'remux') return { mode: 'Direct stream' }
  return { mode: 'Transcode', reason: s.transcode_reason ? REASON_TEXT[s.transcode_reason] : undefined }
}

/** "4.2 Mb/s", "820 kb/s". */
export function formatBitrate(bps: number): string {
  if (bps >= 1_000_000) return `${(bps / 1_000_000).toLocaleString(undefined, { maximumFractionDigits: 1 })} Mb/s`
  return `${Math.round(bps / 1000).toLocaleString()} kb/s`
}

/** "12 s ago", "3 min ago", "2 h ago". */
export function agoText(iso: string, now: Date): string {
  const s = Math.max(0, Math.round((now.getTime() - new Date(iso).getTime()) / 1000))
  if (s < 5) return 'just now'
  if (s < 60) return `${s} s ago`
  const m = Math.floor(s / 60)
  if (m < 60) return `${m} min ago`
  return `${Math.floor(m / 60)} h ago`
}

/** "h264" as "H.264"; any other codec in capitals ("HEVC", "AAC"). */
export function codecName(codec: string | undefined): string | undefined {
  if (!codec) return undefined
  if (codec === 'h264') return 'H.264'
  if (codec === 'h265') return 'H.265'
  return codec.toUpperCase()
}

/** "1920×1080 (1080p)". */
export function sizeText(width: number | undefined, height: number | undefined): string | undefined {
  if (!height) return undefined
  return width ? `${width}×${height} (${height}p)` : `${height}p`
}

/** "AAC, 6 channels, eng". */
export function audioText(a: StreamSession['audio']): string | undefined {
  if (!a) return undefined
  const parts = [codecName(a.codec), a.channels ? `${a.channels} ${a.channels === 1 ? 'channel' : 'channels'}` : undefined, a.language]
  const text = parts.filter(Boolean).join(', ')
  return text || undefined
}

/** The source picture: "H.264, 1920×1080 (1080p)". */
export function videoText(v: StreamSession['video']): string | undefined {
  if (!v) return undefined
  const text = [codecName(v.codec), sizeText(v.width, v.height)].filter(Boolean).join(', ')
  return text || undefined
}

/** What a transcode produces: "H.264, up to 720p, at most 4 Mb/s". Direct play and direct stream convert nothing. */
export function outputText(s: StreamSession): string {
  if (s.mode === 'direct') return 'The file is sent as it is. Nothing is converted.'
  if (s.mode === 'remux') return 'The video and audio are copied into a new container. Nothing is converted.'
  const o = s.output
  if (!o) return 'Converted on the server. moss did not report the output.'
  const parts = [
    codecName(o.video_codec),
    o.max_height ? `up to ${o.max_height}p` : undefined,
    o.bitrate_bps ? `at most ${formatBitrate(o.bitrate_bps)}` : 'at the encoder\'s default bitrate',
  ]
  return parts.filter(Boolean).join(', ')
}

/** "HLS with MPEG-TS packaging". */
export function deliveryText(s: StreamSession): string | undefined {
  const protocol = s.protocol?.toUpperCase()
  const packager = s.packager ? ({ mpegts: 'MPEG-TS', fmp4: 'fragmented MP4', webm: 'WebM' } as const)[s.packager] : undefined
  if (protocol && packager) return `${protocol}, ${packager} packaging`
  return protocol ?? (packager ? `${packager} packaging` : undefined)
}

/* ---- search, sort, group ---- */

export type LiveSortId = 'user' | 'title' | 'playback' | 'client' | 'bitrate' | 'started' | 'last'
export type LiveSort = { id: LiveSortId; dir: 'asc' | 'desc' }
export type LiveGroup = 'none' | 'user' | 'title'

export const GROUP_LABEL: Record<LiveGroup, string> = { none: 'No grouping', user: 'By user', title: 'By title' }

/** The sessions whose user, title (or show) or client contains the text, ignoring case. */
export function searchSessions(items: StreamSession[], text: string): StreamSession[] {
  const q = text.trim().toLowerCase()
  if (!q) return items
  return items.filter((s) => [s.user.name, sessionTitle(s.item), s.item.series_title ?? '', s.client?.name ?? ''].some((v) => v.toLowerCase().includes(q)))
}

export interface SessionGroup { key: string; name: string; sessions: StreamSession[] }

/** Sessions gathered by user or by title, the largest group first, then by name. `none` is one group with no name. */
export function groupSessions(items: StreamSession[], by: LiveGroup): SessionGroup[] {
  if (by === 'none') return [{ key: '', name: '', sessions: items }]
  const groups = new Map<string, SessionGroup>()
  for (const s of items) {
    const name = by === 'user' ? s.user.name : groupTitle(s.item)
    const key = by === 'user' ? s.user.id : name
    const group = groups.get(key) ?? { key, name, sessions: [] }
    group.sessions.push(s)
    groups.set(key, group)
  }
  return [...groups.values()].sort((a, b) => b.sessions.length - a.sessions.length || a.name.localeCompare(b.name))
}

/** What the sessions add up to. Send speed is the sum of the listed sessions' last-10-second rates: moss lists at most
    50, so with more open sessions it undercounts (`capped` says so). */
export function summarize(items: StreamSession[], active: number, transcodes: number) {
  return {
    bitrate: items.reduce((sum, s) => sum + (s.bitrate_bps ?? 0), 0),
    streams: active,
    direct: Math.max(0, active - transcodes),
    transcodes,
    idle: items.filter((s) => s.idle).length,
    capped: active > items.length,
  }
}
