// The words and the arithmetic of the Segments pages: names, times, the edit form's rows, the timeline blocks and the
// budget field. No React here, so the rules have tests of their own.
import { SEGMENTS_PATH } from '../components/navItems'
import type { AdminSegment, SegmentCandidate, SegmentKind, SegmentLibraryScope, SegmentSource, SegmentSpan } from '../api/queries/segments'

/** The kinds in the order they come in an episode. */
export const KIND_ORDER: readonly SegmentKind[] = ['recap', 'intro', 'credits', 'post_credits', 'preview']

export const KIND_LABEL: Record<SegmentKind, string> = {
  intro: 'Intro', recap: 'Recap', credits: 'Credits', post_credits: 'After the credits', preview: 'Preview',
}

export const SOURCE_LABEL: Record<SegmentSource, string> = {
  manual: 'Edited by hand', chapter: 'Chapter marks', introdb: 'IntroDB', theintrodb: 'TheIntroDB', aniskip: 'AniSkip',
  plex: 'Plex', fingerprint: 'Audio match', visual: 'Picture match', subtitle: 'Subtitle timing',
}

export const MODE_LABEL: Record<SegmentLibraryScope['mode'], string> = { off: 'Off', new: 'New files', all: 'All files' }

/** A series' rule as a choice: `library` is no rule (null). */
export type SeriesRule = 'library' | 'include' | 'exclude'
export const RULE_LABEL: Record<SeriesRule, string> = { library: 'As the library', include: 'Always', exclude: 'Never' }
export const ruleOf = (include: boolean | null | undefined): SeriesRule => (include === true ? 'include' : include === false ? 'exclude' : 'library')
export const includeOf = (rule: SeriesRule): boolean | null => (rule === 'include' ? true : rule === 'exclude' ? false : null)

