import { useIsMutating, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Segmented, Select, useToast } from '@kow/shared'
import { loadPlaybackDoc, saveAudioLanguage, saveSubtitles, type SubtitleMode } from './playbackDoc'

const KEY = ['preferences', 'playback']
const MODES: [string, SubtitleMode][] = [['Off', 'off'], ['Foreign audio', 'foreign_only'], ['Always', 'always']]
const names = new Intl.DisplayNames(['en'], { type: 'language', fallback: 'none' })
const languages = Array.from({ length: 26 * 26 }, (_, i) => String.fromCharCode(97 + Math.floor(i / 26), 97 + i % 26))
  .flatMap((code) => { const name = names.of(code); return name ? [{ code, name }] : [] })
  .sort((a, b) => a.name.localeCompare(b.name))

function useDoc() {
  const client = useQueryClient()
  const toast = useToast()
  const saving = useIsMutating({ mutationKey: KEY }) > 0
  const doc = useQuery({ queryKey: KEY, queryFn: loadPlaybackDoc, retry: false, staleTime: Infinity })
  const save = useMutation({ mutationKey: KEY, mutationFn: (change: { audio: string } | { subtitles: { mode?: SubtitleMode; language?: string } }) =>
    'audio' in change ? saveAudioLanguage(change.audio) : saveSubtitles(change.subtitles),
  onSuccess: (next) => client.setQueryData(KEY, next), onError: () => toast("Couldn't save playback preferences") })
  return { doc: doc.data, loading: doc.isPending || doc.isError, saving, save: save.mutate }
}

/** When subtitles turn on by themselves. */
export function SubtitleMode() {
  const { doc, loading, saving, save } = useDoc()
  const value = MODES.find(([, m]) => m === doc?.subtitles?.mode)?.[0] ?? MODES[0]![0]
  return <Segmented label="Show subtitles" options={MODES.map(([l]) => l)} value={value} disabled={loading || saving}
    onChange={(v) => save({ subtitles: { mode: MODES.find(([l]) => l === v)![1] } })} />
}

/** A language menu shared by the account's audio and subtitle settings. */
function LanguageSelect({ value, disabled, allowNone = false, onChange }: { value: string; disabled: boolean; allowNone?: boolean; onChange: (code: string) => void }) {
  const label = value === 'none' ? 'None' : value === 'original' ? 'Original' : languages.find(({ code }) => code === value)?.name ?? (value || 'Choose a language')
  return <Select name="Preferred language" value={label} hideName disabled={disabled}
    items={[
      ...(allowNone ? [{ label: 'None', checked: value === 'none', onSelect: () => onChange('none') }] : []),
      { label: 'English', checked: value === 'en', onSelect: () => onChange('en') },
      'separator',
      ...languages.filter(({ code }) => code !== 'en').map(({ code, name }) => ({ label: name, checked: code === value, onSelect: () => onChange(code) })),
    ]} />
}

export function AudioLanguage() {
  const { doc, loading, saving, save } = useDoc()
  return <LanguageSelect value={doc?.audio?.language ?? ''} disabled={loading || saving} allowNone
    onChange={(audio) => save({ audio })} />
}

/** The language moss prefers when choosing a subtitle track. */
export function SubtitleLanguage() {
  const { doc, loading, saving, save } = useDoc()
  return <LanguageSelect value={doc?.subtitles?.language ?? ''}
    disabled={loading || saving || !doc?.subtitles?.mode || doc.subtitles.mode === 'off'}
    onChange={(language) => save({ subtitles: { language } })} />
}
