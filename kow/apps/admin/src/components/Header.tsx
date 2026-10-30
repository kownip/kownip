import { useEffect, useRef, useState } from 'react'
import { useAuth } from '../api/auth'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { mockMessage, useToast } from '../hooks/useToast'
import { CloseIcon, HomeIcon, KowMark, SearchIcon } from '../icons'
import { Menu } from './Menu'
import { PasswordDrawer } from './PasswordDrawer'
import './Header.css'

const MOSS_ADDRESS = 'localhost:8080'

function isTyping(t: EventTarget | null) {
  const el = t as HTMLElement | null
  if (!el) return false
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable
}

export function Header() {
  const { query, setQuery } = useGlobalSearch()
  const toast = useToast()
  const { state, signOut } = useAuth()
  const user = state.status === 'signedIn' ? state.user : null
  const name = user ? user.display_name || user.username : 'Account'
  const initials = user ? name.split(/\s+/).map((w) => w[0]).slice(0, 2).join('').toUpperCase() : '?'
  const input = useRef<HTMLInputElement>(null)
  const toggle = useRef<HTMLButtonElement>(null)
  const [searching, setSearching] = useState(false)
  const [changingPassword, setChangingPassword] = useState(false)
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

  const mock = (action: string) => ({ label: action, onSelect: () => toast(mockMessage(action)) })

  return (
    <header className={`topbar${searching ? ' searching' : ''}`} data-material="bar">
      {/* The nip-client is not built yet, so home is the dashboard for now. */}
      <a className="icon-btn home-btn" href="#/dashboard" aria-label="Home">
        <HomeIcon />
      </a>
      <a className="brand" href="#/dashboard" aria-label="KOW home">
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
      </div>
      <div className="h-actions">
        <button ref={toggle} className="icon-btn search-toggle" type="button" aria-label="Search KOW" onClick={focusSearch}>
          <SearchIcon />
        </button>
        <Menu
          label="Account"
          triggerClassName="avatar"
          triggerLabel="Account menu"
          header={
            <>
              <div className="who">
                <span>{name}</span>
                <span className="mono">{MOSS_ADDRESS}</span>
              </div>
              <div className="sep" role="separator" />
            </>
          }
          items={[mock('Profile'), { label: 'Change password', onSelect: () => setChangingPassword(true) }, 'separator', { label: 'Sign out', onSelect: () => void signOut() }]}
        >
          {initials}
        </Menu>
      </div>
      {changingPassword && (
        <PasswordDrawer
          onClose={() => setChangingPassword(false)}
          onChanged={(message) => { setChangingPassword(false); toast(message) }}
        />
      )}
    </header>
  )
}
