import { useId, useState, type KeyboardEvent } from 'react'
import { CloseIcon } from '@kow/shared'
import { MAX_TAGS, normalizeTag, tagProblem } from '../../title/titleAdmin'
import './TagsField.css'

/** The tags of a client as chips, with a text field to add one. Enter, a comma or leaving the field adds the typed tag
    after kownip's rule for tags is checked. A tag that matches a title's tag sends that title's downloads here. */
export function TagsField({ label, hint, value, onChange, error }: {
  label: string
  hint?: string
  value: string[]
  onChange: (tags: string[]) => void
  /** A refusal from kownip for the field. */
  error?: string
}) {
  const id = useId()
  const [text, setText] = useState('')
  const [problem, setProblem] = useState<string | null>(null)

  const add = () => {
    const tag = normalizeTag(text)
    if (!tag) return
    const why = tagProblem(tag) ?? (value.length >= MAX_TAGS && !value.includes(tag) ? `Use at most ${MAX_TAGS} tags.` : null)
    if (why) { setProblem(why.replace(/^Error: /, '')); return }
    if (!value.includes(tag)) onChange([...value, tag].toSorted())
    setText('')
    setProblem(null)
  }
  const remove = (tag: string) => onChange(value.filter((t) => t !== tag))
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing) return
    if (event.key === 'Enter' || event.key === ',') {
      // An Enter in the field never submits the form around it.
      event.preventDefault()
      add()
    } else if (event.key === 'Backspace' && !text && value.length > 0) {
      remove(value.at(-1)!)
    }
  }

  const shown = problem ?? error
  const described = [hint && `${id}-hint`, shown && `${id}-error`].filter(Boolean).join(' ') || undefined
  return (
    <div className="mform-field mform-wide tags-field">
      <label htmlFor={id}>{label}</label>
      {value.length > 0 && (
        <ul className="tags-list" aria-label={`${label}, chosen`}>
          {value.map((tag) => (
            <li key={tag} className="tags-tag">
              <span>{tag}</span>
              <button type="button" className="tags-x" aria-label={`Remove tag ${tag}`} onClick={() => remove(tag)}><CloseIcon /></button>
            </li>
          ))}
        </ul>
      )}
      <input id={id} value={text} placeholder="Add a tag" enterKeyHint="enter" autoCapitalize="none" autoCorrect="off" spellCheck={false}
        aria-describedby={described} aria-invalid={shown ? true : undefined}
        onChange={(e) => { setText(e.currentTarget.value); setProblem(null) }} onKeyDown={onKeyDown} onBlur={add} />
      {hint && <span id={`${id}-hint`} className="mform-hint">{hint}</span>}
      {shown && <span id={`${id}-error`} className="mform-error" role="alert">{shown}</span>}
    </div>
  )
}
