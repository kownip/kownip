import { useId, useState, type FormEvent } from 'react'
import { ApiError, useToast } from '@kow/shared'
import { useChangeSettings, type DownloaderSettings } from '../../../api/queries/downloader'
import { useReportDirty } from './SectionFooter'
import { fieldOf } from './settingsModel'
import { useDraft } from './useDraft'

/** One section of the downloader-wide settings as a form: its values over the saved ones, what it refuses before it
    sends, and the save, which sends the section's part with the rest of the settings as they are. `fields` maps a field
    of the API to the form's own name where they differ. A refusal that names no field of the form is `refusal`, for
    the dialog's footer. */
export function useSettingsForm<F extends object>({ saved, problems, part, fields = {} }: {
  saved: F
  problems: (form: F) => Partial<Record<keyof F, string>>
  part: (form: F) => Partial<DownloaderSettings>
  fields?: Record<string, keyof F>
}) {
  const formId = useId()
  const toast = useToast()
  const change = useChangeSettings()
  const draft = useDraft(saved)
  const [refused, setRefused] = useState<{ field?: string; text: string }>()
  const [tried, setTried] = useState(false)
  useReportDirty(draft.dirty)

  const local = problems(draft.value)
  const formField = (field?: string): string | undefined => {
    const name = field && (fields[field] ?? field)
    return name && name in draft.value ? String(name) : undefined
  }

  return {
    formId,
    form: draft.value,
    dirty: draft.dirty,
    saving: change.isPending,
    set: (patch: Partial<F>) => { draft.set(patch); setRefused(undefined) },
    cancel: () => { draft.reset(); setRefused(undefined); setTried(false) },
    /** What is wrong with a field: what the form refuses (once Save was pressed), else what the server refused. */
    errorOf: (field: keyof F): string | undefined => (tried ? local[field] : undefined) ?? (refused && formField(refused.field) === String(field) ? refused.text : undefined),
    refusal: refused && !formField(refused.field) ? refused.text : undefined,
    submit: (event: FormEvent) => {
      event.preventDefault()
      setTried(true)
      if (Object.keys(local).length > 0) return
      change.mutate(part(draft.value), {
        onSuccess: () => { draft.reset(); setTried(false); toast('Saved the settings.') },
        onError: (error) => setRefused({ field: fieldOf(error), text: error instanceof ApiError ? error.message : 'Could not save the settings.' }),
      })
    },
  }
}
