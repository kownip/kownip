import { useEffect, useRef, useState, type ReactNode } from 'react'
import { CloseIcon, Keycap, SearchIcon } from '@kow/shared'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { AdminSearchResults } from './AdminSearchResults'
import './Header.css'

function isTyping(t: EventTarget | null) {
  const el = t as HTMLElement | null
  if (!el) return false
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable
}

/** The portal's global search for the shared header: the field in its middle, the phone's search button
    among its actions, and whether the field is open (the header bar is marked while it is). */
export function useHeaderSearch(): { middle: ReactNode; actions: ReactNode; searching: boolean } {
  const { query, setQuery } = useGlobalSearch()
  const input = useRef<HTMLInputElement>(null)
  const toggle = useRef<HTMLButtonElement>(null)
  const [searching, setSearching] = useState(false)
  const focusRef = useRef<() => void>(() => {})

  const focusSearch = () => {
    // on a phone the field is shown by `searching`; focus it again once it is displayed
    if (window.matchMedia?.('(max-width: 860px)').matches) setSearching(true)
    input.current?.focus()
    requestAnimationFrame(() => input.current?.focus())
  }

  /** The phone's X: empty the search, fold the field back into its button and hand focus to it. */
  const closeSearch = () => {
    setQuery('')
    setSearching(false)
    toggle.current?.focus()
  }

  useEffect(() => {
    focusRef.current = focusSearch
  })

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey) return
      if (isTyping(e.target)) return
      e.preventDefault()
      focusRef.current()
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [])


  const middle = (
    <div className="hsearch" role="search">
          <label className="hs-field">
            <span className="sr">Search kownip</span>
            <SearchIcon />
            <input
              ref={input}
              type="search"
              placeholder="Search kownip"
              autoComplete="off"
              aria-keyshortcuts="/"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onBlur={() => {
                if (!query) setSearching(false)
              }}
              onKeyDown={(e) => {
                if (e.key === 'Escape') { e.preventDefault(); input.current?.blur() }
              }}
            />
            <Keycap aria-hidden="true">/</Keycap>
            <button
              type="button"
              className="hs-close"
              aria-label="Close search"
              onClick={(e) => {
                // Inside the label, a click would otherwise hand focus straight back to the field.
                e.preventDefault()
                closeSearch()
              }}
            >
              <CloseIcon />
            </button>
          </label>
          <AdminSearchResults query={query} onOpen={closeSearch} />
        </div>
  )
  const actions = (
    <button ref={toggle} className="icon-btn search-toggle" type="button" aria-label="Search kownip" onClick={focusSearch}>
          <SearchIcon />
        </button>
  )
  return { middle, actions, searching }
}
