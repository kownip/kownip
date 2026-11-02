import { useEffect, useMemo, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import {
  Backdrop, CategoriesIcon, ChevronIcon, GlobeIcon, HomeIcon, InfoIcon, KowMark, LibrariesIcon, LibraryIcon, MoreIcon, PlayIcon, SearchIcon, SettingsIcon,
  UserIcon, UsersIcon, mockMessage, placeOn, useAuth, useMagnifier, useToast,
} from '@kow/shared'
import { ChromeProvider, useChrome, type Chrome } from './chrome'
import { useHeroIntent } from './heroIntent'
import { Popover } from './Popover'
import {
  MAX_PINNED_SHORTCUTS, MAX_ROW, art, byId, collections, continueWatching, shortcuts, libraries, recent, titles, watching,
  type Title,
} from './mock'
import './HomePage.css'

type CardSize = 'compact' | 'medium' | 'large'
const SIZES: CardSize[] = ['compact', 'medium', 'large']
const SIZE_KEY = 'kow-card-size'
const readSize = (): CardSize => {
  const v = typeof localStorage === 'undefined' ? null : localStorage.getItem(SIZE_KEY)
  return v === 'compact' || v === 'large' ? v : 'medium'
}

interface Prefs { size: CardSize; setSize: (s: CardSize) => void }

const sub = (t: Title) => `${t.year} · ${t.meta}`

type Preview = ReturnType<typeof useHeroIntent<Title>>

function Card({ t, wide, preview }: { t: Title; wide?: boolean; preview?: Preview }) {
  const toast = useToast()
  const style = { background: art(t, wide) }
  return (
    <button type="button" className={`hm-card${wide ? ' hm-card--wide' : ''}${t.offline ? ' is-offline' : ''}`} onClick={() => toast(mockMessage(`Open ${t.title}`))} onPointerEnter={preview && ((e) => preview.enter(t, e))} onPointerLeave={preview?.leave} onFocus={preview && (() => preview.now(t))}>
      <span className="hm-art" data-material="tile" style={style}>
        {t.offline && <span className="hm-badge">Offline</span>}
        <b>{t.title}</b>
        {t.resume && <i className="hm-bar-progress"><i style={{ width: `${t.resume.pos * 100}%` }} /></i>}
      </span>
      <span className="hm-cap">
        <span className="hm-t">{t.title}</span>
        <span className="hm-d">{t.resume ? `${t.resume.label ? `${t.resume.label} · ` : ''}${t.resume.left}` : sub(t)}</span>
      </span>
    </button>
  )
}

function BrowseAll({ name }: { name: string }) {
  const toast = useToast()
  return (
    <button type="button" className="hm-card hm-card--all" onClick={() => toast(mockMessage(`Browse all from ${name}`))}>
      <span className="hm-art"><ChevronIcon /><b>Browse all<br />from {name}</b></span>
      <span className="hm-cap"><span className="hm-t">&nbsp;</span><span className="hm-d">&nbsp;</span></span>
    </button>
  )
}

function Shelf({ name, items, all, wide, preview }: { name: string; items: Title[]; all?: boolean; wide?: boolean; preview?: Preview }) {
  return (
    <section className="hm-shelf">
      <h2>{name}</h2>
      <div className="hm-row">
        {items.slice(0, MAX_ROW).map((t) => <Card key={t.id} t={t} wide={wide} preview={preview} />)}
        {all && <BrowseAll name={name} />}
      </div>
    </section>
  )
}

function Billboard({ t, sectionRef }: { t: Title; sectionRef: RefObject<HTMLElement | null> }) {
  const { Action, Round } = useChrome()
  const toast = useToast()
  const r = t.resume!
  const copy = useRef<HTMLDivElement>(null)
  const [foot, setFoot] = useState(300) // the text block's height: the blur starts where the text does
  useEffect(() => {
    const el = copy.current
    if (!el) return
    setFoot(el.offsetHeight)
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(() => setFoot(el.offsetHeight))
    watch?.observe(el)
    return () => watch?.disconnect()
  }, [])
  return (
    <section ref={sectionRef} className="hm-hero" data-material="tile" style={{ '--foot': `${foot}px` } as CSSProperties} aria-label={`Resume ${t.title}`}>
      <div key={t.id} className="hm-hero-fill" style={{ '--hh': t.hue } as CSSProperties}>
        <div className="hm-hero-art" style={{ background: art(t, true) }} />
        <div className="hm-hero-art hm-hero-blur" style={{ background: art(t, true) }} />
        <div className="hm-hero-scrim" />
      </div>
      <div ref={copy} className="hm-hero-copy">
        <p className="hm-eyebrow">Continue watching</p>
        <h1>{t.title}</h1>
        <p className="hm-meta">{r.label} · {t.year} · {t.genres.join(', ')}</p>
        <p className="hm-left"><i className="hm-bar-progress"><i style={{ width: `${r.pos * 100}%` }} /></i>{r.left}</p>
        <div className="hm-actions">
          <Action primary onClick={() => toast(mockMessage(`Resume ${r.label}`))}><PlayIcon />Resume {r.label}</Action>
          <Action onClick={() => toast(mockMessage('Details'))}><InfoIcon />Details</Action>
          <Round label="More actions" onClick={() => toast(mockMessage('More actions'))}><MoreIcon /></Round>
        </div>
        <p className="hm-presence"><i className="hm-live" />{watching.who} is watching {watching.episode} <button type="button" onClick={() => toast(mockMessage('Join'))}>Join</button></p>
      </div>
    </section>
  )
}

const CHIPS = ['All', 'Titles', 'Libraries', 'My requests', 'Settings'] as const
const SETTINGS = ['Shortcuts and pins', 'Card size', 'Subtitles', 'Playback quality']

function Finder({ close }: { close: () => void }) {
  const { Pane } = useChrome()
  const toast = useToast()
  const [q, setQ] = useState('')
  const field = useRef<HTMLInputElement>(null)
  useEffect(() => { field.current?.focus() }, [])
  const [chip, setChip] = useState<(typeof CHIPS)[number]>('All')
  const needle = q.trim().toLowerCase()
  const hits = useMemo(
    () => (needle ? titles.filter((t) => t.title.toLowerCase().includes(needle) || t.genres.some((g) => g.toLowerCase().includes(needle))) : recent.slice(0, 4)),
    [needle],
  )
  const libs = libraries.filter((l) => !needle || l.name.toLowerCase().includes(needle))
  const sets = SETTINGS.filter((s) => !needle || s.toLowerCase().includes(needle))
  const exact = hits.some((t) => t.title.toLowerCase() === needle)
  const showTitles = chip === 'All' || chip === 'Titles'
  // The wheel scrolls the results and stops at their ends, so it never carries on to scroll the page behind.
  const panel = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = panel.current
    if (!el) return
    const trap = (e: WheelEvent) => {
      const list = el.querySelector<HTMLElement>('.hm-results')
      const room = list ? list.scrollHeight - list.clientHeight : 0
      const atTop = !list || list.scrollTop <= 0
      const atEnd = !list || list.scrollTop >= room - 1
      if ((e.deltaY < 0 && atTop) || (e.deltaY > 0 && atEnd)) e.preventDefault()
    }
    el.addEventListener('wheel', trap, { passive: false })
    return () => el.removeEventListener('wheel', trap)
  }, [])
  return (
    <Pane label="Search" wide>
     <div ref={panel} className="hm-finder">
      <label className="hm-field"><SearchIcon /><input ref={field} type="search" placeholder="Search titles, libraries, settings" aria-label="Search" value={q} onChange={(e) => setQ(e.target.value)} /></label>
      <div className="hm-chips" role="group" aria-label="Filter results">
        {CHIPS.map((c) => <button key={c} type="button" aria-pressed={chip === c} onClick={() => setChip(c)}>{c}</button>)}
      </div>
      <div className="hm-results">
        {showTitles && <p className="hm-lab">Titles <span>{hits.length}</span></p>}
        {showTitles && hits.slice(0, 5).map((t) => (
          <button key={t.id} type="button" className="hm-hit" onClick={() => { toast(mockMessage(`Open ${t.title}`)); close() }}>
            <span className="hm-mini" style={{ background: art(t) }} />
            <span className="hm-ht"><b>{t.title}</b><span>{t.year} · {t.kind === 'movie' ? 'Movie' : 'TV'}</span><span className={t.offline ? 'hm-state is-off' : 'hm-state'}><i />{t.offline ? 'Offline' : 'In library'} · attic</span></span>
          </button>
        ))}
        {showTitles && needle && !exact && (
          <button type="button" className="hm-hit hm-hit--online" onClick={() => { toast(mockMessage(`Search online for “${q.trim()}”`)); close() }}>
            <span className="hm-mini hm-mini--glyph"><GlobeIcon /></span>
            <span className="hm-ht"><b>Search online for “{q.trim()}”</b><span>Not in your libraries · look it up and request it</span></span>
          </button>
        )}
        {(chip === 'All' || chip === 'Libraries') && libs.length > 0 && <p className="hm-lab">Libraries <span>{libs.length}</span></p>}
        {(chip === 'All' || chip === 'Libraries') && libs.slice(0, chip === 'All' ? 2 : 5).map((l) => (
          <div key={l.id} className="hm-hit hm-hit--static"><span className="hm-mini hm-mini--glyph"><LibrariesIcon /></span><span className="hm-ht"><b>{l.name}</b><span>{titles.filter((t) => t.lib === l.id).length} titles · {l.cluster}</span></span></div>
        ))}
        {(chip === 'All' || chip === 'Settings') && sets.length > 0 && <p className="hm-lab">Settings <span>{sets.length}</span></p>}
        {(chip === 'All' || chip === 'Settings') && sets.slice(0, chip === 'All' ? 2 : 4).map((s) => (
          <div key={s} className="hm-hit hm-hit--static"><span className="hm-mini hm-mini--glyph"><SettingsIcon /></span><span className="hm-ht"><b>{s}</b><span>Settings</span></span></div>
        ))}
        {chip === 'My requests' && <p className="hm-lab">No requests in this mock</p>}
      </div>
     </div>
    </Pane>
  )
}

