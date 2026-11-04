import { useState } from 'react'
import { ApiError } from '@kow/shared'
import { useDirectories } from '../api/hooks'

function messageFor(error: unknown): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case 'loopback_only':
        return 'The folder browser works only from the machine running moss until accounts exist.'
      case 'permission_denied':
        return 'moss cannot read that folder.'
      case 'path_not_found':
        return 'That folder does not exist.'
      default:
        return `moss refused the folder (${error.code}).`
    }
  }
  return "Couldn't reach moss. Is it running?"
}

interface FolderPickerProps {
  /** Called with the absolute path of the folder being viewed. */
  onPick: (path: string) => void
  pickLabel: string
}

/** Browse the moss server's folders one level at a time and pick the one being viewed. */
export function FolderPicker({ onPick, pickLabel }: FolderPickerProps) {
  const [path, setPath] = useState<string>()
  const [typed, setTyped] = useState('')
  const listing = useDirectories(path)
  const here = listing.data?.path

  return (
    <div className="folder-picker">
      <form
        className="folder-go"
        onSubmit={(e) => {
          e.preventDefault()
          if (typed.trim().startsWith('/')) setPath(typed.trim())
        }}
      >
        <input
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
          placeholder={here ?? '/srv/media'}
          aria-label="Go to folder"
          autoComplete="off"
          spellCheck={false}
        />
        <button className="btn" type="submit">Go</button>
      </form>
      {listing.isError && <p className="form-error" role="alert">{messageFor(listing.error)}</p>}
      {listing.data && (
        <>
          <div className="folder-here">
            <button
              className="btn"
              type="button"
              disabled={listing.data.parent == null}
              onClick={() => setPath(listing.data.parent ?? undefined)}
            >
              Up
            </button>
            <code className="folder-path">{listing.data.path}</code>
          </div>
          <ul className="folder-list" aria-label="Folders">
            {listing.data.entries.map((e) => (
              <li key={e.path}>
                <button className="folder-entry" type="button" onClick={() => { setPath(e.path); setTyped('') }}>
                  {e.name}
                </button>
              </li>
            ))}
            {listing.data.entries.length === 0 && <li className="drawer-note">No folders in here.</li>}
          </ul>
          {listing.data.truncated && <p className="drawer-note">Only the first folders are listed. Type a path to go deeper.</p>}
          <div className="edit-actions">
            <button className="btn primary" type="button" onClick={() => onPick(listing.data.path)}>
              {pickLabel}
            </button>
          </div>
        </>
      )}
      {listing.isPending && <p className="drawer-note">Loading…</p>}
    </div>
  )
}
