import { useId, useState, type FormEvent } from 'react'
import { useToast } from '@kow/shared'
import type { DownloadClient } from '../../../api/queries/downloadClients'
import { Field, FormGroup, ToggleList, ToggleRow } from '../../../components/ModalForm'
import { useClientWrites, type Refusal } from '../../../components/clientWrites'
import { SaveFooter, useReportDirty } from './SectionFooter'
import { TORRENT_FIELD, torrentFormOf, torrentInput, torrentProblems } from './serverModel'
import { useDraft } from './useDraft'

/** The built-in torrent client: when it stops seeding, and whether it streams files instead of downloading them. It is
    one client of kownip's. With none yet, saving adds it. */
export function TorrentSection({ client, demand }: { client: DownloadClient | undefined; demand: boolean }) {
  const toast = useToast()
  const formId = useId()
  const draft = useDraft(torrentFormOf(client, demand))
  const [refusal, setRefusal] = useState<Refusal>()
  const [tried, setTried] = useState(false)
  useReportDirty(draft.dirty)
  const writes = useClientWrites({
    client,
    what: 'torrent client',
    onSaved: (message) => { toast(message); draft.reset(); setTried(false) },
    onRefused: setRefusal,
  })
  const { value: form } = draft
  const local = torrentProblems(form)
  const refusedField = refusal?.field ? TORRENT_FIELD[refusal.field] : undefined
  const errorOf = (field: keyof typeof form) => (tried ? local[field] : undefined) ?? (refusedField === field ? refusal?.text : undefined)
  const set = (patch: Partial<typeof form>) => { draft.set(patch); setRefusal(undefined) }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    setTried(true)
    if (Object.keys(local).length > 0) return
    writes.save(torrentInput(form, client))
  }
  return (
    <>
      <form id={formId} className="mform" onSubmit={submit} noValidate aria-label="Torrent settings">
        <FormGroup
          title="Torrent"
          lead={client ? 'How kownip seeds what it downloaded, and whether it streams a torrent while it downloads.' : 'kownip has no torrent client yet. Save to add it.'}
        >
          <ToggleList>
            <ToggleRow label="On demand" hint="Add a stream link to the library, and fetch the pieces when someone plays the file." checked={form.onDemand} onChange={(onDemand) => set({ onDemand })} />
          </ToggleList>
          <Field label="Stop seeding at ratio" hint={form.onDemand ? 'An on-demand client does not seed.' : 'Leave it empty to seed with no end.'} error={errorOf('seedRatio')}>
            <input type="number" min={0} max={1000} step="0.1" value={form.seedRatio} disabled={form.onDemand} placeholder="Never" onChange={(e) => set({ seedRatio: e.target.value })} />
          </Field>
          <Field label="Stop seeding after minutes" hint={form.onDemand ? undefined : 'Leave it empty to seed with no end.'} error={errorOf('seedMinutes')}>
            <input type="number" min={0} value={form.seedMinutes} disabled={form.onDemand} placeholder="Never" onChange={(e) => set({ seedMinutes: e.target.value })} />
          </Field>
        </FormGroup>
      </form>
      <SaveFooter formId={formId} dirty={draft.dirty || !client} saving={writes.saving} refusal={refusal && !refusedField ? refusal.text : undefined} onCancel={() => { draft.reset(); setRefusal(undefined); setTried(false) }} />
      {writes.dialog}
    </>
  )
}
