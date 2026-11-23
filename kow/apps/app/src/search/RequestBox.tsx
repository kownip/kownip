import { useId, useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { ApiError, request, type components } from '@kow/shared'
import { useLibraries } from '../home/useHomeRows'

type TitleRequest = components['schemas']['TitleRequest']

const DONE: Record<TitleRequest['state'], string> = {
  pending: 'Requested. An administrator must approve it.',
  wanted: 'Requested. kownip is looking for a release.',
  grabbed: 'Requested. The download has started.',
  available: 'It is in the library now.',
  declined: 'The request was declined.',
  cancelled: 'The request was cancelled.',
}

/** Ask for a title that no library holds: pick the library and, for a series, the season. */
export function RequestBox({ metadataId, kind }: { metadataId: string; kind: string }) {
  const libraries = useLibraries().filter((l) => (kind === 'series' ? l.kind === 'shows' : l.kind === 'movies'))
  const ids = { library: useId(), season: useId() }
  const [library, setLibrary] = useState('')
  const [season, setSeason] = useState('1')
  const ask = useMutation({
    mutationFn: (body: components['schemas']['TitleRequestInput']) =>
      request<TitleRequest>('/api/v1/requests', { method: 'POST', body }),
  })
  const libraryId = library || libraries[0]?.id || ''

  const submit = (event: FormEvent) => {
    event.preventDefault()
    ask.mutate({
      metadata_id: metadataId,
      library_id: libraryId,
      ...(kind === 'series' ? { season: Number(season) || 1 } : {}),
    })
  }

  if (libraries.length === 0) return null
  if (ask.data) return <p className="sr-hint" role="status">{DONE[ask.data.state]}</p>
  return (
    <form className="sr-request" onSubmit={submit} aria-label="Request this title">
      {libraries.length > 1 && (
        <label htmlFor={ids.library}>
          Library
          <select id={ids.library} value={libraryId} onChange={(e) => setLibrary(e.target.value)}>
            {libraries.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
          </select>
        </label>
      )}
      {kind === 'series' && (
        <label htmlFor={ids.season}>
          Season
          <input id={ids.season} type="number" min={0} value={season} onChange={(e) => setSeason(e.target.value)} />
        </label>
      )}
      <button className="btn primary" type="submit" disabled={ask.isPending || !libraryId}>
        {ask.isPending ? 'Requesting…' : 'Request'}
      </button>
      {ask.isError && (
        <p className="sr-error" role="alert">
          {ask.error instanceof ApiError ? ask.error.message : 'Could not request the title.'}
        </p>
      )}
    </form>
  )
}
