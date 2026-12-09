import { useId, useState } from 'react'
import { CloneIcon, DownloadIcon, Drawer } from '@kow/shared'
import type { CustomFormat } from '../api/queries/formats'
import { exportJson, parseImport, type Draft } from '../pages/formatModel'
import './FormatTransfer.css'

/** A format as JSON in a box to copy or save, so it can go to another moss or be kept. */
export function ExportDialog({ format, onClose, onCopied }: { format: CustomFormat; onClose: () => void; onCopied: (message: string) => void }) {
  const text = exportJson(format)
  const copy = () => {
    void navigator.clipboard?.writeText(text).then(
      () => onCopied(`Copied ${format.name}.`),
      () => onCopied("Couldn't copy. Select the text and copy it."),
    )
  }
  const download = () => {
    const url = URL.createObjectURL(new Blob([text], { type: 'application/json' }))
    const link = document.createElement('a')
    link.href = url
    link.download = `${format.name.replace(/[^\w.-]+/g, '_') || 'format'}.json`
    link.click()
    URL.revokeObjectURL(url)
  }
  return (
    <Drawer
      title={`Export ${format.name}`}
      onClose={onClose}
      footer={
        <>
          <button className="btn" type="button" onClick={download}><DownloadIcon /> Download</button>
          <button className="btn" type="button" onClick={copy}><CloneIcon /> Copy</button>
          <button className="btn primary" type="button" onClick={onClose}>Done</button>
        </>
      }
    >
      <p className="drawer-note">Copy this text, then use Import on a format in any kownip server to add it.</p>
      <textarea className="kow-input format-json" aria-label="Format as JSON" readOnly value={text} rows={16} spellCheck={false} onFocus={(e) => e.currentTarget.select()} />
    </Drawer>
  )
}

/** Pasted JSON in, a draft out. The format in the editor is replaced only when the text is a valid format. */
export function ImportDialog({ onImport, onClose }: { onImport: (draft: Draft) => void; onClose: () => void }) {
  const id = useId()
  const [text, setText] = useState('')
  const [error, setError] = useState<string>()
  const run = () => {
    const result = parseImport(text)
    if ('error' in result) return setError(result.error)
    onImport(result.draft)
  }
  return (
    <Drawer
      title="Import a custom format"
      onClose={onClose}
      footer={
        <>
          <button className="btn" type="button" onClick={onClose}>Cancel</button>
          <button className="btn primary" type="button" disabled={!text.trim()} onClick={run}>Import</button>
        </>
      }
    >
      <p className="drawer-note">Paste the text of an exported format. It replaces the name and the conditions in the editor. Nothing is saved until you save.</p>
      <label className="sr" htmlFor={id}>Format as JSON</label>
      <textarea id={id} className="kow-input format-json" value={text} rows={16} spellCheck={false} data-autofocus="" aria-invalid={error ? true : undefined}
        onChange={(e) => { setText(e.target.value); setError(undefined) }} />
      {error && <p className="form-error" role="alert">{error}</p>}
    </Drawer>
  )
}

