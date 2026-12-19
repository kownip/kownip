/* The languages moss reads from release names, as names to pick from. */
import type { components } from '@kow/shared'

export type ReleaseLanguage = components['schemas']['ReleaseLanguage']
export type MultiLanguage = components['schemas']['MultiLanguages'][number]

/** The original language of the title, in place of a name. */
export const ORIGINAL = 'Original'

// A record, so that a language that moss adds or drops fails the typecheck here.
const NAMES: Record<ReleaseLanguage, true> = {
  Arabic: true, Chinese: true, Czech: true, Danish: true, Dutch: true, English: true, Finnish: true, French: true, German: true, Greek: true,
  Hebrew: true, Hindi: true, Hungarian: true, Icelandic: true, Italian: true, Japanese: true, Korean: true, Malayalam: true, Norwegian: true,
  Polish: true, Portuguese: true, 'Portuguese (Brazil)': true, Romanian: true, Russian: true, Spanish: true, 'Spanish (Latino)': true,
  Swedish: true, Tamil: true, Telugu: true, Thai: true, Turkish: true, Ukrainian: true, Vietnamese: true,
}

/** By name. */
export const RELEASE_LANGUAGES = (Object.keys(NAMES) as ReleaseLanguage[]).sort((a, b) => a.localeCompare(b, 'en'))

/** What a condition or an indexer can name: the original language first. */
export const LANGUAGE_CHOICES: readonly MultiLanguage[] = [ORIGINAL, ...RELEASE_LANGUAGES]
