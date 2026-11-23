import { useId, useState, type FormEvent } from 'react'
import { ApiError, ConfirmDialog, Drawer, Switch } from '@kow/shared'
import { indexerPause, kindInfo, useClients, useDeleteIndexer, useSaveIndexer, useTestIndexer, type Indexer, type IndexerInput, type IndexerTestResult } from '../api/acquisition'
import './ListPage.css'
import './AcquisitionForms.css'

interface IndexerDrawerProps {
  /** The indexer being edited; omit to add one. */
  indexer?: Indexer
  onClose: () => void
  onSaved: (message: string) => void
}

/** The field moss named in a refusal, and its text. */
interface Refusal { field?: string; text: string }

function refusalFor(error: unknown): Refusal {
  if (error instanceof ApiError) {
    const field = (error.details as { field?: string } | undefined)?.field
    return { field, text: error.message }
  }
  return { text: 'Could not save the indexer.' }
}

/** A whole number typed in a field, or `undefined` when it is empty. */
const optionalNumber = (text: string) => (text.trim() === '' ? undefined : Number(text))

/** Categories as typed: numbers split by commas or spaces. */
const parseCategories = (text: string) =>
  text.split(/[\s,]+/).filter(Boolean).map(Number).filter((n) => Number.isInteger(n) && n >= 0)

/** Add or edit a Newznab or Torznab indexer. Test asks the indexer what it supports; a saved indexer keeps the answer.
    Limits, pages and the result cache keep kownip inside the indexer's API allowance. */
