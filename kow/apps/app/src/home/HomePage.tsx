import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { useQueryClient } from '@tanstack/react-query'
import {
  AccountMenu, Backdrop, CategoriesIcon, ChevronIcon, GlobeIcon, HomeIcon, KowMark, LibrariesIcon, LibraryIcon, PlayIcon, SearchIcon, SettingsIcon, ShortcutsIcon,
  UsersIcon, clearRecentSearches, getConfig, isKeyboardInput, mockMessage, placeOn, posterSrc, recentSearches, rememberSearch, searchHitPath,
  useAuth, useMagnifier, useToast, type SearchHit,
} from '@kow/shared'
import { ChromeProvider, useChrome, type Chrome } from './chrome'
import { Carousel } from './Carousel'
import { usePlayTitle } from './usePlayTitle'
import { useCatalogSearch } from './useCatalogSearch'
import { useCollectionRows, useContinueWatching, useHomeRows, useLibraries, useLibraryRows, usePinnedShortcuts, type HomeRow } from './useHomeRows'
import { Popover } from './Popover'
import { FINDER_SCALE, LARGE_LIST, fitSpot, getSpot, keptResults, resetSpot, setSpot, getLarge, toggleLarge, useLarge, useSpot, type Spot } from './finderSpot'
import { MAX_PINNED_SHORTCUTS, MAX_ROW, art, type Title } from './mock'
import { readSize, type CardSize } from '../cardSize'
import { openTitle, restoreCardFocus, returnName } from '../title/transition'
import { prefetchTitle } from '../title/prefetch'
import { useHomeScopes } from './homeScopes'
import './HomePage.css'


const sub = (t: Title) => `${t.year} · ${t.meta}`

/** `reveal`: open a series' title page at the current episode instead of its top. Only the Continue watching shelf
    sets it, and only for series: a movie has nothing to reveal, so it always opens at the top of its page. */
function Card({ t, wide, reveal, shelf, fade }: { t: Title; wide?: boolean; reveal?: boolean; shelf: string; fade?: boolean }) {
  const navigate = useNavigate()
  const client = useQueryClient()
  const { play: playTitle, loading } = usePlayTitle()
  const to = `/title/${t.id}${reveal && t.resume && t.kind === 'series' ? '?resume' : ''}`
  const picture = useRef<HTMLSpanElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  const name = returnName(shelf, t.id)
  const poster = posterSrc(t.poster, getConfig().apiBase)
  const style = { background: poster ? undefined : art(t, wide), backgroundImage: poster ? `url("${poster}")` : undefined, backgroundSize: 'cover', viewTransitionName: name }
  // Back from this title: bring the card on screen before the browser takes its "after" snapshot, so the hero lands on it.
  useLayoutEffect(() => {
    if (name) picture.current?.scrollIntoView?.({ block: 'center', inline: 'center', behavior: 'instant' })
    if (restoreCardFocus(shelf, t.id)) {
      button.current?.focus({ preventScroll: true })
      if (!name) button.current?.scrollIntoView?.({ block: 'center', inline: 'nearest', behavior: 'smooth' })
    }
  }, [name, shelf, t.id])
  return (
    <div className={`hm-card${wide ? ' hm-card--wide' : ''}${t.offline ? ' is-offline' : ''}`}>
      <button ref={button} type="button" className="hm-open" onKeyDown={(e) => { if (e.key === 'Enter' && !t.offline && t.playable !== false) { e.preventDefault(); void playTitle(t, { shelf, id: t.id }) } }} onClick={(e) => openTitle(navigate, e.currentTarget, to, { shelf, id: t.id }, prefetchTitle(client, t.id), fade ? 'fade' : 'morph')}>
        <span ref={picture} className="hm-art" data-material="tile" style={style}>
          {t.offline && <span className="hm-badge">Offline</span>}
          {!poster && <span className="hm-ph"><b>{t.title}</b>{t.year ? <small>{t.year}</small> : null}</span>}
          {t.resume && <i className="hm-bar-progress"><i style={{ width: `${t.resume.pos * 100}%` }} /></i>}
        </span>
        <span className="hm-cap">
          <span className="hm-t">{t.title}</span>
          <span className="hm-d">{t.resume ? `${t.resume.label ? `${t.resume.label} · ` : ''}${t.resume.left}` : sub(t)}</span>
        </span>
      </button>
      {/* Over the picture, not inside the open button: only the disc plays; the rest of the card opens the title. */}
      {!t.offline && t.playable !== false && (t.kind === 'movie' || ((t.resume || !t.poster) && t.playId)) && <span className="hm-disc-box"><button type="button" className="hm-disc" data-material="control" aria-label={`Play ${t.title}`} aria-busy={loading(t) || undefined} onClick={() => { if (!loading(t)) void playTitle(t) }}>
          <PlayIcon />
          {loading(t) && <svg className="hm-ring" viewBox="0 0 48 48" aria-hidden="true"><circle className="hm-ring-track" cx="24" cy="24" r="23" pathLength="100" /><circle className="hm-ring-arc" cx="24" cy="24" r="23" pathLength="100" /></svg>}
        </button></span>}
    </div>
  )
}

