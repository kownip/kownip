// The Manage files dialog of a title (Manage Episodes for a series), as Sonarr's: the title's files with their
// episodes, quality, languages, release group and size. Edit sets a file's quality, languages and release group;
// the chosen files can be deleted from disk, after a confirm.
import { useId, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Checkbox, ConfirmDialog, Select, TextInput } from '@kow/shared'
import { TitleDialog } from './TitleDialog'
import {
  deleteFiles, episodeCode, filesKey, formatSize, loadFiles, loadQualities, refusalText, updateFile,
  type DeleteFilesResult, type TitleFile, type TitleRef,
} from './titleAdmin'

const fileName = (path: string) => path.split('/').at(-1) ?? path
const codes = (f: TitleFile) => f.episodes.map((e) => episodeCode(e.season, e.number)).join(', ')

/** The body of a file edit: only the fields that changed. Languages are a comma list; an empty group clears it. */
export function filePatch(file: TitleFile, draft: { quality: string; languages: string; release_group: string }) {
  const body: { quality?: string; languages?: string[]; release_group?: string | null } = {}
  if (draft.quality && draft.quality !== file.quality?.key) body.quality = draft.quality
  const languages = draft.languages.split(',').map((l) => l.trim()).filter(Boolean)
  if (languages.join() !== file.languages.join()) body.languages = languages
  const group = draft.release_group.trim()
  if (group !== (file.release_group ?? '')) body.release_group = group || null
  return body
}

function FileEditor({ file, onDone }: { file: TitleFile; onDone: (saved: boolean) => void }) {
  const uid = useId()
  const qualities = useQuery({ queryKey: ['qualities'], queryFn: loadQualities, retry: false, staleTime: 60_000 })
  const [draft, setDraft] = useState({ quality: file.quality?.key ?? '', languages: file.languages.join(', '), release_group: file.release_group ?? '' })
  const [saving, setSaving] = useState(false)
  const [refusal, setRefusal] = useState<string | null>(null)
  const body = filePatch(file, draft)
  const changed = Object.keys(body).length > 0
  const qualityName = qualities.data?.items.find((q) => q.key === draft.quality)?.name ?? file.quality?.name ?? 'Unknown'

  const save = async () => {
    setSaving(true)
    setRefusal(null)
    try {
      await updateFile(file.id, body)
      onDone(true)
    } catch (err) {
      setSaving(false)
      setRefusal(refusalText(err, "Couldn't save the file"))
    }
  }

  return (
    <div className="tdm-edit">
      <div className="tdf-field">
        <span className="tdf-label" aria-hidden="true">Quality</span>
        <Select field name="Quality" value={qualities.isPending ? 'Loading…' : qualityName}
          items={(qualities.data?.items ?? []).map((q) => ({ label: q.name, checked: q.key === draft.quality, onSelect: () => setDraft({ ...draft, quality: q.key }) }))} />
      </div>
      <div className="tdf-field">
        <label htmlFor={`${uid}-lang`}>Languages</label>
        <span id={`${uid}-lang-hint`} className="tdf-hint">Separate languages with a comma, for example English, French.</span>
        <TextInput id={`${uid}-lang`} value={draft.languages} aria-describedby={`${uid}-lang-hint`} onChange={(e) => setDraft({ ...draft, languages: e.currentTarget.value })} />
      </div>
      <div className="tdf-field">
        <label htmlFor={`${uid}-group`}>Release group</label>
        <TextInput id={`${uid}-group`} value={draft.release_group} autoCapitalize="none" autoCorrect="off" spellCheck={false} onChange={(e) => setDraft({ ...draft, release_group: e.currentTarget.value })} />
      </div>
      {refusal && <p className="tdf-error" role="alert">{refusal}</p>}
      <div className="tdm-edit-actions">
        <button type="button" className="btn" onClick={() => onDone(false)}>Cancel</button>
        <button type="button" className="btn primary" disabled={!changed || saving} onClick={() => void save()}>{saving ? 'Saving…' : 'Save'}</button>
      </div>
    </div>
  )
}