export function IndexerDrawer({ indexer, onClose, onSaved }: IndexerDrawerProps) {
  const save = useSaveIndexer()
  const remove = useDeleteIndexer()
  const test = useTestIndexer()
  const clientsQ = useClients()
  const ids = {
    name: useId(), kind: useId(), url: useId(), path: useId(), key: useId(), cats: useId(), priority: useId(), seeders: useId(),
    queries: useId(), grabs: useId(), period: useId(), pages: useId(), cache: useId(), client: useId(),
  }
  const [name, setName] = useState(indexer?.name ?? '')
  const [kind, setKind] = useState<IndexerInput['kind']>(indexer?.kind ?? 'newznab')
  const [baseUrl, setBaseUrl] = useState(indexer?.base_url ?? '')
  const [apiPath, setApiPath] = useState(indexer?.api_path ?? '/api')
  const [apiKey, setApiKey] = useState('')
  const [categories, setCategories] = useState((indexer?.categories ?? []).join(', '))
  const [priority, setPriority] = useState(String(indexer?.priority ?? 25))
  const [seeders, setSeeders] = useState(String(indexer?.minimum_seeders ?? 1))
  const [auto, setAuto] = useState(indexer?.enable_automatic_search ?? true)
  const [interactive, setInteractive] = useState(indexer?.enable_interactive_search ?? true)
  const [queryLimit, setQueryLimit] = useState(indexer?.query_limit != null ? String(indexer.query_limit) : '')
  const [grabLimit, setGrabLimit] = useState(indexer?.grab_limit != null ? String(indexer.grab_limit) : '')
  const [period, setPeriod] = useState<NonNullable<IndexerInput['limit_period']>>(indexer?.limit_period ?? 'day')
  const [pages, setPages] = useState(String(indexer?.search_pages ?? 3))
  const [cache, setCache] = useState(String(indexer?.cache_minutes ?? 60))
  const [clientId, setClientId] = useState(indexer?.download_client_id ?? '')
  const [refusal, setRefusal] = useState<Refusal>()
  const [result, setResult] = useState<IndexerTestResult>()
  const [deleting, setDeleting] = useState(false)

  const input = (): IndexerInput => ({
    name: name.trim(),
    kind,
    base_url: baseUrl.trim(),
    api_path: apiPath.trim() || '/api',
    // An empty key on an edit keeps the stored one.
    ...(apiKey || !indexer ? { api_key: apiKey } : {}),
    categories: parseCategories(categories),
    priority: Number(priority) || 25,
    minimum_seeders: Number(seeders) || 0,
    enable_automatic_search: auto,
    enable_interactive_search: interactive,
    ...(optionalNumber(queryLimit) !== undefined ? { query_limit: optionalNumber(queryLimit) } : {}),
    ...(optionalNumber(grabLimit) !== undefined ? { grab_limit: optionalNumber(grabLimit) } : {}),
    limit_period: period,
    search_pages: Number(pages) || 3,
    cache_minutes: cache.trim() === '' ? 60 : Number(cache),
    ...(clientId ? { download_client_id: clientId } : {}),
  })
  const edit = () => { setRefusal(undefined); setResult(undefined) }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!name.trim()) return setRefusal({ field: 'name', text: 'Give the indexer a name.' })
    save.mutate(
      { indexer: input(), existing: indexer?.id },
      { onSuccess: (saved) => onSaved(indexer ? `Saved ${saved.name}.` : `Added ${saved.name}.`), onError: (e) => setRefusal(refusalFor(e)) },
    )
  }

  const runTest = () => {
    setRefusal(undefined)
    test.mutate({ ...input(), ...(indexer ? { id: indexer.id } : {}) }, { onSuccess: setResult, onError: (e) => setRefusal(refusalFor(e)) })
  }

  const errorOf = (field: string) => (refusal?.field === field ? refusal.text : undefined)
  const errorLine = (field: string) => errorOf(field) && <p className="form-error" role="alert">{errorOf(field)}</p>
  const title = indexer ? `Edit ${indexer.name}` : 'Add indexer'
  const protocol = kind === 'newznab' ? 'usenet' : 'torrent'
  const clients = (clientsQ.data?.items ?? []).filter((c) => kindInfo(c.kind).protocol === protocol)
  const pause = indexer && indexerPause(indexer.status)

  return (
    <Drawer title={title} onClose={onClose}>
      <form className="edit-form acq-form" onSubmit={submit} aria-label={title}>
        {pause && (
          <p className="acq-test failed" role="status">
            {pause}.{indexer?.status.last_error ? ` ${indexer.status.last_error}.` : ''} A passing test resumes it.
          </p>
        )}
        <div className="field">
          <label htmlFor={ids.name}>Name</label>
          <input id={ids.name} value={name} maxLength={100} onChange={(e) => { setName(e.target.value); edit() }} data-autofocus="" />
          {errorLine('name')}
        </div>
        <div className="field">
          <label htmlFor={ids.kind}>Kind</label>
          <select id={ids.kind} value={kind} onChange={(e) => { setKind(e.target.value as IndexerInput['kind']); edit() }}>
            <option value="newznab">Newznab (Usenet)</option>
            <option value="torznab">Torznab (torrents)</option>
          </select>
          {errorLine('kind')}
        </div>
        <div className="field">
          <label htmlFor={ids.url}>URL</label>
          <input id={ids.url} value={baseUrl} inputMode="url" spellCheck={false} placeholder="https://indexer.example" onChange={(e) => { setBaseUrl(e.target.value); edit() }} />
          <span className="field-hint">A Prowlarr feed works too, for example http://prowlarr:9696/1.</span>
          {errorLine('base_url')}
        </div>
        <div className="field">
          <label htmlFor={ids.path}>API path</label>
          <input id={ids.path} value={apiPath} spellCheck={false} onChange={(e) => { setApiPath(e.target.value); edit() }} />
          {errorLine('api_path')}
        </div>
        <div className="field">
          <label htmlFor={ids.key}>API key</label>
          <input id={ids.key} type="password" value={apiKey} autoComplete="off" placeholder={indexer?.api_key_set ? 'Saved. Type a new key to replace it.' : ''} onChange={(e) => { setApiKey(e.target.value); edit() }} />
          {errorLine('api_key')}
        </div>
        <div className="field">
          <label htmlFor={ids.cats}>Categories</label>
          <input id={ids.cats} value={categories} inputMode="numeric" placeholder="2000, 5000" onChange={(e) => { setCategories(e.target.value); edit() }} />
          <span className="field-hint">Newznab category numbers. Empty searches every category.</span>
          {errorLine('categories')}
        </div>
        <div className="acq-form-pair">
          <div className="field">
            <label htmlFor={ids.priority}>Priority</label>
            <input id={ids.priority} type="number" min={1} max={50} value={priority} onChange={(e) => { setPriority(e.target.value); edit() }} />
            <span className="field-hint">1 is first.</span>
            {errorLine('priority')}
          </div>
          {kind === 'torznab' && (
            <div className="field">
              <label htmlFor={ids.seeders}>Minimum seeders</label>
              <input id={ids.seeders} type="number" min={0} value={seeders} onChange={(e) => { setSeeders(e.target.value); edit() }} />
              {errorLine('minimum_seeders')}
            </div>
          )}
        </div>
        <Switch label="Automatic search" checked={auto} onChange={(on) => { setAuto(on); edit() }} />
        <Switch label="Interactive search" checked={interactive} onChange={(on) => { setInteractive(on); edit() }} />

        <fieldset className="acq-form-group">
          <legend>Limits</legend>
          <p className="field-hint">Your indexer account may allow only so many API requests and downloads. kownip stops before it gets there. Leave a limit empty for none.</p>
          <div className="acq-form-pair">
            <div className="field">
              <label htmlFor={ids.queries}>Requests</label>
              <input id={ids.queries} type="number" min={1} value={queryLimit} placeholder="No limit" onChange={(e) => { setQueryLimit(e.target.value); edit() }} />
              <span className="field-hint">Each result page counts as one.</span>
              {errorLine('query_limit')}
            </div>
            <div className="field">
              <label htmlFor={ids.grabs}>Grabs</label>
              <input id={ids.grabs} type="number" min={1} value={grabLimit} placeholder="No limit" onChange={(e) => { setGrabLimit(e.target.value); edit() }} />
              <span className="field-hint">Files downloaded from the indexer.</span>
              {errorLine('grab_limit')}
            </div>
            <div className="field">
              <label htmlFor={ids.period}>Per</label>
              <select id={ids.period} value={period} onChange={(e) => { setPeriod(e.target.value as typeof period); edit() }}>
                <option value="day">24 hours</option>
                <option value="hour">Hour</option>
              </select>
              {errorLine('limit_period')}
            </div>
          </div>
          <div className="acq-form-pair">
            <div className="field">
              <label htmlFor={ids.pages}>Result pages</label>
              <input id={ids.pages} type="number" min={1} max={10} value={pages} onChange={(e) => { setPages(e.target.value); edit() }} />
              <span className="field-hint">Read per search. Fewer pages use fewer requests.</span>
              {errorLine('search_pages')}
            </div>
            <div className="field">
              <label htmlFor={ids.cache}>Keep results for</label>
              <input id={ids.cache} type="number" min={0} max={1440} value={cache} onChange={(e) => { setCache(e.target.value); edit() }} />
              <span className="field-hint">Minutes. A failed download tries the next release from these without asking again. 0 turns it off.</span>
              {errorLine('cache_minutes')}
            </div>
          </div>
        </fieldset>

        <div className="field">
          <label htmlFor={ids.client}>Download client</label>
          <select id={ids.client} value={clientId} onChange={(e) => { setClientId(e.target.value); edit() }}>
            <option value="">The first {protocol === 'usenet' ? 'Usenet' : 'torrent'} client</option>
            {clients.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
            {clientId && !clients.some((c) => c.id === clientId) && <option value={clientId}>A client of the other kind</option>}
          </select>
          <span className="field-hint">Grabs from this indexer go here.</span>
          {errorLine('download_client_id')}
        </div>

        {result && (
          <p className={result.ok ? 'acq-test ok' : 'acq-test failed'} role="status">
            {result.ok
              ? `The indexer answered.${result.caps?.server_title ? ` ${result.caps.server_title}.` : ''}`
              : `The test failed: ${result.error?.message ?? 'no answer'}`}
          </p>
        )}
        {refusal && !refusal.field && <p className="form-error" role="alert">{refusal.text}</p>}
        <div className="edit-actions">
          {indexer && <button className="btn danger" type="button" onClick={() => setDeleting(true)}>Delete</button>}
          <span className="acq-form-gap" />
          <button className="btn" type="button" onClick={runTest} disabled={test.isPending}>{test.isPending ? 'Testing…' : 'Test'}</button>
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" disabled={save.isPending}>{save.isPending ? 'Saving…' : 'Save'}</button>
        </div>
      </form>
      {deleting && indexer && (
        <ConfirmDialog
          tone="danger"
          layer="page"
          title={`Delete ${indexer.name}?`}
          confirmLabel="Delete"
          pendingLabel="Deleting…"
          pending={remove.isPending}
          onConfirm={() => remove.mutate(indexer.id, { onSuccess: () => onSaved(`Deleted ${indexer.name}.`), onError: (e) => { setDeleting(false); setRefusal(refusalFor(e)) } })}
          onCancel={() => setDeleting(false)}
        >
          <p>kownip no longer searches this indexer.</p>
        </ConfirmDialog>
      )}
    </Drawer>
  )
}