/** `m:ss`, or `h:mm:ss` from an hour. Whole seconds; the edit form keeps ms when it is not a whole second. */
export function formatTime(ms: number): string {
  const whole = Math.floor(ms / 1000)
  const h = Math.floor(whole / 3600), m = Math.floor((whole % 3600) / 60), s = whole % 60
  const frac = ms % 1000 ? `.${String(ms % 1000).padStart(3, '0').replace(/0+$/, '')}` : ''
  const ss = `${String(s).padStart(2, '0')}${frac}`
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`
}

/** Reads `ss`, `m:ss` or `h:mm:ss`, each with optional decimals on the seconds, as ms. Undefined when it is not a time. */
export function parseTime(text: string): number | undefined {
  const t = text.trim()
  if (!/^\d+(:\d{1,2}){0,2}(\.\d{1,3})?$/.test(t)) return undefined
  const parts = t.split(':')
  const seconds = Number(parts.pop())
  const [h = 0, m = 0] = parts.length === 2 ? parts.map(Number) : [0, ...parts.map(Number)]
  if (parts.length > 0 && seconds >= 60) return undefined
  if (parts.length === 2 && m >= 60) return undefined
  return Math.round(((h * 60 + m) * 60 + seconds) * 1000)
}

/** A span as words: `1:30 to 2:45`, or `40:12 to the end`. */
export const spanText = (s: { start_ms: number; end_ms: number | null }) =>
  `${formatTime(s.start_ms)} to ${s.end_ms === null ? 'the end' : formatTime(s.end_ms)}`

export const confidenceText = (c: number) => `${Math.round(c * 100)}%`

/** One row of the edit form: the text in the fields. An empty end is the end of the file. */
export interface DraftSpan { start: string; end: string; final: boolean }

export const draftOf = (segments: readonly AdminSegment[]): DraftSpan[] =>
  segments.map((s) => ({ start: formatTime(s.start_ms), end: s.end_ms === null ? '' : formatTime(s.end_ms), final: s.final }))

export type SpansResult = { ok: true; spans: SegmentSpan[] } | { ok: false; index: number; field: 'start' | 'end' | 'final'; message: string }

/** The rows as spans for moss, in time order, or the first row that is wrong. moss checks the file's length; this checks
    what the form alone can tell. */
export function spansOf(rows: readonly DraftSpan[], kind: SegmentKind, durationMs: number | null): SpansResult {
  const spans: (SegmentSpan & { index: number })[] = []
  for (const [index, row] of rows.entries()) {
    const start = parseTime(row.start)
    if (start === undefined) return { ok: false, index, field: 'start', message: 'Enter the start as m:ss or h:mm:ss.' }
    const end = row.end.trim() === '' ? null : parseTime(row.end)
    if (end === undefined) return { ok: false, index, field: 'end', message: 'Enter the end as m:ss or h:mm:ss, or leave it empty for the end of the file.' }
    if (end !== null && end <= start) return { ok: false, index, field: 'end', message: 'The end must come after the start.' }
    if (durationMs !== null && (start >= durationMs || (end !== null && end > durationMs))) {
      return { ok: false, index, field: end !== null && end > durationMs ? 'end' : 'start', message: `The file is ${formatTime(durationMs)} long.` }
    }
    spans.push({ start_ms: start, end_ms: end, final: kind === 'credits' && row.final, index })
  }
  spans.sort((a, b) => a.start_ms - b.start_ms)
  for (let i = 1; i < spans.length; i++) {
    const before = spans[i - 1]!
    if (before.end_ms == null || before.end_ms > spans[i]!.start_ms) return { ok: false, index: spans[i]!.index, field: 'start', message: 'Two spans overlap.' }
  }
  const finals = spans.filter((s) => s.final)
  if (finals.length > 1) return { ok: false, index: finals[1]!.index, field: 'final', message: 'Only one credits block can be the final one.' }
  return { ok: true, spans: spans.map(({ start_ms, end_ms, final }) => ({ start_ms, end_ms, final })) }
}

/** A kind's candidates by source, in the order moss lists the sources' labels. */
export function candidatesBySource(candidates: readonly SegmentCandidate[], kind: SegmentKind): [SegmentSource, SegmentCandidate[]][] {
  const by = new Map<SegmentSource, SegmentCandidate[]>()
  for (const c of candidates) if (c.kind === kind) by.set(c.source, [...(by.get(c.source) ?? []), c])
  return (Object.keys(SOURCE_LABEL) as SegmentSource[]).filter((s) => by.has(s)).map((s) => [s, by.get(s)!])
}

/** Where each segment sits on a bar of the file, in percent. Nothing without a length. */
export function timelineBlocks(segments: readonly AdminSegment[], durationMs: number | null): { kind: SegmentKind; left: number; width: number; locked: boolean }[] {
  if (!durationMs) return []
  return segments.map((s) => {
    const end = s.end_ms ?? durationMs
    const left = Math.min(100, (s.start_ms / durationMs) * 100)
    return { kind: s.kind, left, width: Math.max(0.5, Math.min(100 - left, ((end - s.start_ms) / durationMs) * 100)), locked: s.locked }
  })
}

const GB = 1_000_000_000

/** The budget field's text: GB with up to two decimals, empty for no limit. */
export const budgetText = (bytes: number | null) => (bytes === null ? '' : String(Math.round((bytes / GB) * 100) / 100))

/** The field's text as bytes: null for empty (no limit), undefined when it is not a number above 0. */
export function budgetBytes(text: string): number | null | undefined {
  const t = text.trim().replace(',', '.')
  if (t === '') return null
  if (!/^\d+(\.\d+)?$/.test(t)) return undefined
  const bytes = Math.round(Number(t) * GB)
  return bytes >= 1 ? bytes : undefined
}

/** A series' episode files by season, seasons and episodes in order. */
export function groupBySeason<E extends { season_id: string; episode: number }>(episodes: readonly E[], seasons: readonly { id: string; number: number; title: string }[]) {
  const groups = new Map<string, E[]>()
  for (const e of episodes) groups.set(e.season_id, [...(groups.get(e.season_id) ?? []), e])
  const numberOf = (id: string) => seasons.find((s) => s.id === id)?.number ?? Number.MAX_SAFE_INTEGER
  return [...groups.entries()]
    .sort(([a], [b]) => numberOf(a) - numberOf(b))
    .map(([seasonId, list]) => {
      const season = seasons.find((s) => s.id === seasonId)
      return { seasonId, title: season ? season.title || `Season ${season.number}` : 'Season', episodes: [...list].sort((a, b) => a.episode - b.episode) }
    })
}

/** The address of a series, a movie or episode, or a file in the portal. A file page names where it was opened from. */
export const seriesPath = (id: string) => `${SEGMENTS_PATH}/series/${encodeURIComponent(id)}`
export const itemPath = (id: string, title: string) => `${SEGMENTS_PATH}/items/${encodeURIComponent(id)}?${new URLSearchParams({ title })}`
export const filePath = (id: string, from?: { series?: string; movie?: string; label?: string }) => {
  const q = new URLSearchParams(Object.entries(from ?? {}).filter((e): e is [string, string] => !!e[1]))
  return `${SEGMENTS_PATH}/files/${encodeURIComponent(id)}${q.size ? `?${q}` : ''}`
}
