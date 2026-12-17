import { useId, useState, type FormEvent } from 'react'
import { BackIcon, useToast } from '@kow/shared'
import { useTestClient, type DownloadClient, type DownloadClientTestResult } from '../../../api/queries/downloadClients'
import { DEFAULT_CONNECTIONS, fittedIdle } from '../../../components/ClientFastStart'
import { Field, FormGroup, FormNotice, ToggleList, ToggleRow } from '../../../components/ModalForm'
import { TagsField } from '../../../components/TagsField'
import { TestNotice, refusalFor, useClientWrites, type Refusal } from '../../../components/clientWrites'
import { InFooter, useReportDirty } from './SectionFooter'
import { DEFAULT_SERVER_NAME, SERVER_FIELD, serverFormOf, serverInput, serverProblems, takesSource, type ServerForm } from './serverModel'
import { useDraft } from './useDraft'

/** The form of one Usenet server. The connection fields come first (they are the provider's), then the routing: how
    kownip labels and orders what it sends here. Test signs in with what is typed. */
export function ServerEditor({ client, demand, onBack }: { client?: DownloadClient; demand: boolean; onBack: () => void }) {
  const toast = useToast()
  const formId = useId()
  const test = useTestClient()
  const draft = useDraft(serverFormOf(client, demand))
  const [refusal, setRefusal] = useState<Refusal>()
  const [result, setResult] = useState<DownloadClientTestResult>()
  const [tried, setTried] = useState(false)
  useReportDirty(draft.dirty)
  const form = draft.value
  const writes = useClientWrites({
    client,
    what: 'server',
    onSaved: (message) => { toast(message); onBack() },
    onRefused: setRefusal,
  })

  const set = (patch: Partial<ServerForm>) => { draft.set(patch); setRefusal(undefined); setResult(undefined) }
  const local = serverProblems(form)
  const refusedField = refusal?.field ? SERVER_FIELD[refusal.field] : undefined
  const errorOf = (field: keyof ServerForm) => (tried ? local[field] : undefined) ?? (refusedField === field ? refusal?.text : undefined)
  // A refusal for a field this form does not have goes to the footer with the others.
  const footerRefusal = refusal && !refusedField ? refusal.text : undefined

  const submit = (event: FormEvent) => {
    event.preventDefault()
    setTried(true)
    if (Object.keys(local).length > 0) return
    writes.save(serverInput(form, client), takesSource(form, client))
  }
  const runTest = () => {
    setRefusal(undefined)
    test.mutate({ ...serverInput(form, client), ...(client ? { id: client.id } : {}) }, { onSuccess: setResult, onError: (e) => setRefusal(refusalFor(e, 'server')) })
  }

  const connections = Number(form.connections) || DEFAULT_CONNECTIONS
  // Identifiers and paths: no capitals, corrections or spell check added by the keyboard.
  const plain = { autoCapitalize: 'none', autoCorrect: 'off', spellCheck: false } as const
  const title = client ? `Edit ${client.name}` : 'Add a server'

  return (
    <>
      <form id={formId} className="mform dlr-set-editor" onSubmit={submit} noValidate aria-label={title}>
        <div className="dlr-set-back">
          <button type="button" className="btn text" onClick={onBack}><BackIcon />Servers</button>
          <h3 className="dlr-set-title">{title}</h3>
        </div>
        <FormGroup title="Connection" lead="The host, port, user name and password are your Usenet provider's.">
          <div className="mform-wide">
            <Field label="Name" error={errorOf('name')}>
              <input value={form.name} maxLength={100} placeholder={DEFAULT_SERVER_NAME} autoComplete="off" onChange={(e) => set({ name: e.target.value })} />
            </Field>
          </div>
          <Field label="Host" error={errorOf('host')}>
            <input value={form.host} {...plain} placeholder="news.example.com" onChange={(e) => set({ host: e.target.value })} />
          </Field>
          <Field label="Port" error={errorOf('port')}>
            <input type="number" min={1} max={65535} value={form.port} onChange={(e) => set({ port: e.target.value })} />
          </Field>
          <Field label="User name" error={errorOf('username')}>
            <input value={form.username} autoComplete="off" {...plain} onChange={(e) => set({ username: e.target.value })} />
          </Field>
          <Field label="Provider password" error={errorOf('secret')}>
            <input type="password" value={form.secret} autoComplete="off" placeholder={client?.secret_set ? 'Saved. Type to replace.' : ''} onChange={(e) => set({ secret: e.target.value })} />
          </Field>
          <Field label="Connections" hint="Match your provider's plan." error={errorOf('connections')}>
            <input type="number" min={1} max={100} value={form.connections} placeholder={String(DEFAULT_CONNECTIONS)} onChange={(e) => set({ connections: e.target.value })} />
          </Field>
          <Field label="Connections kept open" hint="Kept open while nothing plays, so a stream starts at once." error={errorOf('idle')}>
            <input type="number" min={0} value={form.idle} placeholder={String(fittedIdle(connections))} onChange={(e) => set({ idle: e.target.value })} />
          </Field>
          <ToggleList>
            <ToggleRow label="Use TLS (https)" checked={form.tls} onChange={(tls) => set({ tls })} />
            <ToggleRow label="On demand" hint="Stream files from this server without downloading them first." checked={form.onDemand} onChange={(onDemand) => set({ onDemand })} />
            <ToggleRow label="Enabled" hint="kownip uses only a server that is on." checked={form.enabled} onChange={(enabled) => set({ enabled })} />
          </ToggleList>
        </FormGroup>
        <FormGroup title="Routing" lead="How kownip labels and orders what it sends here, and what it does when a download ends.">
          <Field label="Category" error={errorOf('category')}>
            <input value={form.category} {...plain} onChange={(e) => set({ category: e.target.value })} />
          </Field>
          <Field label="Priority" hint="1 is asked first." error={errorOf('priority')}>
            <input type="number" min={1} max={50} value={form.priority} onChange={(e) => set({ priority: e.target.value })} />
          </Field>
          <TagsField label="Tags" hint="A title with the same tag sends its downloads to a server with it." value={form.tags} onChange={(tags) => set({ tags })} error={errorOf('tags')} />
          <ToggleList>
            <ToggleRow label="Remove completed downloads after import" checked={form.removeCompleted} onChange={(removeCompleted) => set({ removeCompleted })} />
            <ToggleRow label="Remove failed downloads" checked={form.removeFailed} onChange={(removeFailed) => set({ removeFailed })} />
            <ToggleRow label="Search again after a failed download" hint="Block the release and look for another one, also for downloads that no request asked for."
              checked={form.redownloadFailed} onChange={(redownloadFailed) => set({ redownloadFailed })} />
          </ToggleList>
          {errorOf('redownloadFailed') && <span className="mform-error mform-wide" role="alert">{errorOf('redownloadFailed')}</span>}
          <Field label="When an import fails" wide hint="Wait keeps the download until you retry the import or remove it. Search blocks this release and looks for another one." error={errorOf('onImportFailure')}>
            <select value={form.onImportFailure} onChange={(e) => set({ onImportFailure: e.target.value as ServerForm['onImportFailure'] })}>
              <option value="wait">Wait for me</option>
              <option value="research">Search for another release</option>
            </select>
          </Field>
        </FormGroup>
      </form>
      <InFooter>
        {result
          ? <TestNotice result={result} builtin />
          : footerRefusal && <FormNotice tone="negative">{footerRefusal}</FormNotice>}
        {client && (
          <button className="btn danger drawer-foot-start" type="button" disabled={!!writes.checking || writes.saving} onClick={() => writes.remove(serverInput(form, client))}>
            {writes.checking === 'delete' ? 'Checking…' : 'Delete'}
          </button>
        )}
        <button className="btn" type="button" onClick={runTest} disabled={test.isPending}>{test.isPending ? 'Testing…' : 'Test'}</button>
        <button className="btn" type="button" onClick={onBack}>Cancel</button>
        <button className="btn primary" type="submit" form={formId} disabled={writes.saving || !!writes.checking}>{writes.saving ? 'Saving…' : writes.checking === 'save' ? 'Checking…' : 'Save'}</button>
      </InFooter>
      {writes.dialog}
    </>
  )
}
