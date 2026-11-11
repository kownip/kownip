import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Segmented } from '@kow/shared'
import { loadPlaybackDoc, myLanguage, saveSubtitles, type SubtitleMode } from './playbackDoc'

const KEY = ['preferences', 'playback']
const MODES: [string, SubtitleMode][] = [['Off', 'off'], ['Foreign audio', 'foreign_only'], ['Always', 'always']]
const MINE = 'My language'
const ORIGINAL = 'Original'

function useDoc() {
  const client = useQueryClient()
  const doc = useQuery({ queryKey: KEY, queryFn: loadPlaybackDoc, retry: false, staleTime: Infinity })
  const save = useMutation({ mutationFn: saveSubtitles, onSuccess: (next) => client.setQueryData(KEY, next) })
  return { doc: doc.data, loading: doc.isPending, save: save.mutate }
}

/** When subtitles turn on by themselves. What moss does for a stream the viewer has said nothing about. */
export function SubtitleMode() {
  const { doc, loading, save } = useDoc()
  const value = MODES.find(([, m]) => m === doc?.subtitles?.mode)?.[0] ?? MODES[0]![0]
  return <Segmented label="Show subtitles" options={MODES.map(([l]) => l)} value={value} disabled={loading}
    onChange={(v) => save({ mode: MODES.find(([l]) => l === v)![1] })} />
}

/** Which track to pick: one in the viewer's language, or one in the title's own. */
export function SubtitleLanguage() {
  const { doc, loading, save } = useDoc()
  const value = doc?.subtitles?.language === 'original' ? ORIGINAL : MINE
  return <Segmented label="Preferred language" options={[MINE, ORIGINAL]} value={value} disabled={loading}
    onChange={(v) => save({ language: v === ORIGINAL ? 'original' : myLanguage() })} />
}
