/* Which brand a playback client is, for the mark before its name. moss records only what the player sends:
   `client_name` (free text, at most 64 characters) and `client_version`. kow sends "kownip Web (<browser>)"
   (title/playback.ts); a Jellyfin app sends its `Client` header ("Infuse-Direct", "Jellyfin Android"). There is no
   device or platform field, so the brand comes from words in the name. */
import type { BrandId } from '@kow/shared'
import type { InsightsHistoryItem } from '../../api/queries/insights'

/** The words that name a brand, first match wins. An app comes before a platform ("Infuse" on an Apple TV is Infuse),
    a browser before a platform, and a platform before Jellyfin ("Jellyfin Android" is Android). A brand with no mark
    in Simple Icons that reads at icon size (Edge, Samsung, Fire TV, Plezy) is null, so it does not fall through to a
    later rule ("Jellyfin Fire TV" is not Jellyfin). */
const RULES: readonly [RegExp, BrandId | null][] = [
  [/\binfuse\b/i, 'infuse'],
  [/\bplezy\b/i, null],
  [/\bedge\b/i, null],
  [/\bsamsung\b|\btizen\b/i, null],
  [/\bsafari\b/i, 'safari'],
  [/\bchrome\b/i, 'chrome'],
  [/\bfirefox\b/i, 'firefox'],
  [/\bopera\b/i, 'opera'],
  [/\bbrave\b/i, 'brave'],
  [/\bvivaldi\b/i, 'vivaldi'],
  [/\bfire ?tv\b/i, null],
  [/\b(ios|ipados|tvos|macos|iphone|ipad|apple ?tv|swiftfin)\b/i, 'apple'],
  [/\b(android|findroid)\b/i, 'android'],
  [/\broku\b/i, 'roku'],
  [/\bwebos\b|\blg\b/i, 'lg'],
  [/\bjellyfin\b/i, 'jellyfin'],
]

/** The brand of the client that played a session, or null when the name says none that has a mark. */
export function clientBrand(client: Pick<InsightsHistoryItem, 'client_name'>): BrandId | null {
  const name = client.client_name.trim()
  if (!name) return null
  for (const [words, brand] of RULES) if (words.test(name)) return brand
  return null
}

/** The two lines of a client in a session table. A name with a part in brackets is an app and what it runs in: the part
    in brackets comes first ("Safari" from "kownip Web (Safari)"), then the app and the version ("kownip Web · 0.0.0").
    Any other name comes first whole, with "Version 1.4" under it. An empty name is `unnamed`. */
export function clientLines(name: string, version: string, unnamed: string): { main: string; sub: string | null } {
  const trimmed = name.trim()
  const split = /^(.+?)\s*\(([^()]+)\)$/.exec(trimmed)
  if (split) return { main: split[2]!.trim(), sub: version ? `${split[1]} · ${version}` : split[1]! }
  return { main: trimmed || unnamed, sub: version ? `Version ${version}` : null }
}
