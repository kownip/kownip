import { useEffect, useRef, useState } from 'react'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { mockMessage, useToast } from '../hooks/useToast'
import { KowMark, MenuIcon, SearchIcon } from './icons'
import { Menu } from './Menu'
import './Header.css'

const MOSS_ADDRESS = 'localhost:8080'

interface HeaderProps {
  navOpen: boolean
  onToggleNav: () => void
}

function isTyping(t: EventTarget | null) {
  const el = t as HTMLElement | null
  if (!el) return false
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable
}

export function Header({ navOpen, onToggleNav }: HeaderProps) {
  const { query, setQuery } = useGlobalSearch()
  const toast = useToast()
  const input = useRef<HTMLInputElement>(null)
  const [searching, setSearching] = useState(false)
  const focusRef = useRef<() => void>(() => {})

  const focusSearch = () => {
    // on a phone the field is shown by `searching`; focus it again once it is displayed
    if (window.matchMedia?.('(max-width: 860px)').matches) setSearching(true)
    input.current?.focus()
    requestAnimationFrame(() => input.current?.focus())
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

  const mock = (action: string) => ({ label: action, onSelect: () => toast(mockMessage(action)) })

  return (
    <header className={`topbar${searching ? ' searching' : ''}`}>
      <button
        className="icon-btn nav-toggle"
        type="button"
        aria-controls="main-nav"
        aria-expanded={navOpen}
        aria-label={navOpen ? 'Collapse navigation' : 'Expand navigation'}
        title={navOpen ? 'Collapse navigation' : 'Expand navigation'}
        onClick={onToggleNav}
      >
        <MenuIcon />
      </button>
      <a className="brand" href="#/" aria-label="KOW home">
        <KowMark />
        <span className="wm">KOW</span>
      </a>
      <div className="hsearch" role="search">
        <label className="hs-field">
          <span className="sr">Search KOW</span>
          <SearchIcon />
          <input
            ref={input}
            type="search"
            placeholder="Search libraries and paths"
            autoComplete="off"
            aria-keyshortcuts="/"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onBlur={() => {
              if (!query) setSearching(false)
            }}
            onKeyDown={(e) => {
              if (e.key === 'Escape') input.current?.blur()
            }}
          />
          <kbd aria-hidden="true">/</kbd>
        </label>
      </div>
      <div className="h-actions">
        <button className="icon-btn search-toggle" type="button" aria-label="Search KOW" onClick={focusSearch}>
          <SearchIcon />
        </button>
        <Menu
          label="Account"
          triggerClassName="avatar"
          triggerLabel="Account menu"
          header={
            <>
              <div className="who">
                <span>Quoc Vu</span>
                <span className="mono">{MOSS_ADDRESS}</span>
              </div>
              <div className="sep" role="separator" />
            </>
          }
          items={[mock('Profile'), mock('Change password'), 'separator', mock('Sign out')]}
        >
          QV
        </Menu>
      </div>
    </header>
  )
}