function BrowseAll({ name, to }: { name: string; to: string }) {
  const navigate = useNavigate()
  return (
    <button type="button" className="hm-card hm-card--all" onClick={() => navigate(to)}>
      <span className="hm-art"><ChevronIcon /><b>Browse all<br />from {name}</b></span>
      <span className="hm-cap"><span className="hm-t">&nbsp;</span><span className="hm-d">&nbsp;</span></span>
    </button>
  )
}

function Shelf({ name, items, all, wide, reveal, fade }: { name: string; items: Title[]; all?: string; wide?: boolean; reveal?: boolean; fade?: boolean }) {
  return (
    <section className="hm-shelf">
      <h2>{name}</h2>
      <div className="hm-row">
        {items.slice(0, MAX_ROW).map((t) => <Card key={t.id} t={t} wide={wide} reveal={reveal} shelf={name} fade={fade} />)}
        {all && <BrowseAll name={name} to={all} />}
      </div>
    </section>
  )
}

/** Whether a key press is going into a text field, where `/` is just a character. */
function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null
  return !!el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable)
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
  // Arrows move through filters and results. Tab keeps its usual browser order.
  useEffect(() => {
    const el = panel.current
    if (!el) return
    const keys = (e: globalThis.KeyboardEvent) => {
      if (e.altKey || e.ctrlKey || e.metaKey) return
      const at = e.target as HTMLElement
      const hits = [...el.querySelectorAll<HTMLElement>('.hm-hit')]
      const chips = [...el.querySelectorAll<HTMLElement>('.hm-chips button')]
      const go = (to?: HTMLElement | null) => { if (!to) return false; e.preventDefault(); to.focus(); return true }
      if (at === field.current) {
        // Enter picks the first result, the one marked while a query is typed (see `data-pick`).
        if (e.key === 'Enter' && !e.isComposing && field.current?.value.trim() && hits[0]) { e.preventDefault(); hits[0].click(); return }
        if (e.key === 'ArrowDown') go(hits[0])
        return
      }
      const h = hits.indexOf(at)
      if (h >= 0) {
        if (e.key === 'ArrowDown') go(hits[(h + 1) % hits.length])
        else if (e.key === 'ArrowUp') go(hits[h > 0 ? h - 1 : hits.length - 1])
        return
      }
      const c = chips.indexOf(at)
      if (c < 0) return
      if (e.key === 'ArrowRight') go(chips[c + 1])
      else if (e.key === 'ArrowLeft') go(chips[c - 1])
    }
    el.addEventListener('keydown', keys)
    return () => el.removeEventListener('keydown', keys)
  }, [])
  // While a query is typed, the first result is the one Enter picks: it is marked after every render (the results come in
  // and change as you type).
  useEffect(() => {
    const list = panel.current?.querySelector('.hm-results')
    list?.querySelectorAll('.hm-hit[data-pick]').forEach((h) => h.removeAttribute('data-pick'))
    if (needle) list?.querySelector('.hm-hit')?.setAttribute('data-pick', '')
  })
  // The scrollbar of an enlarged panel shows only while the list is scrolling.
  const scrolling = useRef(0)
  useEffect(() => () => window.clearTimeout(scrolling.current), [])
  const scrolled = (e: React.UIEvent<HTMLElement>) => {
    const list = e.currentTarget
    list.dataset.scrolling = ''
    window.clearTimeout(scrolling.current)
    scrolling.current = window.setTimeout(() => { delete list.dataset.scrolling }, 800)
  }
  // The panel can be dragged by its grip (or moved with the arrow keys); the spot is kept in memory (finderSpot).
  const spot = useSpot()
  const large = useLarge()
  const pane = () => panel.current?.closest<HTMLElement>('.hm-pane') ?? null
  const shell = () => panel.current?.closest<HTMLElement>('.hm-pop-panel') ?? null
  // Where the panel stands at the default spot, ignoring its translation: it glides between spots, so where it is drawn
  // lags behind where it is going, and fitting by that would never settle. (The panel is fixed at left: 50%, and its
  // translation is half its width back, plus the spot.)
  const home = () => {
    const box = shell()
    return box ? { left: box.offsetLeft - box.offsetWidth / 2, right: box.offsetLeft + box.offsetWidth / 2, top: box.offsetTop } : { left: 0, right: 0, top: 0 }
  }
  // What the panel is made of besides its results (grip, field, chips, padding): the results get the rest of the window.
  const chrome = (el: HTMLElement) => el.offsetHeight - (el.querySelector<HTMLElement>('.hm-results')?.offsetHeight ?? 0)
  // How far down the results the last of the kept items ends, as drawn (the last one there is, if fewer; 0 if none).
  const shown = (el: HTMLElement) => {
    const list = el.querySelector<HTMLElement>('.hm-results')
    const hits = list?.querySelectorAll<HTMLElement>('.hm-hit')
    const last = hits?.length ? hits[Math.min(getLarge() ? 3 : 4, hits.length) - 1] : undefined
    return list && last ? last.getBoundingClientRect().bottom - list.getBoundingClientRect().top + list.scrollTop : 0
  }
  const keep = (to: Spot, el: HTMLElement) => {
    const edge = parseFloat(getComputedStyle(el).getPropertyValue('--gap')) || 0
    setSpot(fitSpot(home(), { x: 0, y: 0 }, to, { width: document.documentElement.clientWidth, height: window.innerHeight }, edge, chrome(el) + keptResults(getLarge(), shown(el))))
  }
  // Whenever the panel has been placed or resized, or the window shrinks, pull it back inside the window, and shorten
  // its results (which scroll) so the panel never runs past the bottom.
  const fit = useEffectEvent(() => {
    const el = pane()
    if (!el) return
    keep(spot, el)
    const edge = parseFloat(getComputedStyle(el).getPropertyValue('--gap')) || 0
    const room = window.innerHeight - home().top - spot.y - chrome(el) - edge
    el.querySelector<HTMLElement>('.hm-results')?.style.setProperty('--finder-room', `${Math.max(Math.floor(room), 0)}px`)
  })
  useLayoutEffect(() => { fit() }, [spot, large])
  useEffect(() => {
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [])
  // The panel is moved or resized with a glide (see `data-glide` in the CSS), which a drag must not have: it follows the
  // pointer. The attribute is set only for a moment, from here.
  const glide = useRef(0)
  const gliding = (on: boolean) => {
    window.clearTimeout(glide.current)
    const el = shell()
    if (!el) return
    if (on) { el.dataset.glide = ''; glide.current = window.setTimeout(() => gliding(false), 500) }
    else delete el.dataset.glide
  }
  const resize = () => { gliding(true); toggleLarge() }
  const recentre = () => { gliding(true); resetSpot() }
  // The panel grows over a moment; once it has, it may stick out of the window, so it is fitted again.
  const settled = useEffectEvent(() => { gliding(true); fit() })
  useEffect(() => {
    const el = shell()
    const done = (e: TransitionEvent) => { if (e.propertyName === '--finder-s') settled() }
    el?.addEventListener('transitionend', done)
    return () => el?.removeEventListener('transitionend', done)
  }, [])
  const drag = useRef<{ x: number; y: number; from: Spot } | null>(null)
  const grab = (e: React.PointerEvent<HTMLButtonElement>) => {
    const el = pane()
    if (!el || e.button !== 0) return
    gliding(false)
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { x: e.clientX, y: e.clientY, from: getSpot() }
  }
  const carry = (e: React.PointerEvent<HTMLButtonElement>) => {
    const d = drag.current
    const el = pane()
    if (!d || !el) return
    keep({ x: d.from.x + e.clientX - d.x, y: d.from.y + e.clientY - d.y }, el)
  }
  const nudge = (e: React.KeyboardEvent<HTMLButtonElement>) => {
    const el = pane()
    const by = e.shiftKey ? 64 : 16
    const to: [number, number] | undefined = { ArrowLeft: [-by, 0], ArrowRight: [by, 0], ArrowUp: [0, -by], ArrowDown: [0, by] }[e.key] as [number, number] | undefined
    if (e.key === 'Enter') { e.preventDefault(); resize(); return }
    if (e.key === 'Home') { e.preventDefault(); recentre(); return }
    if (!el || !to) return
    e.preventDefault()
    const now = getSpot()
    keep({ x: now.x + to[0], y: now.y + to[1] }, el)
  }
  // A double click enlarges or shrinks; a triple click resets the position. The resize waits a moment for a third click
  // (and is dropped if it comes). If the resize has already happened, the third click takes it back. How long it waits
  // follows the user's own pace: a multiple of the gap between their first two clicks, within limits.
  const pending = useRef(0)
  const lastTap = useRef(0)
  useEffect(() => () => window.clearTimeout(pending.current), [])
  const tap = (e: React.MouseEvent) => {
    const gap = e.timeStamp - lastTap.current
    lastTap.current = e.timeStamp
    if (e.detail === 2) {
      window.clearTimeout(pending.current)
      pending.current = window.setTimeout(() => { pending.current = 0; resize() }, Math.min(Math.max(gap * 2, 120), 320))
    } else if (e.detail === 3) {
      if (pending.current) { window.clearTimeout(pending.current); pending.current = 0 } else toggleLarge()
      recentre()
    }
  }
  return (
    <Pane label="Search" wide>
     <div ref={panel} className="hm-finder" data-large={large || undefined}>
      <button type="button" className="hm-grip" aria-label={`Move search: drag, or use the arrow keys. ${large ? 'Double-click or press Enter to make it smaller' : 'Double-click or press Enter to make it larger'}. Triple-click or press Home to put it back`} onPointerDown={grab} onPointerMove={carry} onPointerUp={() => { drag.current = null }} onPointerCancel={() => { drag.current = null }} onClick={tap} onKeyDown={nudge}>
        <span className="tip" aria-hidden="true" data-material="tip">
          <span className="tip-pointer">Drag to move · double-click to {large ? 'shrink' : 'enlarge'} · triple-click to reset</span>
          <span className="tip-keys">Arrow keys to move (Shift for further) · Enter to {large ? 'shrink' : 'enlarge'} · Home to reset</span>
        </span>
      </button>
      <label className="hm-field"><SearchIcon /><input ref={field} type="search" placeholder="Search titles, libraries, settings" aria-label="Search" aria-keyshortcuts="/" value={q} onChange={(e) => setQ(e.target.value)} />{!q && <kbd aria-hidden="true">/</kbd>}</label>
      <div className="hm-chips" role="group" aria-label="Filter results">
        {CHIPS.map((c) => <button key={c} type="button" aria-pressed={chip === c} onClick={() => setChip(c)}>{c}</button>)}
      </div>
      <div className="hm-results" onScroll={scrolled}>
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

function BrowseMenu({ close, focusOnOpen }: { close: () => void; focusOnOpen: boolean }) {
  const { Pane } = useChrome()
  const navigate = useNavigate()
  const libraries = useLibraries()
  const list = useRef<HTMLUListElement>(null)
  useEffect(() => {
    if (!focusOnOpen || (document.activeElement !== document.body && document.activeElement !== list.current && !document.activeElement?.matches('.hm-nav-btn[aria-label="Browse libraries"]'))) return
    const first = list.current?.querySelector<HTMLElement>('button') ?? list.current
    first?.focus()
  }, [focusOnOpen, libraries.length])
  const keys = (e: KeyboardEvent<HTMLUListElement>) => {
    if (e.key === 'Escape') {
      e.preventDefault(); e.stopPropagation(); close()
      document.querySelector<HTMLElement>('.hm-nav-btn[aria-label="Browse libraries"]')?.focus()
      return
    }
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
    const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>('button'))
    const index = items.indexOf(document.activeElement as HTMLElement)
    if (!items.length) return
    if (e.key === 'ArrowUp' && index === 0) {
      e.preventDefault(); e.stopPropagation()
      document.querySelector<HTMLElement>('.hm-nav-btn[aria-label="Browse libraries"]')?.focus()
      return
    }
    e.preventDefault(); e.stopPropagation()
    items[(index + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length]?.focus()
  }
  return (
    <Pane label="Browse libraries">
      <h2 className="hm-pane-title">Browse libraries</h2>
      <ul ref={list} className="hm-list" role="menu" aria-label="Browse libraries" tabIndex={-1} onKeyDown={keys}>
        {libraries.map((l) => (
          <li key={l.id} role="none">
            <button type="button" role="menuitem" className="hm-item" onClick={() => { navigate(`/library/${l.id}`); close() }}>
              <LibrariesIcon /><span>{l.name}</span>
            </button>
          </li>
        ))}
      </ul>
      {libraries.length === 0 && <p className="hm-lab">No libraries yet</p>}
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
    const mode = () => { if (isKeyboardInput()) { window.clearTimeout(timer.current); setHover(false) } }
    document.addEventListener('kow:input-mode', mode)
    return () => document.removeEventListener('kow:input-mode', mode)
  }, [])
  useEffect(() => {
    if (!open) return
    const esc = (e: globalThis.KeyboardEvent) => { if (e.key === 'Escape') { setHover(false); setLocked(false) } }
    document.addEventListener('keydown', esc)
    return () => document.removeEventListener('keydown', esc)
  }, [open])
  const enter = (e: React.PointerEvent) => { if (e.pointerType === 'mouse' && !isKeyboardInput()) { window.clearTimeout(timer.current); setHover(true) } }
  const leave = (e: React.PointerEvent) => {
    if (e.pointerType !== 'mouse' || isKeyboardInput()) return
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => setHover(false), 250) // a little slack for a pointer that strays off the row
  }
  return (
    <div
      className="hm-shortcuts"
      data-open={open || undefined}
      onPointerEnter={enter}
      onPointerMove={enter}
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
  const spot = useSpot()
  const large = useLarge()
  const [searching, setSearching] = useState(false)
  const browseFocus = useRef(false)
  // `/` opens the search, or puts the cursor back in its field when it is already open (unless typing somewhere).
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented || isTyping(e.target) || document.querySelector('[role="dialog"][aria-modal="true"]')) return
      e.preventDefault()
      setSearching(true)
      document.querySelector<HTMLInputElement>('.hm-finder input')?.focus()
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [])
  return (
    <Bar>
      <a className="hm-brand" href="#/" aria-label="KOW home"><KowMark /><span className="wm">KOW</span></a>
      <NavStrip>
        <NavBtn label="Home" icon={<HomeIcon />} aria-current="page" />
        <Popover keyboardNavigation trigger={({ toggle, open }) => <NavBtn label="Browse libraries" icon={<CategoriesIcon />} aria-haspopup="menu" aria-expanded={open}
          onFocus={(event) => { if (!open && (event.currentTarget.matches(':focus-visible') || event.currentTarget.hasAttribute('data-keyboard-navigation'))) { browseFocus.current = false; toggle() } }}
          onClick={() => {
            browseFocus.current = true
            if (open) (document.querySelector<HTMLElement>('.hm-list[role="menu"] button') ?? document.querySelector<HTMLElement>('.hm-list[role="menu"]'))?.focus()
            else toggle()
          }}
          onKeyDown={(event) => {
            if (!open || event.key !== 'ArrowDown') return
            event.preventDefault(); event.stopPropagation()
            const first = document.querySelector<HTMLElement>('.hm-list[role="menu"] button') ?? document.querySelector<HTMLElement>('.hm-list[role="menu"]')
            first?.focus()
          }} />}>
          {(close) => <BrowseMenu close={close} focusOnOpen={browseFocus.current} />}
        </Popover>
        <Popover anchor="screen" open={searching} onOpenChange={setSearching} panelStyle={{ '--dx': `${spot.x}px`, '--dy': `${spot.y}px`, '--finder-w': large ? '880px' : '620px', '--finder-h': large ? `${LARGE_LIST}px` : '52vh', '--finder-s': large ? FINDER_SCALE : 1 } as CSSProperties} trigger={({ toggle, open }) => <NavBtn label="Search" icon={<SearchIcon />} aria-haspopup="dialog" aria-expanded={open} onClick={toggle} />}>
          {(close) => <Finder close={close} />}
        </Popover>
        <span className="hm-nav-sep" aria-hidden="true" />
        <ShortcutsGroup />
      </NavStrip>
      <div className="hm-tools">
        <Round label="Watch party" dot onClick={() => toast(mockMessage('Watch party'))}><UsersIcon /></Round>
        <AccountMenu keyboardNavigation
          onPreferences={() => navigate('/preferences')}
          onKeyboard={() => navigate('/preferences/keyboard')}
          onSettings={state.status === 'signedIn' && state.user.is_admin ? () => navigate('/admin') : undefined}
        />
      </div>
    </Bar>
  )
}

