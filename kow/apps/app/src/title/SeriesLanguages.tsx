import { useQuery, useQueryClient } from '@tanstack/react-query'
import { AudioIcon, Select, SubtitlesIcon, request, useToast } from '@kow/shared'
import { demoFile, isDemo } from './demo'

type SeriesLanguagesDoc = { version: 1; audioLanguage?: string; subtitleLanguage?: string }
const path = (id: string) => `/api/v1/me/preferences/${encodeURIComponent(`series-playback-${id}`)}`
const key = (id: string) => ['series-playback', id]
const names = new Intl.DisplayNames(['en'], { type: 'language', fallback: 'none' })
const label = (code?: string) => {
  if (!code) return 'Use account default'
  try { return names.of(code) ?? code } catch { return code }
}
const pending = new Map<string, Promise<unknown>>()

async function load(id: string): Promise<SeriesLanguagesDoc> {
  if (isDemo(id)) return { version: 1 }
  await pending.get(id)?.catch(() => {})
  try { return (await request<{ value: SeriesLanguagesDoc }>(path(id))).value }
  catch (err) { if (err && typeof err === 'object' && 'status' in err && err.status === 404) return { version: 1 }; throw err }
}

/** Per-user defaults for every episode of this series. */
export function SeriesLanguages({ id }: { id: string }) {
  const client = useQueryClient()
  const toast = useToast()
  const doc = useQuery({ queryKey: key(id), queryFn: () => load(id), retry: false, staleTime: Infinity })
  const inventory = useQuery({ queryKey: ['series-languages', id], retry: false, queryFn: async () => {
    if (isDemo(id)) return { audio: demoFile.tracks.filter((t) => t.type === 'audio' && t.language).map((t) => t.language!), subtitle: demoFile.tracks.filter((t) => t.type === 'subtitle' && t.language).map((t) => t.language!) }
    return request<{ audio: string[]; subtitle: string[] }>(`/api/v1/series/${encodeURIComponent(id)}/languages`)
  } })
  const save = (field: 'audioLanguage' | 'subtitleLanguage', value?: string) => {
    if (isDemo(id)) { toast("Series language defaults aren't available in the demo"); return }
    const next: SeriesLanguagesDoc = { ...(client.getQueryData<SeriesLanguagesDoc>(key(id)) ?? { version: 1 }), [field]: value }
    void client.cancelQueries({ queryKey: key(id) })
    client.setQueryData(key(id), next)
    const write = (pending.get(id) ?? Promise.resolve()).catch(() => {}).then(() => request(path(id), { method: 'PUT', body: { value: next } }))
    pending.set(id, write)
    void write.catch(() => { toast("Couldn't save series language defaults"); void client.invalidateQueries({ queryKey: key(id) }) }).finally(() => { if (pending.get(id) === write) pending.delete(id) })
  }
  const selector = (name: string, field: 'audioLanguage' | 'subtitleLanguage') => {
    const saved = doc.data?.[field]
    let selected = saved
    if (saved) { try { selected = new Intl.Locale(saved.replaceAll('_', '-')).language } catch { selected = saved.toLowerCase().split(/[-_]/)[0] } }
    const available = inventory.data?.[field === 'audioLanguage' ? 'audio' : 'subtitle'] ?? []
    const missing = !!selected && !available.includes(selected)
    const loading = doc.isPending || inventory.isPending
    const failed = doc.isError || inventory.isError
    const rest = available.filter((code) => code !== 'en').map((code) => ({ code, name: label(code) })).sort((a, b) => a.name.localeCompare(b.name))
    return <Select name={name} className="hero-sel td-series-language" menuClassName="td-series-language-menu" glass
      compactIcon={field === 'audioLanguage' ? <AudioIcon /> : <SubtitlesIcon />}
      value={loading ? 'Loading…' : failed ? 'Unavailable' : `${label(selected)}${missing ? ' (unavailable)' : ''}`} items={loading || failed ? [] : [
      { label: 'Use account default', checked: !selected, onSelect: () => save(field) },
      ...(missing ? [{ label: `${label(selected)} (unavailable)`, checked: true, onSelect: () => {} }] : []),
      ...(available.includes('en') ? [{ label: 'English', checked: selected === 'en', onSelect: () => save(field, 'en') }] : []),
      ...(rest.length ? ['separator' as const] : []),
      ...rest.map(({ code, name: language }) => ({ label: language, checked: selected === code, onSelect: () => save(field, code) })),
    ]} />
  }
  return <div className="td-series-languages">{selector('Default audio language', 'audioLanguage')}{selector('Default subtitle language', 'subtitleLanguage')}</div>
}
