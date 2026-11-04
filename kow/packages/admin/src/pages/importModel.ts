import type { LibraryImport, LibraryImportCandidate } from '../api/client'

export type Kind = 'movies' | 'shows'

/** What the admin changed on one row; anything left out falls back to what moss suggested. */
export interface RowEdit {
  selected?: boolean
  name?: string
  kind?: Kind
}

/** Options that apply to the whole batch. */
export interface ImportOptions {
  /** Use the kind moss guessed. Off, every row takes `defaultKind`. */
  detect: boolean
  /** The kind for rows moss could not guess, or for all rows when `detect` is off. */
  defaultKind: Kind
  prefix: string
  suffix: string
}

export const DEFAULT_OPTIONS: ImportOptions = { detect: true, defaultKind: 'movies', prefix: '', suffix: '' }

export interface Row {
  candidate: LibraryImportCandidate
  selected: boolean
  /** The name as typed or suggested, before the prefix and suffix. */
  name: string
  kind: Kind
}

export function rowFor(candidate: LibraryImportCandidate, edit: RowEdit | undefined, options: ImportOptions): Row {
  const guessed = options.detect ? candidate.kind : null
  return {
    candidate,
    selected: edit?.selected ?? candidate.recommended,
    name: edit?.name ?? candidate.name,
    kind: edit?.kind ?? guessed ?? options.defaultKind,
  }
}

export const finalName = (row: Row, options: ImportOptions) =>
  `${options.prefix}${row.name.trim()}${options.suffix}`.trim()

/** The request for the selected rows. A row with an empty name is left to moss to refuse, so the admin sees why. */
export function importRequest(rows: Row[], options: ImportOptions, scanIntervalS: number): LibraryImport {
  return {
    scan_interval_s: scanIntervalS,
    items: rows
      .filter((r) => r.selected)
      .map((r) => ({ name: finalName(r, options), kind: r.kind, root_path: r.candidate.root_path })),
  }
}

/** Short label for how sure moss is: nothing when it has no guess. */
export function confidenceLabel(candidate: LibraryImportCandidate): string | undefined {
  if (!candidate.kind || !candidate.confidence) return undefined
  return candidate.confidence === 'high' ? 'Sure' : candidate.confidence === 'medium' ? 'Likely' : 'Unsure'
}
