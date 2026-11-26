// The Delete dialog of a title: delete the files too, or keep them and add the folder to the scan exclusions. Delete
// stays off until the person types the title's name.
import { useId, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { Checkbox, TextInput } from '@kow/shared'
import { TitleDialog } from './TitleDialog'
import { deleteTitle, filesNotDeleted, refusalText, type TitleRef } from './titleAdmin'

export function DeleteTitleDialog({ title, onClose, onDeleted }: { title: TitleRef; onClose: () => void; onDeleted: () => void }) {
  const client = useQueryClient()
  const uid = useId()
  const [withFiles, setWithFiles] = useState(false)
  const [exclude, setExclude] = useState(true)
  const [typed, setTyped] = useState('')
  const [pending, setPending] = useState(false)
  const [refusal, setRefusal] = useState<{ text: string; files: string[] } | null>(null)
  const named = typed.trim() === title.title.trim()
  const what = title.kind === 'series' ? 'series' : 'movie'

  const remove = async () => {
    setPending(true)
    setRefusal(null)
    try {
      await deleteTitle(title, { deleteFiles: withFiles, exclude: !withFiles && exclude })
      // Lists that held the title load again when they show next; the title's own queries are not asked again.
      void client.invalidateQueries({ refetchType: 'none' })
      onDeleted()
    } catch (err) {
      setPending(false)
      const files = filesNotDeleted(err)
      setRefusal({
        text: files.length > 0 ? `Some files could not be deleted, so the ${what} is kept. Delete again to finish.` : refusalText(err, `Couldn't delete the ${what}`),
        files,
      })
    }
  }

  const footer = (
    <>
      <button type="button" className="btn" onClick={onClose}>Cancel</button>
      <button type="button" className="btn danger" disabled={!named || pending} onClick={() => void remove()}>{pending ? 'Deleting…' : 'Delete'}</button>
    </>
  )
  return (
    <TitleDialog title={title.kind === 'series' ? 'Delete Series' : 'Delete Movie'} description={title.title} footer={footer} onClose={onClose}>
      <div className="tdf">
        <div className="tdf-checks">
          <Checkbox label={title.kind === 'series' ? 'Delete the series folder and its files' : 'Delete the movie folder and its files'} checked={withFiles}
            onChange={(e) => setWithFiles(e.currentTarget.checked)} />
          <span className="tdf-hint">{withFiles ? 'The files are deleted from disk. This cannot be undone.' : 'The files stay on disk.'}</span>
          <Checkbox label="Exclude from scans" checked={withFiles ? false : exclude} disabled={withFiles} onChange={(e) => setExclude(e.currentTarget.checked)} />
          <span className="tdf-hint">{withFiles ? 'There are no files left to exclude.' : `A scan does not add the ${what} again.`}</span>
        </div>
        <div className="tdf-field">
          <label htmlFor={uid}>Type the name to confirm</label>
          <span id={`${uid}-hint`} className="tdf-hint">{title.title}</span>
          <TextInput id={uid} value={typed} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false} aria-describedby={`${uid}-hint`}
            onChange={(e) => setTyped(e.currentTarget.value)}
            onKeyDown={(e) => { if (e.key === 'Enter' && !e.nativeEvent.isComposing && named && !pending) { e.preventDefault(); void remove() } }} />
        </div>
        {refusal && (
          <div className="tdf-error" role="alert">
            <p>{refusal.text}</p>
            {refusal.files.length > 0 && <ul className="tdf-failed">{refusal.files.map((f) => <li key={f}>{f}</li>)}</ul>}
          </div>
        )}
      </div>
    </TitleDialog>
  )
}