export function ManageFilesDialog({ title, onClose }: { title: TitleRef; onClose: () => void }) {
  const client = useQueryClient()
  const key = filesKey(title)
  const files = useQuery({ queryKey: key, queryFn: () => loadFiles(title), retry: false })
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set())
  const [editing, setEditing] = useState<string | null>(null)
  const [asking, setAsking] = useState(false)
  const [pending, setPending] = useState(false)
  const [result, setResult] = useState<{ text: string; failed: string[] } | null>(null)
  const items = files.data?.items ?? []
  const picked = items.filter((f) => chosen.has(f.id))
  const pathOf = new Map(items.map((f) => [f.id, f.rel_path]))

  const toggle = (id: string, on: boolean) => setChosen((s) => { const next = new Set(s); if (on) next.add(id); else next.delete(id); return next })
  const refresh = () => {
    void client.invalidateQueries({ queryKey: key })
    void client.invalidateQueries({ queryKey: ['title', title.id] })
    if (title.kind === 'series') void client.invalidateQueries({ queryKey: ['series-episodes', title.id] })
  }

  const remove = async () => {
    setPending(true)
    try {
      const res: DeleteFilesResult = await deleteFiles(picked.map((f) => f.id))
      setChosen(new Set())
      setResult(res.failed.length > 0
        ? { text: res.failed.length === 1 ? '1 file could not be deleted.' : `${res.failed.length} files could not be deleted.`, failed: res.failed.map((f) => `${pathOf.get(f.id) ?? f.id}: ${f.reason}`) }
        : null)
      refresh()
    } catch (err) {
      setResult({ text: refusalText(err, "Couldn't delete the files"), failed: [] })
    } finally {
      setAsking(false)
      setPending(false)
    }
  }

  const all = items.length > 0 && picked.length === items.length
  let body
  if (files.isError) body = <p className="tdf-note" role="alert">The files could not be loaded.</p>
  else if (files.isPending) body = <p className="tdf-note">Loading…</p>
  else if (items.length === 0) body = <p className="tdf-note">This title has no files.</p>
  else body = (
    <div className="tdm">
      <div className="tdm-all">
        <Checkbox label={all ? 'Clear the selection' : 'Select all files'} checked={all} indeterminate={picked.length > 0 && !all}
          onChange={(e) => setChosen(e.currentTarget.checked ? new Set(items.map((f) => f.id)) : new Set())} />
      </div>
      <ul className="tdm-files" aria-label="Files">
        {items.map((f) => {
          const facts = [f.quality?.name, f.languages.join(', '), f.release_group, formatSize(f.size), f.custom_format_score != null ? `Score ${f.custom_format_score}` : null].filter(Boolean)
          return (
            <li key={f.id} className="tdm-file" data-material="well">
              <div className="tdm-row">
                <Checkbox aria-label={`Select ${fileName(f.rel_path)}`} checked={chosen.has(f.id)} onChange={(e) => toggle(f.id, e.currentTarget.checked)} />
                <div className="tdm-text">
                  <p className="tdm-name" title={f.rel_path}>{f.episodes.length > 0 && <span className="tdm-code">{codes(f)}</span>}{fileName(f.rel_path)}</p>
                  <p className="tdm-facts">{facts.join(' · ')}</p>
                </div>
                <button type="button" className="btn tdm-edit-btn" aria-expanded={editing === f.id} aria-label={`Edit ${fileName(f.rel_path)}`}
                  onClick={() => setEditing(editing === f.id ? null : f.id)}>Edit</button>
              </div>
              {editing === f.id && <FileEditor file={f} onDone={(saved) => { setEditing(null); if (saved) refresh() }} />}
            </li>
          )
        })}
      </ul>
    </div>
  )

  return (
    <TitleDialog title={title.kind === 'series' ? 'Manage Episodes' : 'Manage Files'} description={title.title} onClose={onClose}
      footer={<>
        {result && (
          <div className="tdf-error drawer-foot-start" role="alert">
            <p>{result.text}</p>
            {result.failed.length > 0 && <ul className="tdf-failed">{result.failed.map((f) => <li key={f}>{f}</li>)}</ul>}
          </div>
        )}
        <button type="button" className="btn danger" disabled={picked.length === 0} onClick={() => { setResult(null); setAsking(true) }}>
          {picked.length > 0 ? `Delete ${picked.length}` : 'Delete'}
        </button>
        <button type="button" className="btn" onClick={onClose}>Close</button>
      </>}>
      {body}
      {asking && (
        <ConfirmDialog title={picked.length === 1 ? 'Delete 1 file?' : `Delete ${picked.length} files?`} tone="danger" confirmLabel="Delete" pending={pending} pendingLabel="Deleting…"
          onConfirm={() => void remove()} onCancel={() => setAsking(false)}>
          <p>The files are deleted from disk. This cannot be undone.</p>
          <ul className="tdf-failed">{picked.map((f) => <li key={f.id}>{f.rel_path}</li>)}</ul>
        </ConfirmDialog>
      )}
    </TitleDialog>
  )
}
