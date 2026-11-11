import { useEffect, useRef, useState } from 'react'
import { useLocation } from 'react-router'
import { HelpIcon, Preview, Switch, useAuth } from '@kow/shared'
import { useHelpButton } from './helpButton'
import { KeyList } from './KeyList'
import './KeyboardHelp.css'

/** Where the keyboard help does not belong: the sign-in page, the admin portal (its own shell) and the player. */
const ELSEWHERE = /^\/(login|admin|watch)(\/|$)/

/** Whether a key press is going into a text field, where `?` is just a character. */
function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null
  return !!el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable)
}

/** All the keyboard shortcuts in a preview, opened with `?` or by the round button hovering at the bottom right. A
    switch in the preview's header turns that button off (the `?` key keeps working); the setting is saved on moss. */
export function KeyboardHelp() {
  const { state } = useAuth()
  const { pathname, key } = useLocation()
  const [open, setOpen] = useState(false)
  const help = useHelpButton()
  const here = state.status === 'signedIn' && !ELSEWHERE.test(pathname)

  useEffect(() => {
    if (!here) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '?' || e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented || isTyping(e.target)) return
      e.preventDefault()
      setOpen((o) => !o)
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [here])

  if (!here) return null
  return (
    <>
      {help.ready && help.shown && (
        <button type="button" className="icon-btn kb-help" data-material="menu" aria-label="Keyboard shortcuts" aria-keyshortcuts="?" aria-haspopup="dialog" onClick={() => setOpen(true)}>
          <HelpIcon />
          <span className="tip" aria-hidden="true" data-material="tip">Keyboard shortcuts · ?</span>
        </button>
      )}
      <ShortcutHint key={key} helpShown={help.shown} />
      {open && (
        <Preview
          title="Keyboard shortcuts"
          onClose={() => setOpen(false)}
          actions={<Switch label="Show ? button" checked={help.shown} disabled={!help.ready} onChange={help.set} />}
        >
          {help.failed && <p className="kb-error" role="alert">Could not save that. Try again.</p>}
          <KeyList />
        </Preview>
      )}
    </>
  )
}

/** A hint belongs to one history entry; changing pages cancels its timer and removes its animation. */
function ShortcutHint({ helpShown }: { helpShown: boolean }) {
  const [hint, setHint] = useState<false | 'poster' | 'episode' | 'summary'>(false)
  const [version, setVersion] = useState(0)
  const timer = useRef(0)
  useEffect(() => {
    const onHint = (event: Event) => {
      window.clearTimeout(timer.current)
      const show = (event as CustomEvent<boolean | 'episode' | 'summary'>).detail
      setHint(show ? (show === 'episode' || show === 'summary' ? show : 'poster') : false)
      if (show) {
        setVersion((value) => value + 1)
        timer.current = window.setTimeout(() => setHint(false), 2750)
      }
    }
    document.addEventListener('kow:poster-hint', onHint)
    return () => { window.clearTimeout(timer.current); document.removeEventListener('kow:poster-hint', onHint) }
  }, [])
  if (!hint) return null
  return (
    <div key={version} className={`kb-poster-hint${helpShown ? '' : ' kb-poster-hint--standalone'}`} role="status">
      <span data-material="menu">{hint === 'poster' && <><kbd>Space</kbd> opens the title <b aria-hidden="true">·</b> </>}{(hint === 'episode' || hint === 'summary') && <><kbd>Space</kbd> expands text{hint === 'episode' && <> <b aria-hidden="true">·</b> </>}</>}{hint !== 'summary' && <><kbd>Enter</kbd> plays</>}</span>
      {!helpShown && <i data-material="menu" aria-hidden="true"><HelpIcon /></i>}
    </div>
  )
}