function BrowseMenu({ close }: { close: () => void }) {
  const { Pane } = useChrome()
  const [all, setAll] = useState(false)
  const toast = useToast()
  const [pins, setPins] = useState(() => new Set(libraries.filter((l) => l.pinned).map((l) => l.id)))
  const shown = all ? libraries : libraries.filter((l) => pins.has(l.id))
  const toggle = (id: string) => setPins((p) => { const n = new Set(p); if (!n.delete(id)) n.add(id); return n })
  return (
    <Pane label="Browse libraries">
      <h2 className="hm-pane-title">Browse libraries</h2>
      <ul className="hm-list">
        {shown.map((l) => (
          <li key={l.id}>
            <button type="button" className="hm-item" onClick={() => { toast(mockMessage(`Open ${l.name}`)); close() }}>
              <LibrariesIcon /><span>{l.name}{l.personal ? ' · personal' : ''}</span>
            </button>
            {all && <button type="button" className="hm-pin" aria-pressed={pins.has(l.id)} aria-label={`Pin ${l.name}`} onClick={() => toggle(l.id)}>{pins.has(l.id) ? 'Pinned' : 'Pin'}</button>}
          </li>
        ))}
      </ul>
      <button type="button" className="hm-more" onClick={() => setAll((a) => !a)}>{all ? 'Show pinned only' : `Show all (${libraries.length})`}</button>
    </Pane>
  )
}