/** The post-sign-in front page: everything on it comes from moss. `chrome` decides how the glass pieces are drawn. */
export function HomePage({ chrome }: { chrome: Chrome }) {
  const [size] = useState<CardSize>(readSize) // set from the user settings page once there is one
  const hero = useRef<HTMLElement>(null)
  const page = useRef<HTMLDivElement>(null)
  useHomeScopes(page)
  const { items: resuming, ready: resumeReady } = useContinueWatching()
  const { rows, ready: rowsReady } = useHomeRows()
  const collections = useCollectionRows()
  const libraryRows = useLibraryRows()
  // The carousel's slides are the Continue watching titles, or the first row until there is anything to continue.
  const slides = (resuming.length > 0 ? resuming : resumeReady && rowsReady ? rows[0]?.items ?? [] : []).slice(0, MAX_ROW)
  const shelves = (list: HomeRow[]) => list.map((row) => <Shelf key={row.id} name={row.name} items={row.items} all={row.to} />)
  const empty = resumeReady && rowsReady && slides.length === 0 && libraryRows.length === 0
  return (
    <ChromeProvider value={chrome}>
      <Backdrop />
      <div ref={page} className="hm" data-size={size} data-skin={chrome.skin}>
        <TopBar />
        <main>
          {slides.length > 0 && <Carousel items={slides} sectionRef={hero} />}
          {resuming.length > 0 && <Shelf name="Continue watching" items={resuming} wide reveal fade />}
          {shelves(rows)}
          {shelves(collections)}
          {shelves(libraryRows)}
          {empty && <p className="hm-lab">Nothing to show yet. Add a library in the admin portal.</p>}
        </main>
      </div>
    </ChromeProvider>
  )
}
