import { useId, useState, type FormEvent } from 'react'
import { ApiError, Drawer } from '@kow/shared'
import { type Library } from '../api/client'
import { useCreateLibrary } from '../api/hooks'
import { INTERVAL_OPTIONS } from './librariesModel'
import '../components/ListPage.css'

/** Branch on `error.code`, never on the message (API.md). Unknown codes still say what happened. */
function messageFor(error: unknown): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case 'library_exists':
        return 'Another library already uses that folder.'
      case 'invalid_root_path':
        return 'moss cannot use that folder. Use an absolute path to an existing directory it can read.'
      case 'invalid_name':
        return 'moss refused that name. Keep it under 200 characters.'
      case 'invalid_scan_interval':
        return 'That scan interval is not valid.'
      case 'invalid_kind':
        return 'Pick Movies or Shows.'
      default:
        return `moss refused the library (${error.code}).`
    }
  }
  return "Couldn't reach moss. Is it running?"
}

interface CreateLibraryDrawerProps {
  onClose: () => void
  onCreated: (library: Library) => void
}

/** Add a library. The root is typed for now; moss has no directory browser yet. */
export function CreateLibraryDrawer({ onClose, onCreated }: CreateLibraryDrawerProps) {
  const create = useCreateLibrary()
  const hintId = useId()
  const [name, setName] = useState('')
  const [kind, setKind] = useState<'movies' | 'shows'>('movies')
  const [rootPath, setRootPath] = useState('')
  const [scanIntervalS, setScanIntervalS] = useState(21600)
  const [formError, setFormError] = useState<string>()

  const error = formError ?? (create.error ? messageFor(create.error) : undefined)

  const edit = () => {
    setFormError(undefined)
    if (create.isError) create.reset()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const trimmedName = name.trim()
    const trimmedPath = rootPath.trim()
    if (!trimmedName) {
      setFormError('Give the library a name.')
      return
    }
    if (trimmedName.length > 200) {
      setFormError('Keep the name under 200 characters.')
      return
    }
    if (!trimmedPath.startsWith('/')) {
      setFormError('The root path must be absolute, starting with /.')
      return
    }
    setFormError(undefined)
    create.mutate(
      { name: trimmedName, kind, root_path: trimmedPath, scan_interval_s: scanIntervalS },
      { onSuccess: onCreated },
    )
  }

  return (
    <Drawer title="Add library" onClose={onClose}>
      <form className="edit-form" onSubmit={submit} aria-label="Add library">
        <label>
          <span>Name</span>
          <input
            value={name}
            onChange={(e) => { setName(e.target.value); edit() }}
            maxLength={200}
            autoComplete="off"
            data-autofocus
          />
        </label>
        <label>
          <span>Kind</span>
          <select value={kind} onChange={(e) => { setKind(e.target.value as 'movies' | 'shows'); edit() }}>
            <option value="movies">Movies</option>
            <option value="shows">Shows</option>
          </select>
        </label>
        <div className="field">
          <label>
            <span>Root path</span>
            <input
              value={rootPath}
              onChange={(e) => { setRootPath(e.target.value); edit() }}
              placeholder="/srv/media/movies"
              autoComplete="off"
              spellCheck={false}
              aria-describedby={hintId}
            />
          </label>
          <span className="field-hint" id={hintId}>Absolute path to a folder on the moss server.</span>
        </div>
        <label>
          <span>Scan interval</span>
          <select
            value={scanIntervalS}
            onChange={(e) => { setScanIntervalS(Number(e.target.value)); edit() }}
          >
            {INTERVAL_OPTIONS.map(([seconds, label]) => (
              <option key={seconds} value={seconds}>{label}</option>
            ))}
          </select>
        </label>
        {error && <p className="form-error" role="alert">{error}</p>}
        <div className="edit-actions">
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="submit" disabled={create.isPending}>
            {create.isPending ? 'Adding…' : 'Add library'}
          </button>
        </div>
      </form>
    </Drawer>
  )
}