function AccountMenu({ size, setSize, close }: Prefs & { close: () => void }) {
  const { Pane } = useChrome()
  const toast = useToast()
  const { state, signOut } = useAuth()
  const go = (what: string) => { toast(mockMessage(what)); close() }
  const user = state.status === 'signedIn' ? state.user : null
  return (
    <Pane label="Account">
      {user && <p className="hm-who">{user.display_name || user.username}</p>}
      <ul className="hm-list">
        <li><button type="button" className="hm-item" onClick={() => go('Preferences')}><UserIcon /><span>Preferences</span></button></li>
        <li><button type="button" className="hm-item" onClick={() => go('Shortcuts and pins')}><LibrariesIcon /><span>Shortcuts and pins</span></button></li>
      </ul>
      <div className="hm-sizeset">
        <span>Card size</span>
        <div className="hm-opts" role="group" aria-label="Card size">
          {SIZES.map((s) => <button key={s} type="button" aria-pressed={size === s} onClick={() => setSize(s)}>{s[0]!.toUpperCase() + s.slice(1)}</button>)}
        </div>
      </div>
      <ul className="hm-list">
        {user?.is_admin && <li><a className="hm-item" href="../admin/">Admin</a></li>}
        <li><button type="button" className="hm-item" onClick={() => void signOut()}><span>Sign out</span></button></li>
      </ul>
    </Pane>
  )
}

