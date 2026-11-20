import { useEffect, useId, useRef, useState, type FocusEvent } from 'react'
import { ResetIcon, TextInput } from '@kow/shared'
import type { Quality } from '../api/client'
import './SizeRow.css'
import { useResetQualityLimits, useSetQualityLimits } from '../api/quality'
import { EPISODE_MINUTES, FILM_MINUTES, limitText, readLimits, sameLimits, sizeRange } from '../pages/acquisitionModel'

/** One quality's size limits. The three fields save when focus leaves the row, if they changed and read as
    valid. A wrong value stays in the field with the reason beside it; nothing is sent. */
export function SizeRow({ quality, onSaved }: { quality: Quality; onSaved: (message: string) => void }) {
  const set = useSetQualityLimits()
  const reset = useResetQualityLimits()
  const ids = { min: useId(), preferred: useId(), max: useId() }
  const [text, setText] = useState({ min: limitText(quality.limits.min), preferred: limitText(quality.limits.preferred), max: limitText(quality.limits.max) })
  const [error, setError] = useState<string>()
  const [stamp, setStamp] = useState(false)
  const row = useRef<HTMLLIElement>(null)

  // The saved limits are the source of truth: when they change (a save, a reset), the fields show them. The
  // state is adjusted while rendering, which React allows, so no extra render shows the old text.
  const { min, preferred, max } = quality.limits
  const saved = `${min}|${preferred}|${max}`
  const [seen, setSeen] = useState(saved)
  if (seen !== saved) {
    setSeen(saved)
    setText({ min: limitText(min), preferred: limitText(preferred), max: limitText(max) })
    setError(undefined)
  }

  useEffect(() => {
    if (!stamp) return
    const gone = window.setTimeout(() => setStamp(false), 2200)
    return () => window.clearTimeout(gone)
  }, [stamp])

  const leave = (event: FocusEvent) => {
    if (row.current?.contains(event.relatedTarget as Node | null)) return
    const read = readLimits(text.min, text.preferred, text.max)
    if ('error' in read) return setError(read.error)
    setError(undefined)
    if (sameLimits(read.limits, quality.limits)) return
    set.mutate(
      { key: quality.key, limits: read.limits },
      {
        onSuccess: () => setStamp(true),
        onError: () => setError(`Couldn't save ${quality.name}. Is moss running?`),
      },
    )
  }

  const doReset = () =>
    reset.mutate(quality.key, {
      onSuccess: () => onSaved(`Reset ${quality.name} to its default sizes.`),
      onError: () => setError(`Couldn't reset ${quality.name}. Is moss running?`),
    })

  const field = (name: 'min' | 'preferred' | 'max', label: string, placeholder: string) => (
    <div className="size-field">
      <label htmlFor={ids[name]}>{label}</label>
      <TextInput
        id={ids[name]}
        inputMode="decimal"
        autoComplete="off"
        placeholder={placeholder}
        value={text[name]}
        aria-invalid={error ? true : undefined}
        onChange={(e) => { setText({ ...text, [name]: e.target.value }); setError(undefined) }}
      />
    </div>
  )

  return (
    <li ref={row} className="size-row" onBlur={leave} data-customized={quality.customized || undefined}>
      <div className="size-name">
        <span className="size-title">{quality.name}</span>
        <span className="size-range">
          <span>{EPISODE_MINUTES} min: {sizeRange(quality.limits, EPISODE_MINUTES)}</span>
          <span>{FILM_MINUTES} min: {sizeRange(quality.limits, FILM_MINUTES)}</span>
        </span>
        {error && <span className="size-error" role="alert">{error}</span>}
      </div>
      <div className="size-fields">
        {field('min', 'Minimum', '0')}
        {field('preferred', 'Preferred', 'None')}
        {field('max', 'Maximum', 'None')}
        <button type="button" className="size-reset" aria-label={`Reset ${quality.name} to default`} disabled={!quality.customized || reset.isPending} onClick={doReset}>
          <ResetIcon />
        </button>
        <span className="size-stamp" role="status">{stamp ? 'Saved' : ''}</span>
      </div>
    </li>
  )
}
