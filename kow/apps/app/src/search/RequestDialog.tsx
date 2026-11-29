// The Request dialog (as Seerr's): the server, the library and, for a series, the seasons. A caller with the
// `request_advanced` permission also picks the quality profile, the download client, the tags, the folder name,
// Search now, and the series options (monitor, monitor new seasons, series type) or the film's minimum availability.
// The choices and defaults come from GET /requests/options. Request sends only what differs from the defaults.
import { useId, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Checkbox, Select, Switch, TextInput } from '@kow/shared'
import { TitleDialog } from '../title/TitleDialog'
import { TagField } from '../title/TagField'
import { AVAILABILITY, NEW_SEASONS, Row, SERIES_TYPES } from '../title/EditTitleDialog'
import { normalizeTag, refusedField, tagProblem } from '../title/titleAdmin'
import {
  MONITORS, draftFrom, folderProblem, isRequestExists, knownServers, libraryProfile, librarySeasons, loadRequestOptions, optionsKey,
  requestBody, requestRefusal, seasonsForLibrary, useCreateRequest, useRequestInFlight, type RequestDraft, type RequestOptions, type TitleRequestCreated,
} from './requests'
import './RequestDialog.css'

const choose = <T extends string>(options: Array<{ value: T; label: string }>, value: T, set: (v: T) => void) =>
  options.map((o) => ({ label: o.label, checked: o.value === value, onSelect: () => set(o.value) }))
const labelOf = <T extends string>(options: Array<{ value: T; label: string }>, value: T) => options.find((o) => o.value === value)?.label ?? value

const seasonName = (n: number) => (n === 0 ? 'Specials' : `Season ${n}`)
const PROTOCOL: Record<string, string> = { usenet: 'Usenet', torrent: 'Torrent' }

/** The fields a refusal is shown under. Any other refusal shows in the footer. */
const FIELDS = new Set(['folder', 'tags', 'client_id'])

export function RequestDialog({ metadataId, title, onClose, onDone }: {
  metadataId: string
  /** The title's name, under the dialog's heading. */
  title: string
  onClose: () => void
  /** After moss took the request. */
  onDone?: (created: TitleRequestCreated) => void
}) {
  const options = useQuery({ queryKey: optionsKey(metadataId), queryFn: () => loadRequestOptions(metadataId), retry: false })
  const create = useCreateRequest(metadataId)
  // A request for this title from any component (the card, the Discover row) blocks this one too.
  const sending = useRequestInFlight(metadataId)
  const [refusal, setRefusal] = useState<{ field?: string; text: string } | null>(null)
  const [draft, setDraft] = useState<RequestDraft | null>(null)
  const [tagText, setTagText] = useState('')
  const o = options.data
  const form = draft ?? (o ? draftFrom(o) : null)
  const set = (change: Partial<RequestDraft>) => {
    if (!form) return
    setDraft({ ...form, ...change })
    if (refusal && (!refusal.field || refusal.field in change)) setRefusal(null)
  }

  // A tag typed but not added with Enter goes too, when it is valid.
  const pendingTag = normalizeTag(tagText)
  const tagError = pendingTag ? tagProblem(pendingTag) : null
  const folderError = form ? folderProblem(form.folder) : null
  const series = o?.kind === 'series'
  const noSeasons = !!(o && series && form && librarySeasons(o, form.library_id).length > 0 && form.seasons.length === 0)

  const send = async () => {
    if (!o || !form) return
    if (tagError) { setRefusal({ field: 'tags', text: tagError }); return }
    if (folderError) return
    const final = pendingTag && !form.tags.includes(pendingTag) ? { ...form, tags: [...form.tags, pendingTag].toSorted() } : form
    setRefusal(null)
    try {
      const { created } = await create.mutateAsync(requestBody(o, final))
      onDone?.(created)
      onClose()
    } catch (err) {
      // The hook said "Already requested." and reloads the list: the card shows the open request.
      if (isRequestExists(err)) { onClose(); return }
      const field = refusedField(err)
      setRefusal({ field: field && FIELDS.has(field) ? field : undefined, text: requestRefusal(err) })
    }
  }

  const footer = (
    <>
      {refusal && !refusal.field && <p className="tdf-error drawer-foot-start" role="alert">{refusal.text}</p>}
      <button type="button" className="btn" onClick={onClose}>Cancel</button>
      <button type="button" className="btn primary" disabled={!o || sending || noSeasons || !!folderError} onClick={() => void send()}>
        {create.isPending ? 'Requesting…' : 'Request'}
      </button>
    </>
  )

  let body
  if (options.isError) body = <p className="tdf-note" role="alert">{requestRefusal(options.error)}</p>
  else if (!o || !form) body = <p className="tdf-note">Loading…</p>
  else body = <RequestForm o={o} form={form} set={set} tagText={tagText} setTagText={setTagText} refusal={refusal} folderError={folderError} noSeasons={noSeasons} />

  return (
    <TitleDialog title="Request" description={title} footer={footer} onClose={onClose} className="rqd">
      {body}
    </TitleDialog>
  )
}