/** The main navigation: items sit straight on the bar with no box of their own. One glass capsule rests under
    the current page (or the open menu's item) and slides to it; dragging along the strip with a mouse turns it
    into a lens that magnifies the item under it, and letting go picks that item (see useMagnifier). */
function NavStrip({ children }: { children: ReactNode }) {
  const bar = useRef<HTMLDivElement>(null)
  const place = useRef<() => void>(() => undefined)
  const resting = (b: HTMLElement) =>
    b.querySelector<HTMLElement>('.hm-nav-btn[aria-expanded="true"]:not(.hm-shortcuts *)') ?? b.querySelector<HTMLElement>('[aria-current="page"]') ?? undefined
  const items = (b: HTMLElement) => Array.from(b.querySelectorAll<HTMLElement>('.hm-nav-btn:not(.hm-shortcuts *)')) // the shortcuts are their own section: the capsule and lens never go there
  const magnifier = useMagnifier(bar, {
    items,
    prefix: 'pill',
    stretchMax: 0.1,
    current: resting,
    gesture: (event) => (event.pointerType === 'touch' || (event.target as Element).closest('.hm-shortcuts') ? null : { vertical: false, slop: 4 }),
    onPick: (item) => (item === resting(bar.current!) ? place.current() : item.click()),
    onCancel: () => place.current(),
  })
  useLayoutEffect(() => {
    const el = bar.current
    if (!el) return
    const settle = () => {
      const at = resting(el)
      if (at) placeOn(el, 'pill', at)
      el.style.setProperty('--pill-on', at ? '1' : '0')
      requestAnimationFrame(() => el.setAttribute('data-ready', ''))
    }
    place.current = settle
    settle()
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(settle)
    watch?.observe(el)
    const opened = new MutationObserver(settle) // a menu opening or closing moves the capsule
    opened.observe(el, { attributes: true, attributeFilter: ['aria-expanded'], subtree: true })
    return () => { watch?.disconnect(); opened.disconnect() }
  }, [])
  const onKeyDown = (event: KeyboardEvent) => {
    const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0
    if (!step || !bar.current) return
    const all = items(bar.current)
    const at = all.indexOf(document.activeElement as HTMLElement)
    if (at < 0) return
    event.preventDefault()
    all[(at + step + all.length) % all.length]?.focus()
  }
  return (
    <nav className="hm-nav-wrap" aria-label="Main">
      <div ref={bar} className="hm-nav" role="toolbar" aria-label="Main" onKeyDown={onKeyDown} {...magnifier}>
      <span className="hm-nav-pill" aria-hidden="true" />
      {children}
      </div>
    </nav>
  )
}

/** The Personal shortcuts icon. Hovering it unrolls the pinned shortcuts to its right, over the bar's free space, so the
    icons beside it stay where they are. Clicking it locks the row open (the icon's bottom right square fills in); click again to unlock. */
