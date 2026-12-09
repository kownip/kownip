import { useId, useState, type FormEvent } from 'react'
import { type Library, useUpdateLibrary } from '../api/queries/libraries'
import { mutationMessage } from '../api/jobActions'
import { Drawer } from '@kow/shared'
import { ScheduleInput } from '../components/ScheduleInput'
import { FactList, FactRow, Field, FormGroup, FormNotice, ToggleList, ToggleRow } from '../components/ModalForm'
import { KIND_LABEL, scheduleOf } from './librariesModel'
import './LibraryEditModal.css'

interface LibraryEditModalProps {
  library: Library
  onClose: () => void
}

/** Edit a library in a centred dialog: only what can be changed, plus the kind and root path read-only because moss
    fixes them at creation. Save closes the dialog (the save hook shows a toast). Removing a library is a row-menu
    action, never an edit. */
export function LibraryEditModal({ library, onClose }: LibraryEditModalProps) {
  const update = useUpdateLibrary()
  const formId = useId()
  const [name, setName] = useState(library.name)
  const [scanSchedule, setScanSchedule] = useState(scheduleOf(library))
  const [scheduleOk, setScheduleOk] = useState(true)
  const [autoMetadata, setAutoMetadata] = useState(library.auto_metadata)
  const [loungeSharing, setLoungeSharing] = useState(library.lounge_sharing ?? false)
  const [nameError, setNameError] = useState<string>()
  const [formError, setFormError] = useState<string>()

  const editError = update.isError ? mutationMessage(update.error, 'update') : undefined
  const error = formError ?? editError

  const clearErrors = () => {
    setNameError(undefined)
    setFormError(undefined)
    if (update.isError) update.reset()
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const trimmed = name.trim()
    if (!trimmed) return setNameError('Give the library a name.')
    if (trimmed.length > 200) return setNameError('Keep the name under 200 characters.')
    if (!scheduleOk) return setFormError('Fix the scan schedule first.')
    clearErrors()
    update.mutate(
      {
        id: library.id,
        // The sharing setting goes only when it changed, so saving a rename never touches it.
        patch: { name: trimmed, scan_schedule: scanSchedule, auto_metadata: autoMetadata, ...(loungeSharing !== (library.lounge_sharing ?? false) ? { lounge_sharing: loungeSharing } : {}) },
      },
      { onSuccess: onClose },
    )
  }

  const title = `Edit ${library.name}`
  const footer = (
    <>
      {error && <FormNotice tone="negative">{error}</FormNotice>}
      <button className="btn" type="button" onClick={onClose}>Cancel</button>
      <button className="btn primary" type="submit" form={formId} disabled={update.isPending}>{update.isPending ? 'Saving…' : 'Save'}</button>
    </>
  )

  return (
    <Drawer title={title} onClose={onClose} variant="modal" className="library-edit-modal" footer={footer}>
      <form id={formId} className="mform" onSubmit={submit} aria-label={title}>
        <FormGroup title="General">
          <Field label="Name" error={nameError}>
            <input
              value={name}
              onChange={(e) => { setName(e.target.value); clearErrors() }}
              maxLength={200}
              autoComplete="off"
              data-autofocus=""
            />
          </Field>
          <div className="mform-field">
            <span className="mform-label">Scan schedule</span>
            <ScheduleInput
              label="Scan schedule"
              allowManual
              value={scanSchedule}
              onChange={(text, valid) => { setScanSchedule(text); setScheduleOk(valid); clearErrors() }}
            />
          </div>
        </FormGroup>

        <FormGroup title="Options">
          <ToggleList>
            <ToggleRow
              label="Automatically look up metadata"
              checked={autoMetadata}
              onChange={(on) => { setAutoMetadata(on); clearErrors() }}
            />
            <ToggleRow
              label="Allow sharing in Lounge Rooms"
              hint="A host can share titles from this library with people who cannot open it."
              checked={loungeSharing}
              onChange={(on) => { setLoungeSharing(on); clearErrors() }}
            />
          </ToggleList>
        </FormGroup>

        <FormGroup
          title="Location"
          lead="kownip fixes the kind and root path at creation. To change them, remove the library and add it again."
        >
          <FactList label="Fixed at creation">
            <FactRow term="Kind">{KIND_LABEL[library.kind]}</FactRow>
            <FactRow term="Root path" path>{library.root_path}</FactRow>
          </FactList>
        </FormGroup>
      </form>
    </Drawer>
  )
}
