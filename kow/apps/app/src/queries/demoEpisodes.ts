import { queryOptions } from '@tanstack/react-query'
import { loadRow } from './rows'
import { loadContinue, loadSeriesEpisodes } from './titleCalls'

/** The first two held episodes with a picture of a series this viewer can see: the one they watch now, else the newest.
    They are its first episodes, so they spoil nothing. Empty when there is none. */
async function loadDemoEpisodes() {
  const watching = (await loadContinue(10, 'low')).items.flatMap((i) => (i.series_id ? [i.series_id] : []))
  const added = (await loadRow('just_added', { kind: 'series', limit: 5 }, 'low')).items.map((t) => t.id)
  for (const id of [...new Set([...watching, ...added])].slice(0, 4)) {
    const { items } = await loadSeriesEpisodes(id)
    const good = items.filter((e) => e.season_number > 0 && e.availability === 'available' && e.id && e.thumb_url && e.overview)
    if (good.length >= 2) return good.slice(0, 2)
  }
  return []
}

/** Real episodes to show a setting on. */
export const demoEpisodesQuery = () => queryOptions({ queryKey: ['demo-episodes'], queryFn: loadDemoEpisodes, staleTime: Infinity, retry: false })