function ShortcutsGroup() {
  const toast = useToast()
  const [hover, setHover] = useState(false)
  const [locked, setLocked] = useState(false)
  const open = hover || locked
  const timer = useRef(0)
  useEffect(() => () => window.clearTimeout(timer.current), [])
  useEffect(() => {
    if (!open) return
    const esc = (e: globalThis.KeyboardEvent) => { if (e.key === 'Escape') { setHover(false); setLocked(false) } }
    document.addEventListener('keydown', esc)
    return () => document.removeEventListener('keydown', esc)
  }, [open])
  const enter = (e: React.PointerEvent) => { if (e.pointerType === 'mouse') { window.clearTimeout(timer.current); setHover(true) } }
  const leave = (e: React.PointerEvent) => {
    if (e.pointerType !== 'mouse') return
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => setHover(false), 250) // a little slack for a pointer that strays off the row
  }
  return (
    <div
      className="hm-shortcuts"
      data-open={open || undefined}
      onPointerEnter={enter}
      onPointerLeave={leave}
    >
      <NavBtn label="Personal shortcuts" icon={<CategoriesIcon on={locked} />} aria-pressed={locked} aria-expanded={open} onClick={() => setLocked((v) => !v)} />
      <div className="hm-shortcuts-more" inert={!open}>
        <span className="hm-shortcuts-label">Shortcuts</span>
        {shortcuts.filter((h) => h.pinned).slice(0, MAX_PINNED_SHORTCUTS).map((h) => (
          <NavBtn key={h.id} label={h.name} onClick={() => { toast(mockMessage(`Open shortcut ${h.name}`)); setHover(false); setLocked(false) }} />
        ))}
      </div>
    </div>
  )
}

/** One item of the main navigation. Icon-only ones say their name in a tooltip. */
function NavBtn({ label, icon, ...rest }: { label: string; icon?: ReactNode } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button type="button" className="icon-btn hm-nav-btn" aria-label={icon ? label : undefined} {...rest}>
      {icon ?? label}
      {icon && <span className="tip" aria-hidden="true" data-material="tip">{label}</span>}
    </button>
  )
}

function TopBar({ size, setSize }: Prefs) {
  const { Bar, Round } = useChrome()
  const toast = useToast()
  return (
    <Bar>
      <a className="hm-brand" href="#/" aria-label="KOW home"><KowMark /><span className="wm">KOW</span></a>
      <NavStrip>
        <Popover anchor="ancestor" trigger={({ toggle, open }) => <NavBtn label="Search" icon={<SearchIcon />} aria-haspopup="dialog" aria-expanded={open} onClick={toggle} />}>
          {(close) => <Finder close={close} />}
        </Popover>
        <NavBtn label="Home" icon={<HomeIcon />} aria-current="page" />
        <Popover trigger={({ toggle, open }) => <NavBtn label="Browse libraries" icon={<LibraryIcon />} aria-haspopup="menu" aria-expanded={open} onClick={toggle} />}>
          {(close) => <BrowseMenu close={close} />}
        </Popover>
        <span className="hm-nav-sep" aria-hidden="true" />
        <ShortcutsGroup />
      </NavStrip>
      <div className="hm-tools">
        <Round label="Watch party" dot onClick={() => toast(mockMessage('Watch party'))}><UsersIcon /></Round>
        <Popover align="end" trigger={({ toggle, open }) => <Round label="Account" expanded={open} onClick={toggle}><UserIcon /></Round>}>
          {(close) => <AccountMenu size={size} setSize={setSize} close={close} />}
        </Popover>
      </div>
    </Bar>
  )
}

/** The post-sign-in front page, on placeholder data until moss provides it. `chrome` decides how the glass pieces are drawn. */
export function HomePage({ chrome }: { chrome: Chrome }) {
  const [size, setSizeState] = useState<CardSize>(readSize)
  const [featured, setFeatured] = useState(continueWatching[0]!) // the hero follows the continue-watching card last hovered or focused
  const hero = useRef<HTMLElement>(null)
  const preview = useHeroIntent<Title>(hero, setFeatured)
  const setSize = (s: CardSize) => { setSizeState(s); localStorage.setItem(SIZE_KEY, s) } // needs moss: a per-user preference
  return (
    <ChromeProvider value={chrome}>
      <Backdrop />
      <div className="hm" data-size={size} data-skin={chrome.skin}>
        <TopBar size={size} setSize={setSize} />
        <main>
          <Billboard t={featured} sectionRef={hero} />
          <Shelf name="Continue watching" items={continueWatching} wide preview={preview} />
          <Shelf name="Just added" items={recent} />
          {collections.map((c) => <Shelf key={c.id} name={c.name} items={c.items.map((i) => byId[i]!)} all />)}
          {libraries.filter((l) => !l.personal).map((l) => <Shelf key={l.id} name={l.name} items={titles.filter((t) => t.lib === l.id)} all />)}
        </main>
      </div>
    </ChromeProvider>
  )
}