function RequestForm({ o, form, set, tagText, setTagText, refusal, folderError, noSeasons }: {
  o: RequestOptions
  form: RequestDraft
  set: (change: Partial<RequestDraft>) => void
  tagText: string
  setTagText: (text: string) => void
  refusal: { field?: string; text: string } | null
  folderError: string | null
  noSeasons: boolean
}) {
  const uid = useId()
  const servers = knownServers()
  const series = o.kind === 'series'
  const library = o.libraries.find((l) => l.id === form.library_id)
  const profileId = form.profile_id ?? libraryProfile(o, form.library_id)
  const profileName = o.profiles.find((p) => p.id === profileId)?.name ?? 'Library default'
  const clientName = (id: string | null) => {
    const c = o.clients.find((x) => x.id === id)
    return c ? `${c.name} (${PROTOCOL[c.protocol] ?? c.protocol})` : 'Automatic'
  }
  const fieldError = (field: string) => (refusal?.field === field ? refusal.text : undefined)
  const seasons = librarySeasons(o, form.library_id)
  const allSeasons = seasons.map((s) => s.number)
  const picked = new Set(form.seasons)
  const toggleSeason = (n: number, on: boolean) => set({ seasons: on ? [...form.seasons, n] : form.seasons.filter((s) => s !== n) })
  const folderShown = folderError ?? fieldError('folder')

  return (
    <div className="tdf">
      <Row label="Server" hint={servers.length < 2 ? 'kownip knows one server.' : undefined}>
        <Select field name="Server" value={servers[0]!.name} disabled={servers.length < 2}
          items={servers.map((s, i) => ({ label: s.name, checked: i === 0, onSelect: () => undefined }))} />
      </Row>
      <Row label="Library" hint={o.libraries.length === 0 ? 'No library can hold this title.' : undefined}>
        <Select field name="Library" value={library?.name ?? 'None'}
          items={o.libraries.map((l) => ({ label: l.name, checked: l.id === form.library_id, onSelect: () => set({ library_id: l.id, profile_id: null, seasons: seasonsForLibrary(o, form, l.id) }) }))} />
      </Row>

      {series && (
        <fieldset className="tdf-field rqd-seasons">
          <legend className="tdf-label">Seasons</legend>
          {seasons.length === 0 ? (
            <p className="tdf-hint">The guide has no seasons for this series. kownip requests every season it finds later.</p>
          ) : (
            <>
              <Checkbox label="All seasons" checked={allSeasons.every((n) => picked.has(n))}
                indeterminate={form.seasons.length > 0 && !allSeasons.every((n) => picked.has(n))}
                onChange={(e) => set({ seasons: e.currentTarget.checked ? allSeasons : [] })} />
              <ul className="rqd-season-list">
                {seasons.map((s) => (
                  <li key={s.number} className="rqd-season" data-material="well">
                    <label className="rqd-season-row">
                      <Checkbox aria-label={seasonName(s.number)} checked={picked.has(s.number)} onChange={(e) => toggleSeason(s.number, e.currentTarget.checked)} />
                      <span className="rqd-season-name">{s.name || seasonName(s.number)}</span>
                      <span className="rqd-season-facts">
                        {s.episode_count === 1 ? '1 episode' : `${s.episode_count} episodes`}{s.air_date ? ` · ${s.air_date.slice(0, 4)}` : ''}
                      </span>
                    </label>
                  </li>
                ))}
              </ul>
              {noSeasons && <span className="tdf-error" role="alert">Select one or more seasons.</span>}
            </>
          )}
        </fieldset>
      )}

      {o.advanced && <>
        <Row label="Quality profile">
          <Select field name="Quality profile" value={profileName}
            items={o.profiles.map((p) => ({ label: p.name, checked: p.id === profileId, onSelect: () => set({ profile_id: p.id }) }))} />
        </Row>
        <Row label="Download client" hint="Automatic lets kownip pick the client when it grabs a release." error={fieldError('client_id')}>
          <Select field name="Download client" value={clientName(form.client_id)}
            items={[
              { label: 'Automatic', checked: form.client_id === null, onSelect: () => set({ client_id: null }) },
              ...o.clients.map((c) => ({ label: clientName(c.id), checked: c.id === form.client_id, onSelect: () => set({ client_id: c.id }) })),
            ]} />
        </Row>
        {series ? <>
          <Row label="Monitor" hint="The episodes of the selected seasons that kownip monitors.">
            <Select field name="Monitor" value={labelOf(MONITORS, form.monitor)} items={choose(MONITORS, form.monitor, (monitor) => set({ monitor }))} />
          </Row>
          <Row label="Monitor new seasons" hint="Whether a season that is added later is monitored.">
            <Select field name="Monitor new seasons" value={labelOf(NEW_SEASONS, form.monitor_new_seasons)}
              items={choose(NEW_SEASONS, form.monitor_new_seasons, (monitor_new_seasons) => set({ monitor_new_seasons }))} />
          </Row>
          <Row label="Series type" hint="How episodes are numbered in release names.">
            <Select field name="Series type" value={labelOf(SERIES_TYPES, form.series_type)} items={choose(SERIES_TYPES, form.series_type, (series_type) => set({ series_type }))} />
          </Row>
        </> : (
          <Row label="Minimum availability" hint="When search starts to look for the movie.">
            <Select field name="Minimum availability" value={labelOf(AVAILABILITY, form.minimum_availability)}
              items={choose(AVAILABILITY, form.minimum_availability, (minimum_availability) => set({ minimum_availability }))} />
          </Row>
        )}
        <TagField label="Tags" value={form.tags} onChange={(tags) => set({ tags })} text={tagText} onText={setTagText} known={o.tags} error={fieldError('tags')} />
        <div className="tdf-field">
          <label htmlFor={`${uid}-folder`}>Folder name</label>
          <span id={`${uid}-folder-hint`} className="tdf-hint">One folder in the library. Leave it empty to use the library's naming scheme.</span>
          <TextInput id={`${uid}-folder`} value={form.folder} autoCapitalize="none" autoCorrect="off" spellCheck={false}
            aria-describedby={`${uid}-folder-hint${folderShown ? ` ${uid}-folder-error` : ''}`} aria-invalid={folderShown ? true : undefined}
            onChange={(e) => set({ folder: e.currentTarget.value })} />
          {folderShown && <span id={`${uid}-folder-error`} className="tdf-error" role="alert">{folderShown}</span>}
        </div>
        <Switch label="Search now" hint="Search for a release when the request is made or approved." checked={form.search} onChange={(search) => set({ search })} />
      </>}
    </div>
  )
}
