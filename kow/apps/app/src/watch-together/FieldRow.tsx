// One field with its submit icon button, for the Watch Together popover and page. In the popover (`onCancel` set) it takes the
// place of the "Join with code" and "Create room" buttons: it opens in focus, grows out of the button that opened it
// (`from`), and Esc or Cancel closes it.
import { useEffect, useRef, type ReactNode } from 'react'
import { CloseIcon, TextInput } from '@kow/shared'

export function FieldRow({ from, label, placeholder, maxLength, value, onChange, canSubmit, submitLabel, icon, onSubmit, onCancel, problem }: {
  from?: 'join' | 'create'
  label: string
  placeholder: string
  maxLength?: number
  value: string
  onChange: (value: string) => void
  canSubmit: boolean
  submitLabel: string
  icon: ReactNode
  onSubmit: () => void
  onCancel?: () => void
  problem?: string
}) {
  const field = useRef<HTMLInputElement>(null)
  const popover = !!onCancel
  useEffect(() => { if (popover) field.current?.focus() }, [popover])
  return (
    <>
      <form className="wt-inline wt-field-row" data-from={from} data-own-escape={popover ? '' : undefined} onSubmit={(ev) => { ev.preventDefault(); if (canSubmit) onSubmit() }}>
        <TextInput ref={field} aria-label={label} placeholder={placeholder} maxLength={maxLength} value={value} autoComplete="off"
          onChange={(ev) => onChange(ev.target.value)}
          onKeyDown={onCancel && ((ev) => { if (ev.key === 'Escape') { ev.preventDefault(); ev.stopPropagation(); onCancel() } })} />
        <button type="submit" className="icon-btn wt-join" data-material="control" aria-label={submitLabel} title={submitLabel} disabled={!canSubmit}>{icon}</button>
        {onCancel && <button type="button" className="icon-btn wt-join" data-material="control" aria-label="Cancel" title="Cancel" onClick={onCancel}><CloseIcon /></button>}
      </form>
      {problem && <p className="wt-note" role="alert">{problem}</p>}
    </>
  )
}
