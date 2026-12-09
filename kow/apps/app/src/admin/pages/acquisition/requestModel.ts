import { type TitleRequest } from '../../api/queries/requests'

/** A request's state, in the stage names of the title page. `wanted` is "Not found yet" unless a search runs now
    (see `requestLabel`). */
export const STATE_LABEL: Record<TitleRequest['state'], string> = {
  pending: 'Waiting for approval',
  wanted: 'Not found yet',
  grabbed: 'Downloading',
  available: 'Added',
  declined: 'Declined',
  cancelled: 'Cancelled',
}

/** A request's stage: "Searching" while a search runs now, else its state's name. */
export const requestLabel = (r: TitleRequest): string => (r.searching && r.state === 'wanted' ? 'Searching' : STATE_LABEL[r.state])

/** `The Movie (2021) · season 2 · episodes 1, 2`; the id when the title is gone. A series request with no season (moss
    splits it per season later) reads `· all seasons`. */
export function requestTitle(r: TitleRequest): string {
  const name = r.title ? `${r.title}${r.year ? ` (${r.year})` : ''}` : r.metadata_id
  const season = r.season != null ? ` · season ${r.season}` : r.kind === 'episode' ? ' · all seasons' : ''
  return `${name}${season}${r.episodes.length ? ` · episodes ${r.episodes.join(', ')}` : ''}`
}
