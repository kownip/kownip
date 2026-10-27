import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import './Menu.css'

export type MenuEntry = 'separator' | { label: string; onSelect: () => void }

interface MenuProps {
  /** Accessible name of the menu panel. */
  label: string
  /** Trigger content. */
  children: ReactNode
  triggerClassName: string
  /** Set when the trigger shows no text of its own. */
  triggerLabel?: string
  items: MenuEntry[]
  /** Non-interactive block above the items (the account name). */
  header?: ReactNode
  /** "start" aligns the panel to the trigger's left edge on a phone. */
  phoneAlign?: 'end' | 'start'
}

type Target = 'first' | 'last' | null

export function Menu({ label, children, triggerClassName, triggerLabel, items, header, phoneAlign = 'end' }: MenuProps) {
  const [open, setOpen] = useState(false)
  const wrap = useRef<HTMLDivElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  const pending = useRef<Target>(null)
  const id = useId()

  const entries = useCallback(
    () => Array.from(panel.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []),
    [],
  )

  const close = useCallback((returnFocus: boolean) => {
    setOpen(false)
    if (returnFocus) trigger.current?.focus()
  }, [])

  const openWith = (target: Target) => {
    pending.current = target
    setOpen(true)
  }

  useEffect(() => {
    if (!open) return
    const list = entries()
    if (pending.current === 'first') list[0]?.focus()
    else if (pending.current === 'last') list[list.length - 1]?.focus()
    pending.current = null
    const onDocClick = (e: MouseEvent) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false)
    }
    document.addEventListener('click', onDocClick)
    return () => document.removeEventListener('click', onDocClick)
  }, [open, entries])

  const onTriggerKeyDown = (e: KeyboardEvent) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      openWith('first')
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      openWith('last')
    }
  }

  const onPanelKeyDown = (e: KeyboardEvent) => {
    const list = entries()
    const i = list.indexOf(document.activeElement as HTMLElement)
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      list[(i + 1) % list.length]?.focus()
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      list[(i - 1 + list.length) % list.length]?.focus()
    } else if (e.key === 'Home') {
      e.preventDefault()
      list[0]?.focus()
    } else if (e.key === 'End') {
      e.preventDefault()
      list[list.length - 1]?.focus()
    } else if (e.key === 'Escape') {
      e.preventDefault()
      e.stopPropagation()
      close(true)
    } else if (e.key === 'Tab') {
      close(false)
    }
  }

  const onTriggerEscape = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && open) {
      e.preventDefault()
      close(true)
    }
  }

  return (
    <div className="menu-wrap" ref={wrap}>
      <button
        ref={trigger}
        className={triggerClassName}
        type="button"
        aria-label={triggerLabel}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        onClick={() => (open ? close(true) : openWith(null))}
        onKeyDown={(e) => {
          onTriggerKeyDown(e)
          onTriggerEscape(e)
        }}
      >
        {children}
      </button>
      {open && (
        // The menu role carries the keyboard handling for its items.
        // eslint-disable-next-line jsx-a11y/interactive-supports-focus
        <div
          ref={panel}
          id={id}
          className={`menu menu-phone-${phoneAlign}`}
          role="menu"
          aria-label={label}
          onKeyDown={onPanelKeyDown}
        >
          {header}
          {items.map((entry, n) =>
            entry === 'separator' ? (
              <div key={`sep${n}`} className="sep" role="separator" />
            ) : (
              <button
                key={entry.label}
                type="button"
                role="menuitem"
                onClick={() => {
                  close(true)
                  entry.onSelect()
                }}
              >
                {entry.label}
              </button>
            ),
          )}
        </div>
      )}
    </div>
  )
}
