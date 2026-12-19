import type { RuleFileFormat } from '../api/queries/ruleFiles'
import type { RulePresetReading } from '../api/queries/rulePresets'

/* Test-only. */

const format = (ref: string, name: string, over: Partial<RuleFileFormat> = {}): RuleFileFormat => ({
  ref, name, state: 'new', existing_id: null, guide_id: `g-${ref}`, free_name: null, needs_choice: false, source: [], notes: [],
  format: { name, conditions: [{ type: 'title', pattern: ref }] }, ...over,
})

/** "HD Bluray + WEB" for movies, made small: one format of each state, a group with a choice of two, and one the guide
    does not take. */
export const guidePreset = (): RulePresetReading => ({
  source: { guide: 'trash', name: 'TRaSH Guides', url: 'https://trash-guides.info', commit: 'f814e72ee6956a5d2301973a16dc1a214577c05d', date: '2026-12-18' },
  kind: 'movies',
  reading: {
    kind: 'quality-profiles', app: null, needs_app: false, qualities: [], notes: [],
    formats: [
      format('tier', 'HD Bluray Tier 01'),
      format('lq', 'LQ (movies)'),
      format('brdisk', 'BR-DISK', { state: 'changed', existing_id: 'f-brdisk' }),
      format('scene', 'Scene (movies)'),
      format('x265', 'x265 (HD)', { state: 'clash', existing_id: 'f-x265', free_name: 'x265 (HD) (2)' }),
      format('x265-hdr', 'x265 (no HDR/DV)'),
      format('remaster', 'Remaster'),
      format('imax', 'IMAX'),
    ],
    profiles: [{
      name: 'HD Bluray + WEB', guide_id: 'p-hd', notes: [],
      profile: {
        name: 'HD Bluray + WEB', cutoff: 2, upgrade_allowed: true, formats: { min: 0, cutoff: 10000, min_upgrade: 1 },
        items: [{ qualities: ['sdtv'], allowed: false }, { name: 'WEB 1080p', qualities: ['webdl-1080p'], allowed: true }, { qualities: ['bluray-1080p'], allowed: true }],
        scores: [['tier', 1800], ['lq', -10000], ['brdisk', -10000], ['scene', -10000], ['x265', -10000], ['x265-hdr', -10000], ['remaster', 25], ['imax', 800]]
          .map(([ref, score]) => ({ format: ref as string, score: score as number })),
        sizes: [{ quality: 'bluray-1080p', min: 50.8, preferred: null, max: null }, { quality: 'webdl-1080p', min: 12.5, preferred: null, max: null }],
      },
    }],
  },
  groups: [
    { name: 'Unwanted Formats', description: 'Releases that most people do not want.', default: true, formats: ['lq', 'brdisk', 'scene'], picked: ['lq', 'brdisk'], unscored: 0 },
    { name: 'Golden Rule HD', description: '', default: true, formats: ['x265', 'x265-hdr'], picked: ['x265'], unscored: 2 },
    { name: 'Movie Versions', description: '', default: false, formats: ['remaster', 'imax'], picked: [], unscored: 1 },
  ],
  exclusive: [['x265', 'x265-hdr']],
  unscored: 0,
})
