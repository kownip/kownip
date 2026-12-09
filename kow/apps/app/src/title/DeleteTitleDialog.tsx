// The Delete dialog of a title: a plain confirm. Delete the files too, or keep them and add the folder to the scan
// exclusions. Delete closes the dialog and the title at once; the title leaves the lists before moss answers, and comes
// back with a toast if moss refuses (dropTitle.ts).
import { useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { Checkbox, useToast } from '@kow/shared'
import { TitleDialog } from './TitleDialog'
import { deleteTitleNow } from './dropTitle'
import type { TitleRef } from '../queries/titleAdmin'

/** `onDeleted` runs at once when the person presses Delete, before moss answers: close the dialog and the title. */
export function DeleteTitleDialog({ title, onClose, onDeleted }: { title: TitleRef; onClose: () => void; onDeleted: () => void }) {
  const client = useQueryClient()
  const toast = useToast()
  const [withFiles, setWithFiles] = useState(false)
  const [exclude, setExclude] = useState(true)
  const what = title.kind === 'series' ? 'series' : 'movie'

  const remove = () => {
    void deleteTitleNow(client, title, { deleteFiles: withFiles, exclude: !withFiles && exclude }, toast)
    onDeleted()
  }

  const footer = (
    <>
      <button type="button" className="btn" onClick={onClose}>Cancel</button>
      <button type="button" className="btn danger" onClick={remove}>Delete</button>
    </>
  )
  return (
    <TitleDialog title={title.kind === 'series' ? 'Delete Series' : 'Delete Movie'} description={`Delete "${title.title}" from the library?`} footer={footer} onClose={onClose}>
      <div className="tdf">
        <div className="tdf-checks">
          <Checkbox label={title.kind === 'series' ? 'Delete the series folder and its files' : 'Delete the movie folder and its files'} checked={withFiles}
            onChange={(e) => setWithFiles(e.currentTarget.checked)} />
          <span className="tdf-hint">{withFiles ? 'The files are deleted from disk. This cannot be undone.' : 'The files stay on disk.'}</span>
          <Checkbox label="Exclude from scans" checked={withFiles ? false : exclude} disabled={withFiles} onChange={(e) => setExclude(e.currentTarget.checked)} />
          <span className="tdf-hint">{withFiles ? 'There are no files left to exclude.' : `A scan does not add the ${what} again.`}</span>
        </div>
      </div>
    </TitleDialog>
  )
}
