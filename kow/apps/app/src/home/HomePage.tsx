import { useEffect, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import { useNavigate } from 'react-router'
import {
  AccountMenu, Backdrop, CategoriesIcon, ChevronIcon, GlobeIcon, HeroActions, HeroButton, HeroIconButton, Hero, HomeIcon, InfoIcon, KowMark, LibrariesIcon, LibraryIcon, MoreIcon, PlayIcon, SearchIcon, SettingsIcon, ShortcutsIcon,
  UsersIcon, clearRecentSearches, getConfig, mockMessage, placeOn, posterSrc, recentSearches, rememberSearch, searchHitPath,
  useAuth, useMagnifier, useToast, type SearchHit,
} from '@kow/shared'
import { ChromeProvider, useChrome, type Chrome } from './chrome'
import { useHeroIntent } from './heroIntent'
import { useCatalogSearch } from './useCatalogSearch'
import { useHomeRows, usePinnedShortcuts } from './useHomeRows'
import { Popover } from './Popover'
import {
  MAX_PINNED_SHORTCUTS, MAX_ROW, art, byId, collections, continueWatching, libraries, titles, watching,
  type Title,
} from './mock'
import { readSize, type CardSize } from '../cardSize'
import { openTitle, returnName } from '../title/transition'
import { useLoadingId, usePlay } from '../player/context'
import './HomePage.css'


const sub = (t: Title) => `${t.year} · ${t.meta}`

type Preview = ReturnType<typeof useHeroIntent<Title>>

/** What playing a title plays: a movie itself, a series at the episode it is on (or its first). Ids are the
    Home mock's (`t1`, `t1-s2-e4`) until moss provides titles. */
function usePlayTitle() {
  const start = usePlay()
  const loadingId = useLoadingId()
  const idOf = (t: Title) => {
    const at = /S(\d+) E(\d+)/.exec(t.resume?.label ?? '')
    return t.kind === 'movie' ? t.id : `${t.id}-s${at?.[1] ?? 1}-e${at?.[2] ?? 1}`
  }
  const play = (t: Title) => start({ id: idOf(t), title: t.title, sub: t.resume?.label || undefined })
  return { play, loading: (t: Title) => loadingId === idOf(t) }
}

/** `reveal`: open a series' title page at the current episode instead of its top. Only the Continue watching shelf
    sets it, and only for series: a movie has nothing to reveal, so it always opens at the top of its page. */
function Card({ t, wide, preview, reveal, shelf }: { t: Title; wide?: boolean; preview?: Preview; reveal?: boolean; shelf: string }) {
  const navigate = useNavigate()
  const { play: playTitle, loading } = usePlayTitle()
  const to = `/title/${t.id}${reveal && t.resume && t.kind === 'series' ? '?resume' : ''}`
  const picture = useRef<HTMLSpanElement>(null)
  const name = returnName(shelf, t.id)
  const poster = posterSrc(t.poster, getConfig().apiBase)
  const style = { background: poster ? undefined : art(t, wide), backgroundImage: poster ? `url("${poster}")` : undefined, backgroundSize: 'cover', viewTransitionName: name }
  // Back from this title: bring the card on screen before the browser takes its "after" snapshot, so the hero lands on it.
  useLayoutEffect(() => { if (name) picture.current?.scrollIntoView?.({ block: 'center', inline: 'center', behavior: 'instant' }) }, [name])
  return (
    <div className={`hm-card${wide ? ' hm-card--wide' : ''}${t.offline ? ' is-offline' : ''}`} onPointerEnter={preview && ((e) => preview.enter(t, e))} onPointerLeave={preview?.leave} onFocus={preview && (() => preview.now(t))}>
      <button type="button" className="hm-open" onClick={(e) => openTitle(navigate, e.currentTarget, to, { shelf, id: t.id })}>
        <span ref={picture} className="hm-art" data-material="tile" style={style}>
          {t.offline && <span className="hm-badge">Offline</span>}
          <b>{t.title}</b>
          {t.resume && <i className="hm-bar-progress"><i style={{ width: `${t.resume.pos * 100}%` }} /></i>}
        </span>
        <span className="hm-cap">
          <span className="hm-t">{t.title}</span>
          <span className="hm-d">{t.resume ? `${t.resume.label ? `${t.resume.label} · ` : ''}${t.resume.left}` : sub(t)}</span>
        </span>
      </button>
      {/* Over the picture, not inside the open button: only the disc plays; the rest of the card opens the title. */}
      {!t.offline && t.playable !== false && (t.kind === 'movie' || !t.poster) && <span className="hm-disc-box"><button type="button" className="hm-disc" data-material="control" aria-label={`Play ${t.title}`} aria-busy={loading(t) || undefined} onClick={() => { if (!loading(t)) playTitle(t) }}>
          <PlayIcon />
          {loading(t) && <svg className="hm-ring" viewBox="0 0 48 48" aria-hidden="true"><circle className="hm-ring-track" cx="24" cy="24" r="23" pathLength="100" /><circle className="hm-ring-arc" cx="24" cy="24" r="23" pathLength="100" /></svg>}
        </button></span>}
    </div>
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

function Shelf({ name, items, all, wide, preview, reveal }: { name: string; items: Title[]; all?: boolean; wide?: boolean; preview?: Preview; reveal?: boolean }) {
  return (
    <section className="hm-shelf">
      <h2>{name}</h2>
      <div className="hm-row">
        {items.slice(0, MAX_ROW).map((t) => <Card key={t.id} t={t} wide={wide} preview={preview} reveal={reveal} shelf={name} />)}
        {all && <BrowseAll name={name} />}
      </div>
    </section>
  )
}

function Billboard({ t, sectionRef }: { t: Title; sectionRef: RefObject<HTMLElement | null> }) {
  const toast = useToast()
  const navigate = useNavigate()
  const { play: playTitle } = usePlayTitle()
  const r = t.resume!
  return (
    <Hero sectionRef={sectionRef} label={`Resume ${t.title}`} art={art(t, true)} hue={t.hue}>
      <p className="hero-eyebrow">Continue watching</p>
      <h1>{t.title}</h1>
      <p className="hero-meta">{r.label} · {t.year} · {t.genres.join(', ')}</p>
      <p className="hm-left"><i className="hm-bar-progress"><i style={{ width: `${r.pos * 100}%` }} /></i>{r.left}</p>
      <HeroActions>
        <HeroButton primary onClick={() => playTitle(t)}><PlayIcon />Resume {r.label}</HeroButton>
        <HeroButton onClick={() => navigate(`/title/${t.id}`)}><InfoIcon />Details</HeroButton>
        <HeroIconButton label="More actions" onClick={() => toast(mockMessage('More actions'))}><MoreIcon /></HeroIconButton>
      </HeroActions>
      <p className="hm-presence"><i className="hm-live" />{watching.who} is watching {watching.episode} <button type="button" onClick={() => toast(mockMessage('Join'))}>Join</button></p>
    </Hero>
  )
}

const CHIPS = ['All', 'Titles', 'Libraries', 'My requests', 'Settings'] as const
const SETTINGS = ['Shortcuts and pins', 'Card size', 'Subtitles', 'Playback quality']

/** One moss search hit: artwork, title, the second line moss composed, and the matched words of a field other
    than the title. */
function SearchResult({ hit, onOpen }: { hit: SearchHit; onOpen: () => void }) {
  const poster = posterSrc(hit.poster_url, getConfig().apiBase)
  return (
    <button type="button" className="hm-hit" onClick={onOpen}>
      {poster
        ? <span className="hm-mini hm-mini--poster" style={{ backgroundImage: `url("${poster}")` }} />
        : <span className="hm-mini hm-mini--glyph"><LibraryIcon /></span>}
      <span className="hm-ht">
        <b>{hit.title}</b>
        <span>{hit.subtitle}</span>
        {hit.snippet && <span className="hm-snip">{hit.snippet.map((seg, i) => (seg.match ? <mark key={i}>{seg.text}</mark> : seg.text))}</span>}
      </span>
    </button>
  )
}

function Finder({ close }: { close: () => void }) {
  const { Pane } = useChrome()
  const [q, setQ] = useState('')
  const field = useRef<HTMLInputElement>(null)
  useEffect(() => { field.current?.focus() }, [])
  const [chip, setChip] = useState<(typeof CHIPS)[number]>('All')
  const needle = q.trim().toLowerCase()
  const navigate = useNavigate()
  // Titles, libraries and user settings come from moss; the client's own pages are listed here.
  const found = useCatalogSearch(q)
  const pages = SETTINGS.filter((s) => needle && s.toLowerCase().includes(needle))
  const [recents, setRecents] = useState(recentSearches)
  const open = (hit: SearchHit) => {
    rememberSearch(q)
    const path = searchHitPath(hit)
    if (path) navigate(path)
    close()
  }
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
        {!needle && recents.length > 0 && <p className="hm-lab hm-lab--row">Recent searches <button type="button" className="hm-clear" onClick={() => { clearRecentSearches(); setRecents([]) }}>Clear</button></p>}
        {!needle && recents.map((r) => (
          <button key={r} type="button" className="hm-hit hm-hit--recent" onClick={() => setQ(r)}>
            <span className="hm-mini hm-mini--glyph"><SearchIcon /></span>
            <span className="hm-ht"><b>{r}</b></span>
          </button>
        ))}
        {showTitles && needle && <p className="hm-lab" aria-live="polite">Titles <span>{found.failed ? 'unavailable' : found.loading && found.titles.length === 0 ? '…' : found.titles.length}</span></p>}
        {showTitles && found.titles.slice(0, 5).map((h) => <SearchResult key={`${h.kind}:${h.id}`} hit={h} onOpen={() => open(h)} />)}
        {showTitles && needle && (
          <button type="button" className="hm-hit hm-hit--online" onClick={() => { rememberSearch(q); navigate(`/search/online?${new URLSearchParams({ q: q.trim() })}`); close() }}>
            <span className="hm-mini hm-mini--glyph"><GlobeIcon /></span>
            <span className="hm-ht"><b>Search online for “{q.trim()}”</b><span>Not in your libraries · look it up and request it</span></span>
          </button>
        )}
        {(chip === 'All' || chip === 'Libraries') && found.libraries.length > 0 && <p className="hm-lab">Libraries <span>{found.libraries.length}</span></p>}
        {(chip === 'All' || chip === 'Libraries') && found.libraries.slice(0, chip === 'All' ? 2 : 5).map((h) => (
          <button key={h.id} type="button" className="hm-hit" onClick={() => open(h)}><span className="hm-mini hm-mini--glyph"><LibrariesIcon /></span><span className="hm-ht"><b>{h.title}</b><span>{h.subtitle}</span></span></button>
        ))}
        {(chip === 'All' || chip === 'Settings') && (found.settings.length > 0 || pages.length > 0) && <p className="hm-lab">Pages and settings <span>{found.settings.length + pages.length}</span></p>}
        {(chip === 'All' || chip === 'Settings') && found.settings.slice(0, chip === 'All' ? 2 : 4).map((h) => (
          <button key={h.id} type="button" className="hm-hit" onClick={() => open(h)}><span className="hm-mini hm-mini--glyph"><SettingsIcon /></span><span className="hm-ht"><b>{h.title}</b><span>{h.subtitle}</span></span></button>
        ))}
        {(chip === 'All' || chip === 'Settings') && pages.slice(0, chip === 'All' ? 2 : 4).map((s) => (
          <button key={s} type="button" className="hm-hit" onClick={() => { rememberSearch(q); navigate('/preferences'); close() }}><span className="hm-mini hm-mini--glyph"><SettingsIcon /></span><span className="hm-ht"><b>{s}</b><span>Page</span></span></button>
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
  const shortcuts = usePinnedShortcuts()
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
      <NavBtn label="Personal shortcuts" icon={<ShortcutsIcon on={locked} />} aria-pressed={locked} aria-expanded={open} onClick={() => setLocked((v) => !v)} />
      <div className="hm-shortcuts-more" inert={!open}>
        <span className="hm-shortcuts-label">Shortcuts</span>
        {shortcuts.slice(0, MAX_PINNED_SHORTCUTS).map((h) => (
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

export function TopBar() {
  const { Bar, Round } = useChrome()
  const toast = useToast()
  const { state } = useAuth()
  const navigate = useNavigate()
  return (
    <Bar>
      <a className="hm-brand" href="#/" aria-label="KOW home"><KowMark /><span className="wm">KOW</span></a>
      <NavStrip>
        <Popover anchor="ancestor" trigger={({ toggle, open }) => <NavBtn label="Search" icon={<SearchIcon />} aria-haspopup="dialog" aria-expanded={open} onClick={toggle} />}>
          {(close) => <Finder close={close} />}
        </Popover>
        <NavBtn label="Home" icon={<HomeIcon />} aria-current="page" />
        <Popover trigger={({ toggle, open }) => <NavBtn label="Browse libraries" icon={<CategoriesIcon />} aria-haspopup="menu" aria-expanded={open} onClick={toggle} />}>
          {(close) => <BrowseMenu close={close} />}
        </Popover>
        <span className="hm-nav-sep" aria-hidden="true" />
        <ShortcutsGroup />
      </NavStrip>
      <div className="hm-tools">
        <Round label="Watch party" dot onClick={() => toast(mockMessage('Watch party'))}><UsersIcon /></Round>
        <AccountMenu
          onPreferences={() => navigate('/preferences')}
          onKeyboard={() => navigate('/preferences/keyboard')}
          onSettings={state.status === 'signedIn' && state.user.is_admin ? () => navigate('/admin') : undefined}
        />
      </div>
    </Bar>
  )
}

/** The post-sign-in front page, on placeholder data until moss provides it. `chrome` decides how the glass pieces are drawn. */
export function HomePage({ chrome }: { chrome: Chrome }) {
  const [size] = useState<CardSize>(readSize) // set from the user settings page once there is one
  const [featured, setFeatured] = useState(continueWatching[0]!) // the hero follows the continue-watching card last hovered or focused
  const hero = useRef<HTMLElement>(null)
  const preview = useHeroIntent<Title>(hero, setFeatured)
  const rows = useHomeRows()
  return (
    <ChromeProvider value={chrome}>
      <Backdrop />
      <div className="hm" data-size={size} data-skin={chrome.skin}>
        <TopBar />
        <main>
          <Billboard t={featured} sectionRef={hero} />
          <Shelf name="Continue watching" items={continueWatching} wide preview={preview} reveal />
          {rows.map((row) => <Shelf key={row.id} name={row.name} items={row.items} />)}
          {collections.map((c) => <Shelf key={c.id} name={c.name} items={c.items.map((i) => byId[i]!)} all />)}
          {libraries.filter((l) => !l.personal).map((l) => <Shelf key={l.id} name={l.name} items={titles.filter((t) => t.lib === l.id)} all />)}
        </main>
      </div>
    </ChromeProvider>
  )
}
