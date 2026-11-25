import { useId, useState, type FormEvent } from 'react'
import type { Library } from '../api/client'
import { mutationMessage, useUpdateLibrary } from '../api/hooks'
import { Drawer } from '@kow/shared'
import { ScheduleInput } from '../components/ScheduleInput'
import { KIND_LABEL, scheduleOf } from './librariesModel'
import '../components/ListPage.css'

interface LibraryEditDrawerProps {
  library: Library
  onClose: () => void
}

/** Edit a library: only what can be changed, plus the kind and root path read-only because moss
    fixes them at creation. Removing a library is a row-menu action, never an edit. */
export function LibraryEditDrawer({ library, onClose }: LibraryEditDrawerProps) {
  const update = useUpdateLibrary()
  const noteId = useId()
  const [saved, setSaved] = useState(false)
  const [name, setName] = useState(library.name)
  const [scanSchedule, setScanSchedule] = useState(scheduleOf(library))
  const [scheduleOk, setScheduleOk] = useState(true)
  const [autoMetadata, setAutoMetadata] = useState(library.auto_metadata)
  const [loungeSharing, setLoungeSharing] = useState(library.lounge_sharing ?? false)
  const [formError, setFormError] = useState<string>()

  const editError = update.isError ? mutationMessage(update.error, 'update') : undefined
  const error = formError ?? editError

  const clearErrors = () => {
    setFormError(undefined)
    setSaved(false)
    if (update.isError) update.reset()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const trimmed = name.trim()
    if (!trimmed) {
      setFormError('Give the library a name.')
      return
    }
    if (trimmed.length > 200) {
      setFormError('Keep the name under 200 characters.')
      return
    }
    if (!scheduleOk) {
      setFormError('Fix the scan schedule first.')
      return
    }
    setFormError(undefined)
    update.mutate(
      {
        id: library.id,
        // The sharing setting goes only when it changed, so saving a rename never touches it.
        patch: { name: trimmed, scan_schedule: scanSchedule, auto_metadata: autoMetadata, ...(loungeSharing !== (library.lounge_sharing ?? false) ? { lounge_sharing: loungeSharing } : {}) },
      },
      { onSuccess: () => setSaved(true) },
    )
  }

  return (
    <Drawer title={`Edit ${library.name}`} onClose={onClose}>
      <section className="drawer-section">
        <form className="edit-form" onSubmit={submit} aria-label={`Edit ${library.name}`}>
          <label>
            <span>Name</span>
            <input
              value={name}
              onChange={(e) => { setName(e.target.value); clearErrors() }}
              maxLength={200}
              autoComplete="off"
              data-autofocus
            />
          </label>
          <div className="edit-field">
            <span>Scan schedule</span>
            <ScheduleInput
              label="Scan schedule"
              allowManual
              value={scanSchedule}
              onChange={(text, valid) => { setScanSchedule(text); setScheduleOk(valid); clearErrors() }}
            />
          </div>
          <label>
            <input
              type="checkbox"
              role="switch"
              checked={autoMetadata}
              onChange={(e) => { setAutoMetadata(e.target.checked); clearErrors() }}
            />
            <span>Automatically look up metadata</span>
          </label>
          <label>
            <input
              type="checkbox"
              role="switch"
              checked={loungeSharing}
              onChange={(e) => { setLoungeSharing(e.target.checked); clearErrors() }}
              aria-describedby={`${noteId}-lounge`}
            />
            <span>Allow sharing in Lounge Rooms</span>
            <span className="field-hint" id={`${noteId}-lounge`}>
              A host can share titles from this library with people who cannot open it.
            </span>
          </label>
          <div className="field">
            <label>
              <span>Kind</span>
              <input value={KIND_LABEL[library.kind]} readOnly aria-describedby={noteId} />
            </label>
            <label>
              <span>Root path</span>
              <input value={library.root_path} readOnly aria-describedby={noteId} />
            </label>
            <span className="field-hint" id={noteId}>
              kownip fixes the kind and root path at creation. To change them, remove the library and add it again.
            </span>
          </div>
          {error && <p className="form-error" role="alert">{error}</p>}
          <div className="edit-actions">
            <button className="btn primary" type="submit" disabled={update.isPending}>Save</button>
            {saved && <span className="saved" role="status">Saved</span>}
          </div>
        </form>
      </section>
    </Drawer>
  )
}
