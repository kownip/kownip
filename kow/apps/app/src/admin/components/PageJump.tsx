import { useEffect, useRef, useState } from 'react'

/** "Page 3 of 21" as a button: a press turns the number into a field, and Enter (or leaving the field) opens that page. A
    number past the ends opens the first or the last page; Escape keeps the page. `short` is "3 / 21". With one page there
    is nothing to choose, so it is plain text. */
export function PageJump({ page, pages, onPage, short = false }: { page: number; pages: number; onPage: (page: number) => void; short?: boolean }) {
  const [draft, setDraft] = useState<string>()
  const button = useRef<HTMLButtonElement>(null)
  const field = useRef<HTMLInputElement>(null)
  /** The keyboard closed the field, so the focus goes back to the button. */
  const refocus = useRef(false)
  const open = draft !== undefined
  useEffect(() => {
    if (open) field.current?.select()
    else if (refocus.current) {
      refocus.current = false
      button.current?.focus()
    }
  }, [open])

  const text = short ? `${page} / ${pages}` : `Page ${page} of ${pages}`
  if (pages <= 1) return <>{text}</>
  // The button is as wide as the field that takes its place, so the arrows beside it do not move.
  const digits = String(pages).length
  const room = { minWidth: short ? `calc(${2 * digits}ch + 48px)` : `calc(${2 * digits}ch + 96px)` }
  if (!open) {
    return <button ref={button} type="button" className="page-jump" style={room} title="Go to a page" onClick={() => setDraft(String(page))}>{text}</button>
  }
  const choose = () => {
    const wanted = Number.parseInt(draft, 10)
    setDraft(undefined)
    if (Number.isNaN(wanted)) return
    const next = Math.min(pages, Math.max(1, wanted))
    if (next !== page) onPage(next)
  }
  return (
    <span className="page-jump-edit" style={room}>
      {!short && 'Page '}
      <input
        ref={field}
        type="number"
        inputMode="numeric"
        min={1}
        max={pages}
        aria-label={`Page, 1 to ${pages}`}
        style={{ width: `calc(${digits}ch + 18px)` }}
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={choose}
        onKeyDown={(event) => {
          if (event.key !== 'Enter' && event.key !== 'Escape') return
          // The field takes the key: a form, a dialog or the page does not also act on it.
          event.preventDefault()
          event.stopPropagation()
          refocus.current = true
          if (event.key === 'Enter') choose()
          else setDraft(undefined)
        }}
      />
      {short ? ` / ${pages}` : ` of ${pages}`}
    </span>
  )
}
