import { type AdminSegment, type SegmentKind } from '../../queries/segments'
import { clockOf } from '../../segments'

/** An episode file's segments and the kinds set by hand, as moss's series segment answer gives them. */
export interface EpisodeSegments { segments: readonly AdminSegment[]; locked_kinds: readonly SegmentKind[] }

/** A kind in the table: found (with times), `none` (set by hand to nothing: the episode has none), or not found. */
export type PartState = 'found' | 'none' | 'missing'
export interface SegmentPart { kind: 'intro' | 'credits'; state: PartState; text: string }
export interface SegmentSummary { parts: [SegmentPart, SegmentPart]; label: 'Both' | 'Intro' | 'Outro' | 'None'; complete: boolean }

const NAME = { intro: 'Intro', credits: 'Credits' } as const

function part(kind: 'intro' | 'credits', file: EpisodeSegments): SegmentPart {
  const spans = file.segments.filter((s) => s.kind === kind)
  if (spans.length) return { kind, state: 'found', text: `${NAME[kind]}: ${spans.map((s) => `${clockOf(s.start_ms)} to ${s.end_ms === null ? 'the end' : clockOf(s.end_ms)}`).join(', ')}` }
  if (file.locked_kinds.includes(kind)) return { kind, state: 'none', text: `${NAME[kind]}: none, set by hand` }
  return { kind, state: 'missing', text: `${NAME[kind]}: not found` }
}

/** The intro and credits of an episode for the table's two-part bar and its word. The word says what was found: Both,
    Intro, Outro (the credits) or None. A kind set by hand to nothing counts as done: an episode with no credits is
    complete when its credits are set to none, and its bar shows that part in a muted fill. */
export function segmentSummary(file: EpisodeSegments): SegmentSummary {
  const intro = part('intro', file)
  const credits = part('credits', file)
  const hasIntro = intro.state === 'found'
  const hasCredits = credits.state === 'found'
  const label = hasIntro && hasCredits ? 'Both' : hasIntro ? 'Intro' : hasCredits ? 'Outro' : 'None'
  return { parts: [intro, credits], label, complete: intro.state !== 'missing' && credits.state !== 'missing' }
}
