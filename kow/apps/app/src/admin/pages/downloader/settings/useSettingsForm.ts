import { useId, useState, type FormEvent } from 'react'
import { useToast } from '@kow/shared'
import type { DownloadClientInput } from '../../../api/queries/downloadClients'
import { downloaderInput, type Downloader } from '../../../api/queries/downloader'
import { useClientWrites, type Refusal } from '../../../components/clientWrites'
import { useReportDirty } from './SectionFooter'
import { useDraft } from './useDraft'

/** One section of a downloader's settings as a form: its values over the saved ones, what it refuses before it sends,
    and the save, which sends the whole client with the section's part laid over it. `fields` maps a field of the API
    to the form's own name where they differ. A refusal that names no field of the form is `refusal`, for the dialog's
    footer. `dialog` is the question kownip asks when the save would take the source of library files. */
export function useSettingsForm<F extends object>({ client, saved, problems, part, fields = {} }: {
  client: Downloader
  saved: F
  problems: (form: F) => Partial<Record<keyof F, string>>
  part: (form: F) => Partial<DownloadClientInput>
  fields?: Record<string, keyof F>
}) {
  const formId = useId()
  const toast = useToast()
  const draft = useDraft(saved)
  const [refused, setRefused] = useState<Refusal>()
  const [tried, setTried] = useState(false)
  const writes = useClientWrites({
    client,
    onSaved: (message) => { draft.reset(); setTried(false); toast(message) },
    onRefused: setRefused,
  })
  useReportDirty(draft.dirty)

  const local = problems(draft.value)
  /** The form's field for a field the API names: `fast_start.fast_start_bytes` is `fast_start_bytes`. */
  const formField = (field?: string): string | undefined => {
    if (!field) return undefined
    const last = field.split('.').at(-1) ?? field
    const name = String(fields[field] ?? fields[last] ?? last)
    return name in draft.value ? name : undefined
  }

  return {
    formId,
    form: draft.value,
    dirty: draft.dirty,
    saving: writes.saving || !!writes.checking,
    dialog: writes.dialog,
    set: (patch: Partial<F>) => { draft.set(patch); setRefused(undefined) },
    cancel: () => { draft.reset(); setRefused(undefined); setTried(false) },
    /** What is wrong with a field: what the form refuses (once Save was pressed), else what the server refused. */
    errorOf: (field: keyof F): string | undefined => (tried ? local[field] : undefined) ?? (refused && formField(refused.field) === String(field) ? refused.text : undefined),
    refusal: refused && !formField(refused.field) ? refused.text : undefined,
    submit: (event: FormEvent) => {
      event.preventDefault()
      setTried(true)
      if (Object.keys(local).length > 0) return
      writes.save({ ...downloaderInput(client), ...part(draft.value) })
    },
  }
}
