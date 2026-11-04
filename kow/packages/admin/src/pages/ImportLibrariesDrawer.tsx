import { useState } from 'react'
import { ApiError, Drawer } from '@kow/shared'
import { scanLibrary, type LibraryImportResults } from '../api/client'
import { useImportLibraries, useLibraryImportPreview } from '../api/hooks'
import { FolderPicker } from './FolderPicker'
import { INTERVAL_OPTIONS } from './librariesModel'
import {
  DEFAULT_OPTIONS,
  confidenceLabel,
  finalName,
  importRequest,
  rowFor,
  type ImportOptions,
  type Kind,
  type RowEdit,
} from './importModel'
import '../components/ListPage.css'

function errorText(error: unknown): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case 'loopback_only':
        return 'The folder import works only from the machine running moss until accounts exist.'
      case 'invalid_items':
        return 'Pick between 1 and 200 folders.'
      default:
        return `moss refused the import (${error.code}).`
    }
  }
  return "Couldn't reach moss. Is it running?"
}

interface ImportLibrariesDrawerProps {
  onClose: () => void
  /** Called after an import with how many libraries were created. */
  onImported: (created: number) => void
}

/** Add many libraries from the folders of one parent folder, named after the folders. */
export function ImportLibrariesDrawer({ onClose, onImported }: ImportLibrariesDrawerProps) {
  const [folder, setFolder] = useState<string>()
  const preview = useLibraryImportPreview(folder)
  const doImport = useImportLibraries()
  const [edits, setEdits] = useState<Record<string, RowEdit>>({})
  const [options, setOptions] = useState<ImportOptions>(DEFAULT_OPTIONS)
  const [scanIntervalS, setScanIntervalS] = useState(21600)
  const [scanAfter, setScanAfter] = useState(true)
  const [results, setResults] = useState<LibraryImportResults['results']>()

  const edit = (path: string, change: RowEdit) => setEdits((m) => ({ ...m, [path]: { ...m[path], ...change } }))
  const option = (change: Partial<ImportOptions>) => setOptions((o) => ({ ...o, ...change }))

  const rows = (preview.data?.items ?? []).map((c) => rowFor(c, edits[c.root_path], options))
  const chosen = rows.filter((r) => r.selected)

  const setAll = (pick: (r: (typeof rows)[number]) => boolean) =>
    setEdits((m) => {
      const next = { ...m }
      for (const r of rows) next[r.candidate.root_path] = { ...next[r.candidate.root_path], selected: pick(r) }
      return next
    })

  const submit = () => {
    doImport.mutate(importRequest(rows, options, scanIntervalS), {
      onSuccess: async (res) => {
        const created = res.results.filter((r) => r.status === 'created')
        if (scanAfter) {
          await Promise.allSettled(created.flatMap((r) => (r.library ? [scanLibrary(r.library.id)] : [])))
        }
        setResults(res.results)
        onImported(created.length)
      },
    })
  }

  if (results) {
    const count = (s: string) => results.filter((r) => r.status === s).length
    const problems = results.filter((r) => r.status !== 'created')
    return (
      <Drawer title="Import libraries" onClose={onClose}>
        <div className="drawer-section">
          <h3>
            Added {count('created')} {count('created') === 1 ? 'library' : 'libraries'}
          </h3>
          <p className="drawer-note">
            {count('exists') > 0 && `${count('exists')} already existed. `}
            {count('failed') > 0 && `${count('failed')} could not be added. `}
            {scanAfter && count('created') > 0 && 'Scans were started for the new libraries.'}
          </p>
          {problems.length > 0 && (
            <ul className="failed-list">
              {problems.map((r) => (
                <li key={r.root_path} className="well">
                  <span>{r.name}</span>
                  <span className="m">{r.status === 'exists' ? 'Another library already uses this folder.' : r.error?.message}</span>
                </li>
              ))}
            </ul>
          )}
          <button className="btn primary" type="button" onClick={onClose}>Done</button>
        </div>
      </Drawer>
    )
  }

  return (
    <Drawer title="Import libraries" onClose={onClose}>
      {folder === undefined ? (
        <div className="drawer-section">
          <h3>Pick the folder that holds your libraries</h3>
          <p className="drawer-note">
            Each folder inside it becomes a library named after the folder, like a Plex or Sonarr
            media root with Movies, TV and Anime folders.
          </p>
          <FolderPicker pickLabel="Use this folder" onPick={setFolder} />
        </div>
      ) : (
        <form className="edit-form" aria-label="Import libraries" onSubmit={(e) => { e.preventDefault(); submit() }}>
          <div className="drawer-section">
            <h3>Folders in</h3>
            <code className="folder-path">{preview.data?.path ?? folder}</code>
            <button className="btn" type="button" onClick={() => { setFolder(undefined); setEdits({}) }}>
              Change folder
            </button>
          </div>

          {preview.isPending && <p className="drawer-note">Looking at the folders…</p>}
          {preview.isError && <p className="form-error" role="alert">{errorText(preview.error)}</p>}
          {preview.data && rows.length === 0 && <p className="drawer-note">There are no folders in there.</p>}

          {rows.length > 0 && (
            <>
              <div className="drawer-section">
                <h3>Options</h3>
                <label className="check">
                  <input type="checkbox" checked={options.detect} onChange={(e) => option({ detect: e.target.checked })} />
                  <span>Detect movies or shows from what is inside</span>
                </label>
                <label>
                  <span>{options.detect ? 'Kind when it cannot tell' : 'Kind for every library'}</span>
                  <select value={options.defaultKind} onChange={(e) => option({ defaultKind: e.target.value as Kind })}>
                    <option value="movies">Movies</option>
                    <option value="shows">Shows</option>
                  </select>
                </label>
                <label>
                  <span>Name prefix</span>
                  <input value={options.prefix} onChange={(e) => option({ prefix: e.target.value })} autoComplete="off" />
                </label>
                <label>
                  <span>Name suffix</span>
                  <input value={options.suffix} onChange={(e) => option({ suffix: e.target.value })} autoComplete="off" />
                </label>
                <label>
                  <span>Scan interval</span>
                  <select value={scanIntervalS} onChange={(e) => setScanIntervalS(Number(e.target.value))}>
                    {INTERVAL_OPTIONS.map(([seconds, label]) => (
                      <option key={seconds} value={seconds}>{label}</option>
                    ))}
                  </select>
                </label>
                <label className="check">
                  <input type="checkbox" checked={scanAfter} onChange={(e) => setScanAfter(e.target.checked)} />
                  <span>Scan each new library right away</span>
                </label>
              </div>

              <div className="drawer-section">
                <h3>Libraries to add</h3>
                <div className="edit-actions">
                  <button className="btn" type="button" onClick={() => setAll((r) => r.candidate.recommended)}>Recommended</button>
                  <button className="btn" type="button" onClick={() => setAll(() => true)}>All</button>
                  <button className="btn" type="button" onClick={() => setAll(() => false)}>None</button>
                </div>
                <ul className="import-rows">
                  {rows.map((r) => {
                    const c = r.candidate
                    const path = c.root_path
                    const label = confidenceLabel(c)
                    return (
                      <li key={path} className="well import-row">
                        <label className="check">
                          <input
                            type="checkbox"
                            checked={r.selected}
                            aria-label={`Add ${c.name}`}
                            onChange={(e) => edit(path, { selected: e.target.checked })}
                          />
                          <input
                            value={r.name}
                            aria-label={`Name for ${c.name}`}
                            maxLength={200}
                            onChange={(e) => edit(path, { name: e.target.value })}
                          />
                        </label>
                        <select
                          aria-label={`Kind for ${c.name}`}
                          value={r.kind}
                          onChange={(e) => edit(path, { kind: e.target.value as Kind })}
                        >
                          <option value="movies">Movies</option>
                          <option value="shows">Shows</option>
                        </select>
                        <span className="field-hint">
                          {c.note ? `${c.note}. ` : ''}
                          {label ? `${label}: ` : ''}
                          {c.reason}
                          {finalName(r, options) !== c.name && r.selected ? ` Will be named "${finalName(r, options)}".` : ''}
                        </span>
                      </li>
                    )
                  })}
                </ul>
              </div>
            </>
          )}

          {doImport.isError && <p className="form-error" role="alert">{errorText(doImport.error)}</p>}
          <div className="edit-actions">
            <button className="btn" type="button" onClick={onClose}>Cancel</button>
            <button className="btn primary" type="submit" disabled={chosen.length === 0 || doImport.isPending}>
              {doImport.isPending ? 'Adding…' : `Add ${chosen.length} ${chosen.length === 1 ? 'library' : 'libraries'}`}
            </button>
          </div>
        </form>
      )}
    </Drawer>
  )
}
