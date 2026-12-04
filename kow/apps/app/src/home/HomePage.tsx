import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject } from 'react'
import { Link, useNavigate } from 'react-router'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {EmptyState, 
  AccountMenu, BrowseIcon, ChevronIcon, GlobeIcon, HeroActions, HeroButton, HeroIconButton, Hero, HeroTitle, HomeIcon, InfoIcon, Keycap, KownipMark, KownipWordmark, LibrariesIcon, LibraryIcon, MoreIcon, PlayIcon, SearchIcon, SettingsIcon, ShortcutsIcon, SkeletonBar,
  PosterArt, clearRecentSearches, getConfig, isKeyboardFocus, isKeyboardInput, mockMessage, placeOn, request, posterSrc, listSettingAreas, recentSearches, rememberSearch, searchHitPath, settingSuggestions,
  useAuth, useErrorToast, useMagnifier, useToast, type components, type SearchHit,
} from '@kow/shared'
import { ChromeProvider, useChrome, type Chrome } from './chrome'
import { useHeroIntent } from './heroIntent'
import { useCatalogSearch } from './useCatalogSearch'
import { adminHitPath, useAdminSearch } from './adminHits'
import { SlashTip } from './SlashTip'
import { fetchDeferredRow, useContinueWatching, useDeferredRows, useHomeRows, useLibraries, usePinnedShortcuts, type DeferredRow, type HomeRow } from './useHomeRows'
import { isDropped } from '../title/dropTitle'
import { cacheRow, prioritizeRow, readCachedRow, ROW_STORE_PREFIX, scheduleRow } from './deferredRows'
import { Popover } from './Popover'
import { FINDER_SCALE, LARGE_LIST, fitSpot, getSpot, keptResults, resetSpot, setSpot, getLarge, toggleLarge, useLarge, useSpot, type Spot } from './finderSpot'
import { MAX_PINNED_SHORTCUTS, MAX_ROW, art, type Title } from './mock'
import { readSize, type CardSize } from '../cardSize'
import { TITLE_ART, openTitle, pendingCardShelf, rememberCardFocus, restoreCardFocus, shrinkName, type Origin } from '../title/transition'
import { prefetchTitle } from '../title/prefetch'
import { useLoadingId } from '../player/context'
import { SetItemAnswers, useRoomPlay } from '../lounge/roomPlay'
import { useHomeScopes } from './homeScopes'
import { LoungeWidget } from '../lounge/LoungeWidget'
import { WindowPhoneChrome, usePhoneLayout } from '../phone/PhoneChrome'
import { heroReadyQuery, prepareHero, type ReadyHero } from './heroReady'
import { PhoneHero } from './PhoneHero'
import { useFastStart, warm } from '../fast-start/warm'
import './HomePage.css'
import '../phone/backdropScroll.css'


const sub = (t: Title) => `${t.year} · ${t.meta}`
const HERO_HOVER_DWELL_MS = 500
const SAFARI_FOCUS_DWELL_MS = 350

type Preview = ReturnType<typeof useHeroIntent<Title>>
let returningHero: { title: Title; target: 'hero' | 'play' } | undefined

/** What playing a title plays: a movie itself, a continue-watching card the item it is on, any other series the
    episode moss says to watch next (`next_episode_id`). */
function usePlayTitle() {
  const start = useRoomPlay()
  const loadingId = useLoadingId()
  const toast = useToast()
  const showError = useErrorToast()
  const play = async (t: Title, origin?: Origin, onNavigate?: () => void) => {
    try {
      const id = t.playId ?? (t.kind === 'movie' ? t.id : (await request<{ next_episode_id?: string }>(`/api/v1/series/${encodeURIComponent(t.id)}/progress`)).next_episode_id)
      if (!id) return toast('Nothing to play in this series yet.')
      start({ id, title: t.title, sub: t.resume?.label || undefined, onNavigate: origin ? () => rememberCardFocus(origin) : onNavigate })
    } catch (err) {
      showError(err, "Couldn't start this")
    }
  }
  return { play, loading: (t: Title) => loadingId === (t.playId ?? t.id) }
}

/** `reveal`: open a series' title page at the current episode instead of its top. Only the Continue watching shelf
    sets it, and only for series: a movie has nothing to reveal, so it always opens at the top of its page. */
function Card({ t, wide, preview: hoverPreview, reveal, shelf, fade, heroCurrent }: { t: Title; wide?: boolean; preview?: Preview; reveal?: boolean; shelf: string; fade?: boolean; heroCurrent?: boolean }) {
  // A phone has no hover: a tap opens the title at once, with no preview in the hero first.
  const phone = usePhoneLayout()
  const preview = phone ? undefined : hoverPreview
  const navigate = useNavigate()
  const client = useQueryClient()
  const { play: playTitle, loading } = usePlayTitle()
  const to = `/title/${t.id}${reveal && t.resume && t.kind === 'series' ? '?resume' : ''}`
  const button = useRef<HTMLButtonElement>(null)
  const pointerPreview = useRef(false)
  const imageRef = useRef<HTMLImageElement>(null)
  const [imageState, setImageState] = useState<{ url: string; status: 'loaded' | 'shown' | 'error' }>()
  useEffect(() => {
    const reset = () => { if (isKeyboardInput()) pointerPreview.current = false }
    document.addEventListener('kow:input-mode', reset)
    return () => document.removeEventListener('kow:input-mode', reset)
  }, [])
  const poster = posterSrc(t.poster, getConfig().apiBase)
  const status = imageState && imageState.url === poster ? imageState.status : undefined
  const style = { background: poster && status !== 'error' ? undefined : art() }
  useLayoutEffect(() => {
    const image = imageRef.current
    // Already in the cache: show it at once, with no entrance.
    if (poster && image?.complete && image.naturalWidth > 0) setImageState({ url: poster, status: 'shown' })
  }, [poster])
  // Restore the source card when returning from the title or player. On a phone, Back from a title shrinks the title's
  // header into this card: it takes the shared name, and it is scrolled into place at once, before the browser's
  // "after" snapshot.
  useLayoutEffect(() => {
    const shrink = shrinkName(shelf, t.id)
    if (shrink) {
      const art = button.current?.querySelector<HTMLElement>('.hm-art')
      if (art) art.style.viewTransitionName = TITLE_ART
    }
    if (restoreCardFocus(shelf, t.id)) {
      button.current?.focus({ preventScroll: true })
      // A phone keeps Home under the title sheet, at its own scroll: only the row moves the card into view.
      button.current?.scrollIntoView?.(phone ? { block: 'nearest', inline: 'nearest', behavior: 'instant' } : { block: 'center', inline: 'nearest', behavior: shrink ? 'instant' : 'smooth' })
    }
  }, [shelf, t.id]) // eslint-disable-line react-hooks/exhaustive-deps -- once per card: `phone` only picks the scroll
  return (
    <div data-card={`${shelf}:${t.id}`} data-hero-current={heroCurrent || undefined} className={`hm-card${wide ? ' hm-card--wide' : ''}${t.offline ? ' is-offline' : ''}`} onPointerEnter={preview && ((e) => { if (!isKeyboardInput()) { pointerPreview.current = true; preview.enter(t, e) } })} onPointerMove={preview && ((e) => { if (!isKeyboardInput() && !pointerPreview.current) { pointerPreview.current = true; preview.enter(t, e) } })} onPointerLeave={() => { pointerPreview.current = false; if (!isKeyboardInput()) preview?.leave() }} onFocus={preview && (() => preview.now(t))} onBlur={preview && ((e) => { if (!e.currentTarget.contains(e.relatedTarget)) preview.blur() })}>
      <button ref={button} type="button" className="hm-open" onKeyDown={(e) => { if (e.key === 'Enter' && !t.offline && t.playable !== false) { e.preventDefault(); void playTitle(t, { shelf, id: t.id }) } }} onClick={(e) => openTitle(navigate, e.currentTarget, to, { shelf, id: t.id }, prefetchTitle(client, t.id), fade ? 'fade' : 'morph', { id: t.id, title: t.title, year: t.year || undefined, poster: status === 'loaded' || status === 'shown' ? poster : undefined })}>
        <PosterArt className="hm-art" style={style}>
          {poster && status !== 'error' && <>
            {/* A loaded picture fades in over the skeleton, which fades out under it; then the skeleton goes. */}
            {status !== 'shown' && <span className="hm-image-loading sk" aria-hidden="true" />}
            <img key={poster} ref={imageRef} className="hm-image" src={poster} alt="" loading={wide || heroCurrent ? 'eager' : 'lazy'} data-ready={status === 'loaded' || status === 'shown' ? status : undefined}
              onLoad={() => setImageState((previous) => previous?.url === poster && previous.status === 'shown' ? previous : { url: poster, status: 'loaded' })}
              onAnimationEnd={() => setImageState((previous) => previous?.url === poster && previous.status === 'loaded' ? { url: poster, status: 'shown' } : previous)}
              onError={() => setImageState({ url: poster, status: 'error' })} />
          </>}
          {t.offline && <span className="hm-badge">Offline</span>}
          {(!poster || status === 'error') && <span className="hm-ph"><b>{t.title}</b>{t.year ? <small>{t.year}</small> : null}</span>}
          {t.resume && <i className="hm-bar-progress"><i style={{ width: `${t.resume.pos * 100}%` }} /></i>}
        </PosterArt>
        <span className="hm-cap">
          <span className="hm-t">{t.title}</span>
          <span className="hm-d">{t.resume ? `${t.resume.label ? `${t.resume.label} · ` : ''}${t.resume.left}` : sub(t)}</span>
        </span>
      </button>
      {/* Over the picture, not inside the open button: only the disc plays; the rest of the card opens the title. */}
      {!t.offline && t.playable !== false && <span className="hm-disc-box"><button type="button" className="hm-disc" data-material="control" aria-label={`Play ${t.title}`} aria-busy={loading(t) || undefined} onClick={() => { if (!loading(t)) void playTitle(t) }}>
          <PlayIcon />
          {loading(t) && <svg className="hm-ring" viewBox="0 0 48 48" aria-hidden="true"><circle className="hm-ring-track" cx="24" cy="24" r="23" pathLength="100" /><circle className="hm-ring-arc" cx="24" cy="24" r="23" pathLength="100" /></svg>}
        </button></span>}
    </div>
  )
}

function BrowseAll({ name, to }: { name: string; to: string }) {
  return (
    <Link to={to} className="hm-card hm-card--all" aria-label={`Browse all from ${name}`}>
      <PosterArt className="hm-art">
        <ChevronIcon />
        <span>Browse all</span>
      </PosterArt>
    </Link>
  )
}

function Shelf({ name, items, all, wide, preview, reveal, fade, heroTitle }: { name: string; items: Title[]; all?: string; wide?: boolean; preview?: Preview; reveal?: boolean; fade?: boolean; heroTitle?: Title }) {
  return (
    <section className="hm-shelf">
      <h2>{name}</h2>
      <div className="hm-row" data-hero-row={heroTitle && items.slice(0, MAX_ROW).some((t) => t.id === heroTitle.id && t.kind === heroTitle.kind) || undefined}>
        {items.slice(0, MAX_ROW).map((t) => <Card key={t.id} t={t} wide={wide} preview={preview} reveal={reveal} shelf={name} fade={fade} heroCurrent={!!heroTitle && t.id === heroTitle.id && t.kind === heroTitle.kind} />)}
        {all && <BrowseAll name={name} to={all} />}
      </div>
    </section>
  )
}

/** Home before moss has answered: the hero's frame and a shelf of card-shaped blocks, so the page fills in rather than
    jumping. Marked `aria-busy`, and its hero is labelled Loading. */
function HeroLoading({ sectionRef }: { sectionRef?: RefObject<HTMLElement | null> }) {
  return <Hero sectionRef={sectionRef} label="Loading" art="var(--skeleton)" hue={0}>
    <p className="hero-eyebrow"><SkeletonBar width={96} /></p>
    <h1><SkeletonBar width="min(420px, 60%)" className="hm-sk-title" /></h1>
    <p className="hero-meta"><SkeletonBar width={220} /></p>
    <p className="hero-eyebrow"><SkeletonBar width="min(520px, 90%)" /></p>
    <HeroActions><SkeletonBar className="hm-sk-btn" /><SkeletonBar className="hm-sk-btn hm-sk-btn--details" /><SkeletonBar className="hm-sk-btn hm-sk-btn--icon" /></HeroActions>
  </Hero>
}

function LoadingCard({ wide = false }: { wide?: boolean }) {
  return <div className={`hm-card${wide ? ' hm-card--wide' : ''}`} aria-hidden="true">
    <PosterArt className="hm-art"><span className="hm-image-loading sk" /></PosterArt>
    <span className="hm-cap"><SkeletonBar width="75%" className="hm-sk-line" /><SkeletonBar width="45%" /></span>
  </div>
}

function DeferredShelfContent({ row, storageKey, visibleRef }: { row: DeferredRow; storageKey: string; visibleRef: RefObject<boolean> }) {
  const client = useQueryClient()
  const rowKey = `${row.kind}:${row.id}`
  const queueKey = `${storageKey}:${rowKey}`
  const cached = readCachedRow(storageKey, rowKey)
  const result = useQuery({
    queryKey: ['home-deferred-row', storageKey, row.kind, row.id],
    queryFn: () => scheduleRow(queueKey, visibleRef.current, async () => {
      const items = await fetchDeferredRow(row, visibleRef.current ? 'high' : 'low')
      cacheRow(storageKey, rowKey, items)
      // Keep inactive rows bounded in memory; the first Home rows use separate pinned queries.
      window.setTimeout(() => {
        const inactive = client.getQueryCache().findAll({ queryKey: ['home-deferred-row'], type: 'inactive' })
          .sort((a, b) => b.state.dataUpdatedAt - a.state.dataUpdatedAt)
        for (const query of inactive.slice(24)) client.removeQueries({ queryKey: query.queryKey, exact: true })
      }, 0)
      return items
    }),
    initialData: cached?.items,
    initialDataUpdatedAt: cached?.updated,
    staleTime: 60_000,
    gcTime: 5 * 60_000,
    retry: 3,
  })
  return result.data ? result.data.length > 0 && <Shelf name={row.name} items={result.data} all={row.to} /> : result.isError
    ? <section className="hm-shelf"><h2>{row.name}</h2><p>Couldn’t load this row. <button type="button" className="btn" onClick={() => void result.refetch()}>Retry</button></p></section>
    : <section className="hm-shelf" aria-busy="true"><h2>{row.name}</h2><div className="hm-row hm-row--sk">{Array.from({ length: 8 }, (_, i) => <LoadingCard key={i} />)}</div></section>
}

/** The slot preserves a shelf's height while its cards are outside the scroll buffer. */
function DeferredShelf({ row, storageKey }: { row: DeferredRow; storageKey: string }) {
  const host = useRef<HTMLDivElement>(null)
  const [near, setNear] = useState(() => typeof IntersectionObserver === 'undefined' || pendingCardShelf() === row.name)
  const [visible, setVisible] = useState(false)
  const [height, setHeight] = useState<number>()
  const inBuffer = useRef(false)
  const visibleRef = useRef(false)
  const queueKey = `${storageKey}:${row.kind}:${row.id}`
  useEffect(() => { prioritizeRow(queueKey, visible) }, [queueKey, visible])
  useEffect(() => {
    const el = host.current
    if (!el || typeof IntersectionObserver === 'undefined') return
    const root = el.closest<HTMLElement>('.canvas')
    const buffer = new IntersectionObserver(([entry]) => {
      if (!entry) return
      inBuffer.current = entry.isIntersecting
      setNear(entry.isIntersecting || el.contains(document.activeElement) || pendingCardShelf() === row.name)
    }, { root, rootMargin: `${root?.clientHeight || window.innerHeight}px 0px` })
    const viewport = new IntersectionObserver(([entry]) => { if (entry) { visibleRef.current = entry.isIntersecting; setVisible(entry.isIntersecting) } }, { root })
    buffer.observe(el)
    viewport.observe(el)
    return () => { buffer.disconnect(); viewport.disconnect() }
  }, [row.name])
  useLayoutEffect(() => {
    const el = host.current
    if (!el || !near || typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(() => setHeight(el.getBoundingClientRect().height))
    observer.observe(el)
    return () => observer.disconnect()
  }, [near])
  return <div ref={host} className="hm-deferred-shelf" data-row-key={`${row.kind}:${row.id}`} data-near={near || undefined} style={!near && height !== undefined ? { height } : undefined} onBlur={(event) => {
    if (!inBuffer.current && !event.currentTarget.contains(event.relatedTarget)) setNear(false)
  }}>
    {near && <DeferredShelfContent row={row} storageKey={storageKey} visibleRef={visibleRef} />}
  </div>
}

function ContinueShelf({ slots, preview, featured }: { slots: { id: string; title?: Title; pending: boolean }[]; preview: Preview; featured?: Title }) {
  return <section className="hm-shelf"><h2>Continue watching</h2><div className="hm-row" data-hero-row={featured ? true : undefined}>
    {slots.map((slot) => slot.title
      ? <Card key={slot.id} t={slot.title} wide preview={preview} reveal fade shelf="Continue watching" heroCurrent={slot.title.id === featured?.id && slot.title.kind === featured.kind} />
      : slot.pending ? <LoadingCard key={slot.id} wide /> : null)}
  </div></section>
}

function HomeLoading({ showShelf = true }: { showShelf?: boolean }) {
  return (
    <div className="hm-loading" aria-busy="true">
      <HeroLoading />
      {showShelf && <section className="hm-shelf" aria-hidden="true">
        <h2><SkeletonBar width={160} className="hm-sk-name" /></h2>
        <div className="hm-row hm-row--sk">
          {Array.from({ length: 10 }, (_, i) => (
            <div key={i} className="hm-card">
              <span className="hm-art hm-art--sk sk" />
              <span className="hm-cap"><SkeletonBar width="75%" className="hm-sk-line" /><SkeletonBar width="45%" /></span>
            </div>
          ))}
        </div>
      </section>}
    </div>
  )
}

function Billboard({ t, sectionRef, next, previous, onNext, onPrevious, slide, ready }: { ready: ReadyHero; t: Title; sectionRef: RefObject<HTMLElement | null>; next?: Title; previous?: Title; onNext?: () => void; onPrevious?: () => void; slide?: { direction: number; sequence: number } }) {
  const toast = useToast()
  const navigate = useNavigate()
  const { play: playTitle } = usePlayTitle()
  const { detail, logo } = ready
  const r = t.resume
  const meta = [r?.label, t.year || undefined, t.genres.join(', ') || undefined].filter(Boolean).join(' · ')
  return (
    <Hero sectionRef={sectionRef} slide={slide} label={`${r ? 'Resume' : 'Featured'} ${t.title}`} onNext={onNext} nextLabel={next ? `Next: ${next.title}` : undefined} onPrevious={onPrevious} previousLabel={previous ? `Previous: ${previous.title}` : undefined} art={ready.art} hue={t.hue} carouselPrevious={previous && <CarouselPreview t={previous} />} carouselNext={next && <CarouselPreview t={next} />}>
      {!r && <p className="hero-eyebrow">Just added</p>}
      <Link className="hm-hero-title" to={`/title/${t.id}`}><HeroTitle key={logo} title={t.title} src={logo} /></Link>
      <p className="hero-meta">{meta}</p>
      {r && <p className="hm-left"><i className="hm-bar-progress"><i style={{ width: `${r.pos * 100}%` }} /></i>{r.left}</p>}
      {/* The billboard keeps to the title's one-line tagline (TMDB's short description); the overview is on the title page. */}
      {detail?.tagline && <p className="hero-lede hm-tagline">{detail.tagline}</p>}
      <HeroActions>
        {t.playable !== false && <HeroButton primary data-hero-play onClick={() => {
          const target = document.activeElement === sectionRef.current ? 'hero' : 'play'
          void playTitle(t, undefined, () => { returningHero = { title: t, target } })
        }}><PlayIcon />{r ? `Resume${r.label ? ` ${r.label}` : ''}` : 'Play'}</HeroButton>}
        <HeroButton data-hero-details aria-label="Details" onClick={() => navigate(`/title/${t.id}`)}><InfoIcon /><span>Details</span></HeroButton>
        <HeroIconButton label="More actions" onClick={() => toast(mockMessage('More actions'))}><MoreIcon /></HeroIconButton>
      </HeroActions>
    </Hero>
  )
}

function CarouselPreview({ t }: { t: Title }) {
  const { data } = useQuery({
    queryKey: ['home-hero-art', t.kind, t.id],
    queryFn: () => request<components['schemas']['Movie'] | components['schemas']['Series']>(`/api/v1/${t.kind === 'movie' ? 'movies' : 'series'}/${encodeURIComponent(t.id)}`),
    staleTime: 60_000,
  })
  const backdrop = posterSrc(data?.backdrop_url, getConfig().apiBase)
  const logo = posterSrc(data?.logo_url, getConfig().apiBase)
  return <><div className="hero-fill" style={{ '--hh': t.hue } as CSSProperties}><div className="hero-art hero-blur" style={{ background: backdrop ? `url("${backdrop}") center / cover` : art() }} /><div className="hero-art hero-wide-blur" style={{ background: backdrop ? `url("${backdrop}")` : art(), backgroundSize: '115% 100%', backgroundPosition: '35% center', backgroundRepeat: 'no-repeat' }} /><div className="hero-art hero-picture" style={{ background: backdrop ? `url("${backdrop}") right center / auto 100% no-repeat` : art() }} /><div className="hero-scrim" /></div><div className="hero-copy">{!t.resume && <p className="hero-eyebrow">Just added</p>}<HeroTitle title={t.title} src={logo} /><p className="hero-meta">{[t.resume?.label, t.year || undefined, t.genres.join(', ') || undefined].filter(Boolean).join(' · ')}</p></div></>
}

/** Whether a key press is going into a text field, where `/` is just a character. */
function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null
  return !!el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable)
}

const CHIPS = ['All', 'Titles', 'Libraries', 'My requests', 'Settings'] as const
/** The filter an admin also gets: the admin portal's pages, settings, users and jobs. */
const SYSTEM_CHIP = 'System'
type Chip = (typeof CHIPS)[number] | typeof SYSTEM_CHIP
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
  const [chip, setChip] = useState<Chip>('All')
  const { state } = useAuth()
  const admin = state.status === 'signedIn' && state.user.is_admin
  const chips: readonly Chip[] = admin ? [...CHIPS, SYSTEM_CHIP] : CHIPS
  const needle = q.trim().toLowerCase()
  const navigate = useNavigate()
  // Titles, libraries and user settings come from moss; the client's own pages are listed here.
  const found = useCatalogSearch(q)
  const system = useAdminSearch(q, admin)
  const pages = SETTINGS.filter((s) => needle && s.toLowerCase().includes(needle))
  // A query with a dot is the settings form (`playback.`, `user.`): moss lists the areas and keys it may search.
  const areas = useQuery({ queryKey: ['setting-areas'], queryFn: listSettingAreas, enabled: needle.includes('.'), staleTime: 5 * 60_000, retry: false })
  const suggestions = settingSuggestions(areas.data?.items ?? [], q)
  const [recents, setRecents] = useState(recentSearches)
  // The search page: with a query it opens on it, without one it opens empty.
  const slashHint = useCallback(() => panel.current?.querySelector<HTMLElement>('.hm-field kbd') ?? null, [])
  const toSearch = () => { const t = q.trim(); if (t) rememberSearch(t); navigate(t ? `/search?${new URLSearchParams({ q: t })}` : '/search'); close() }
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
        if (e.key === 'Enter' && !e.isComposing && !field.current?.value.trim()) { e.preventDefault(); el.querySelector<HTMLElement>('.hm-go')?.click(); return }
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
      <div className="hm-search">
        <label className="hm-field"><SearchIcon /><input ref={field} type="search" placeholder="Search titles, libraries, settings" aria-label="Search" aria-keyshortcuts="/" value={q} onChange={(e) => setQ(e.target.value)} />{!q && <Keycap aria-hidden="true">/</Keycap>}</label>
        <button type="button" className="hm-go" aria-label="Open search page" title="Open search page" onClick={toSearch}><SearchIcon /></button>
      </div>
      <div className="hm-chips" role="group" aria-label="Filter results">
        {chips.map((c) => <button key={c} type="button" aria-pressed={chip === c} onClick={() => setChip(c)}>{c}</button>)}
      </div>
      <div className="hm-results" onScroll={scrolled}>
        {!needle && recents.length > 0 && <p className="hm-lab hm-lab--row">Recent searches <button type="button" className="hm-clear" onClick={() => { clearRecentSearches(); setRecents([]) }}>Clear</button></p>}
        {!needle && recents.map((r) => (
          <button key={r} type="button" className="hm-hit hm-hit--recent" onClick={() => setQ(r)}>
            <span className="hm-mini hm-mini--glyph"><SearchIcon /></span>
            <span className="hm-ht"><b>{r}</b></span>
          </button>
        ))}
        {suggestions.length > 0 && <p className="hm-lab">Settings suggestions</p>}
        {suggestions.map((sug) => (
          <button key={sug} type="button" className="hm-hit" onClick={() => { setQ(sug); field.current?.focus() }}>
            <span className="hm-mini hm-mini--glyph"><SettingsIcon /></span>
            <span className="hm-ht"><b>{sug}</b></span>
          </button>
        ))}
        {showTitles && needle && <p className="hm-lab" aria-live="polite">Titles <span>{found.failed ? 'unavailable' : found.loading && found.titles.length === 0 ? '…' : found.titles.length}</span></p>}
        {showTitles && found.titles.slice(0, 5).map((h) => <SearchResult key={`${h.kind}:${h.id}`} hit={h} onOpen={() => open(h)} />)}
        {showTitles && needle && (
          <button type="button" className="hm-hit hm-hit--online" onClick={toSearch}>
            <span className="hm-mini hm-mini--glyph"><GlobeIcon /></span>
            <span className="hm-ht"><b>See all results for “{q.trim()}”</b><span>Filter further, or look it up online</span></span>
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
        {(chip === 'All' || chip === SYSTEM_CHIP) && needle && (system.hits.length > 0 || system.failed) && <p className="hm-lab">System <span>{system.failed ? 'unavailable' : system.hits.length}</span></p>}
        {(chip === 'All' || chip === SYSTEM_CHIP) && system.hits.slice(0, chip === 'All' ? 3 : 5).map((h) => (
          <button key={`${h.kind}:${h.id}`} type="button" className="hm-hit" onClick={() => { rememberSearch(q); navigate(adminHitPath(h)); close() }}><span className="hm-mini hm-mini--glyph"><SettingsIcon /></span><span className="hm-ht"><b>{h.title}</b><span>{h.subtitle}</span></span></button>
        ))}
        {chip === 'My requests' && <p className="hm-lab">No requests in this mock</p>}
      </div>
     </div>
     <SlashTip target={slashHint} />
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
      <button type="button" className="hm-item" onClick={() => { navigate('/library'); close() }}>
        <LibrariesIcon /><span>Browse all libraries</span>
      </button>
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
    const opened = new MutationObserver(settle) // Menu and route changes move or hide the capsule
    opened.observe(el, { attributes: true, attributeFilter: ['aria-expanded', 'aria-current'], subtree: true })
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
function NavBtn({ label, icon, goKey, ...rest }: { label: string; icon?: ReactNode; goKey?: string } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button type="button" className="icon-btn hm-nav-btn" aria-label={icon ? label : undefined} {...rest}>
      {icon ?? label}
      {goKey && <span className="hm-go-hint" aria-hidden="true"><Keycap>{goKey}</Keycap></span>}
      {icon && <span className="tip" aria-hidden="true" data-material="tip">{label}</span>}
    </button>
  )
}

/** The nav strip: Home, Browse, Search and the shortcuts. `current` is the page it is on: the capsule rests under that
    item (Home on the front page, the others when the browse frame is showing their page). */
export function TopNav({ current = 'home' }: { current?: 'home' | 'browse' | 'search' | null }) {
  const navigate = useNavigate()
  const spot = useSpot()
  const large = useLarge()
  const [searching, setSearching] = useState(false)
  const browseFocus = useRef(false)
  // `/` opens the search, or puts the cursor back in its field when it is already open (unless typing somewhere).
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented || isTyping(e.target) || document.querySelector('[role="dialog"][aria-modal="true"], dialog[open]')) return
      e.preventDefault()
      setSearching(true)
      document.querySelector<HTMLInputElement>('.hm-finder input')?.focus()
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [])
  return (
      <NavStrip>
        <NavBtn label="Home" icon={<HomeIcon />} goKey="H" aria-current={current === 'home' ? 'page' : undefined} onClick={current === 'home' ? undefined : () => navigate('/')} />
        <Popover keyboardNavigation trigger={({ toggle, open }) => <NavBtn label="Browse libraries" icon={<BrowseIcon />} goKey="L" aria-haspopup="menu" aria-expanded={open} aria-current={current === 'browse' ? 'page' : undefined}
          onFocus={(event) => { if (!open && (isKeyboardFocus(event.currentTarget) || event.currentTarget.hasAttribute('data-keyboard-navigation'))) { browseFocus.current = false; toggle() } }}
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
        <Popover anchor="screen" open={searching} onOpenChange={setSearching} panelStyle={{ '--dx': `${spot.x}px`, '--dy': `${spot.y}px`, '--finder-w': large ? '880px' : '620px', '--finder-h': large ? `${LARGE_LIST}px` : '52vh', '--finder-s': large ? FINDER_SCALE : 1 } as CSSProperties} trigger={({ toggle, open }) => <NavBtn label="Search" icon={<SearchIcon />} aria-haspopup="dialog" aria-expanded={open} aria-current={current === 'search' ? 'page' : undefined} onClick={toggle} />}>
          {(close) => <Finder close={close} />}
        </Popover>
        <span className="hm-nav-sep" aria-hidden="true" />
        <ShortcutsGroup />
      </NavStrip>
  )
}

/** The page's top bar. At phone width it is the phone chrome instead (a flush top bar and the bottom tab strip); the
    page's own padding leaves room for it (HomePage.css). `onBack` puts a Back button in the phone bar's left slot
    instead of the mark. */
export function TopBar({ onBack }: { onBack?: () => void } = {}) {
  const { Bar } = useChrome()
  const { state } = useAuth()
  const navigate = useNavigate()
  const phone = usePhoneLayout()
  if (phone) return <WindowPhoneChrome onBack={onBack} />
  return (
    <Bar>
      <a className="hm-brand" href="#/" aria-label="kownip home"><KownipWordmark className="brand-name" aria-hidden="true" /><KownipMark className="brand-mark" aria-hidden="true" /></a>
      <TopNav />
      <div className="hm-tools">
        <LoungeWidget />
        <AccountMenu keyboardNavigation
          navigate={navigate}
          onSettings={state.status === 'signedIn' && state.user.is_admin ? () => navigate('/admin') : undefined}
        />
      </div>
    </Bar>
  )
}

/** What a Home body is built from: the rows its hero steps through and the shelves under it. The front page fills it
    from every library; a library page fills it from that library alone. */
export interface HomeData {
  resuming: Title[]
  resumeSlots?: { id: string; title?: Title; pending: boolean }[]
  resumeListReady?: boolean
  resumeReady: boolean
  rows: HomeRow[]
  rowsReady: boolean
  collections?: HomeRow[]
  libraryRows?: HomeRow[]
  deferredRows?: DeferredRow[]
  rowStorageKey?: string
}

/** The page's `main`. Inside another page's `main` (the library page's) it is a plain div, since a page has one. */
function Main({ embedded, children }: { embedded?: boolean; children: ReactNode }) {
  return embedded ? <div className="hm-main">{children}</div> : <main className="hm-main">{children}</main>
}

/** Where the hero is the page's backdrop with the first shelf over its foot (the same query is in HomePage.css). */
const HERO_BACKDROP_QUERY = '(min-width: 761px)'

function useBackdropHero(embedded?: boolean) {
  const [wide, setWide] = useState(() => !embedded && !!window.matchMedia?.(HERO_BACKDROP_QUERY).matches)
  useEffect(() => {
    const media = window.matchMedia?.(HERO_BACKDROP_QUERY)
    const update = () => setWide(!embedded && !!media?.matches)
    update()
    media?.addEventListener?.('change', update)
    return () => media?.removeEventListener?.('change', update)
  }, [embedded])
  return wide
}

/** Where the hero is the backdrop, the first shelf sits over its foot and the hero's text must end above it. The shelf's
    height depends on the row (posters or wide cards), the card size and the window, so it is measured: `--shelf-h` on
    the page is the first shelf's height with its bottom margin, kept current as shelves load and resize. */
function useFirstShelfHeight(page: RefObject<HTMLElement | null>, active: boolean) {
  useLayoutEffect(() => {
    const root = page.current
    if (!active || !root || typeof ResizeObserver === 'undefined') return
    let shelf: Element | null = null
    // Its margin counts too: the shelf's bottom margin is the space between it and the hero's bottom edge.
    const shelves = new ResizeObserver(() => { if (shelf) root.style.setProperty('--shelf-h', `${shelf.getBoundingClientRect().height + parseFloat(getComputedStyle(shelf).marginBottom)}px`) })
    const find = () => {
      const first = root.querySelector('.hm-main > .hero + .hm-shelf, .hm-main > [aria-busy] + .hm-shelf, .hm-loading > .hero + .hm-shelf')
      if (first === shelf) return
      if (shelf) shelves.unobserve(shelf)
      shelf = first
      if (shelf) shelves.observe(shelf)
      else root.style.removeProperty('--shelf-h')
    }
    // The first shelf changes as rows load (Continue watching may arrive after the others): watch main's children.
    const rows = new MutationObserver(find)
    const main = root.querySelector('.hm-main')
    if (main) rows.observe(main, { childList: true })
    find()
    return () => { rows.disconnect(); shelves.disconnect(); root.style.removeProperty('--shelf-h') }
  }, [page, active])
}

/** The body of a Home-style page: the hero, Continue watching and the shelves, from `data`. `top` is the bar above it
    (the front page's top bar; a library page has none). `hero` turns the billboard off. */
export function HomeBody({ chrome, data, top, embedded, hero: showHero = true, emptyText = 'Nothing to show yet. Add a library in the admin portal.' }: { chrome: Chrome; data: HomeData; top?: ReactNode; embedded?: boolean; hero?: boolean; emptyText?: string }) {
  const skipHeroKeyboard = useBackdropHero(embedded)
  const returning = useRef(returningHero)
  const [size] = useState<CardSize>(readSize) // set from the user settings page once there is one
  const [hovered, setHovered] = useState<Title | undefined>(() => returningHero?.title) // the hero follows the continue-watching card last hovered or focused
  const [slide, setSlide] = useState<{ direction: number; sequence: number }>()
  const pendingStep = useRef<Title | undefined>(undefined)
  const hero = useRef<HTMLElement>(null)
  const page = useRef<HTMLDivElement>(null)
  const { play: playHero } = usePlayTitle()
  const client = useQueryClient()
  const previewRequest = useRef(0)
  const pointerPreviewRequest = useRef<number | undefined>(undefined)
  const focusPreviewRequest = useRef<number | undefined>(undefined)
  // Download ahead: a pointer that rests on a card for the server's dwell warms the title it would play.
  const fastStart = useFastStart()
  const warmTimer = useRef<number | undefined>(undefined)
  useEffect(() => () => window.clearTimeout(warmTimer.current), [])
  useEffect(() => {
    const pending = previewRequest
    const mode = () => { if (isKeyboardInput()) { pending.current++; pendingStep.current = undefined } }
    document.addEventListener('kow:input-mode', mode)
    return () => { pending.current++; document.removeEventListener('kow:input-mode', mode) }
  }, [])
  useHomeScopes(page, skipHeroKeyboard)
  useFirstShelfHeight(page, skipHeroKeyboard)
  const { resuming, resumeReady, resumeSlots, resumeListReady = resumeReady, rows, rowsReady, collections = [], libraryRows = [], deferredRows = [], rowStorageKey = '' } = data
  // A title deleted just now leaves the hero at once, even when the person last pointed at it.
  const featured = !showHero ? undefined : (hovered && !isDropped(hovered.id) ? hovered : undefined) ?? (resumeReady ? resuming[0] ?? (rowsReady ? rows[0]?.items[0] : undefined) : undefined)
  const { data: readyHero } = useQuery({
    queryKey: ['home-hero-ready', featured?.kind, featured?.id],
    queryFn: () => prepareHero(client, featured!),
    enabled: !!featured,
    staleTime: 60_000,
  })
  useLayoutEffect(() => {
    if (!returning.current || !hero.current || !readyHero) return
    const target = returning.current.target === 'hero' ? (skipHeroKeyboard ? page.current?.querySelector<HTMLElement>('.hm-row [data-hero-current] .hm-open, .hm-row .hm-open') : hero.current) : hero.current.querySelector<HTMLElement>('[data-hero-play]')
    target?.focus({ preventScroll: true })
    target?.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' })
    returning.current = undefined
    returningHero = undefined
  }, [featured, readyHero, skipHeroKeyboard])
  // The hero's next arrow steps through the row the hero is showing from (Continue watching, else the first row), the
  // way the shelf lists it, and comes back round to the start.
  const heroRow = (resuming.length > 0 ? resuming : rows[0]?.items ?? []).slice(0, MAX_ROW)
  const at = featured ? heroRow.findIndex((t) => t.id === featured.id) : -1
  useLayoutEffect(() => {
    const root = page.current
    const showCurrent = () => {
      if (!isKeyboardInput() || !hero.current?.contains(document.activeElement)) return
      const row = root?.querySelector<HTMLElement>('.hm-row[data-hero-row]')
      const card = row?.querySelector<HTMLElement>('[data-hero-current]')
      if (!row || !card) return
      const bounds = row.getBoundingClientRect()
      const selected = card.getBoundingClientRect()
      const delta = selected.left < bounds.left ? selected.left - bounds.left : selected.right > bounds.right ? selected.right - bounds.right : 0
      if (delta) row.scrollBy({ left: delta, behavior: 'smooth' })
    }
    showCurrent()
    const el = hero.current
    el?.addEventListener('focusin', showCurrent)
    return () => el?.removeEventListener('focusin', showCurrent)
  }, [featured])
  const currentHero = useRef({ featured, heroRow })
  useLayoutEffect(() => {
    currentHero.current = { featured, heroRow }
    if (pendingStep.current?.id === featured?.id && pendingStep.current?.kind === featured?.kind) pendingStep.current = undefined
  })
  const heroRowKey = JSON.stringify(heroRow.map((t) => [t.kind, t.id]))
  useEffect(() => {
    if (!resumeReady || !rowsReady) return
    let cancelled = false
    let idle: number | undefined
    const timer = window.setTimeout(() => {
      const start = () => {
        const { featured: current, heroRow: row } = currentHero.current
        const index = Math.max(0, row.findIndex((t) => t.id === current?.id))
        // Alternate forward and backward, wrapping just like the hero controls.
        const ordered: Title[] = []
        const seen = new Set([row[index]?.id])
        for (let distance = 1; distance < row.length; distance++) {
          for (const position of [(index + distance) % row.length, (index - distance + row.length) % row.length]) {
            const item = row[position]
            if (item && !seen.has(item.id)) { seen.add(item.id); ordered.push(item) }
          }
        }
        const preload = async () => {
          for (const item of ordered) {
            if (cancelled) return
            try {
              const detail = await client.fetchQuery({
                queryKey: ['home-hero-art', item.kind, item.id],
                queryFn: () => request<components['schemas']['Movie'] | components['schemas']['Series']>(`/api/v1/${item.kind === 'movie' ? 'movies' : 'series'}/${encodeURIComponent(item.id)}`),
                staleTime: 60_000,
              })
              if (cancelled) return
              const urls = [detail.backdrop_url, detail.logo_url]
                .map((url) => posterSrc(url, getConfig().apiBase))
                .filter((url): url is string => !!url)
              await Promise.all(urls.map((url) => new Promise<void>((resolve) => {
                const image = new Image()
                image.fetchPriority = 'low'
                image.onload = image.onerror = () => resolve()
                image.src = url
              })))
            } catch { /* A failed background preload should not affect the page. */ }
          }
        }
        void preload()
      }
      if ('requestIdleCallback' in window) idle = window.requestIdleCallback(start, { timeout: 2000 })
      else start()
    }, 1500)
    return () => {
      cancelled = true
      window.clearTimeout(timer)
      if (idle !== undefined) window.cancelIdleCallback(idle)
    }
  }, [client, heroRowKey, resumeReady, rowsReady])
  const preview = useHeroIntent<Title>(hero, (item, source) => {
    if (source === 'pointer') {
      window.clearTimeout(warmTimer.current)
      if (fastStart?.hover) warmTimer.current = window.setTimeout(() => warm(item.id, 'hover'), fastStart.hover_dwell_ms)
    }
    pendingStep.current = undefined
    const requestId = ++previewRequest.current
    pointerPreviewRequest.current = source === 'pointer' ? requestId : undefined
    focusPreviewRequest.current = source === 'focus' ? requestId : undefined
    const deferSafariFocus = source === 'focus' && skipHeroKeyboard && typeof CSS !== 'undefined' && CSS.supports('font: -apple-system-body')
    const show = () => {
      if (requestId !== previewRequest.current) return
      const current = currentHero.current
      if (current.featured && current.featured.id !== item.id && !deferSafariFocus) {
        const from = current.heroRow.findIndex((title) => title.id === current.featured?.id)
        const to = current.heroRow.findIndex((title) => title.id === item.id)
        setSlide((s) => ({ direction: from >= 0 && to >= 0 && to < from ? -1 : 1, sequence: (s?.sequence ?? 0) + 1 }))
      }
      setHovered(item)
    }
    if (currentHero.current.featured?.id === item.id) return show()
    // Load the artwork during the dwell, but only switch if the pointer stays on this card.
    const dwell = source === 'pointer' ? HERO_HOVER_DWELL_MS : deferSafariFocus ? SAFARI_FOCUS_DWELL_MS : 0
    const hoverSettled = dwell
      ? new Promise<void>((resolve) => window.setTimeout(resolve, dwell))
      : Promise.resolve()
    void Promise.all([client.fetchQuery(heroReadyQuery(client, item)), hoverSettled]).then(show)
  }, () => {
    window.clearTimeout(warmTimer.current)
    if (pointerPreviewRequest.current === previewRequest.current) previewRequest.current++
    pointerPreviewRequest.current = undefined
  }, () => {
    if (focusPreviewRequest.current === previewRequest.current) previewRequest.current++
    focusPreviewRequest.current = undefined
  })
  const previous = heroRow.length > 1 ? heroRow[(at - 1 + heroRow.length) % heroRow.length] : undefined
  const next = heroRow.length > 1 ? heroRow[(at + 1) % heroRow.length] : undefined
  const stepHero = useCallback((direction: number) => {
    const { featured: current, heroRow: row } = currentHero.current
    if (row.length < 2) return
    const index = row.findIndex((item) => item.id === (pendingStep.current ?? current)?.id)
    const item = row[(index + direction + row.length) % row.length]
    if (!item) return
    pendingStep.current = item
    const requestId = ++previewRequest.current
    // Returning to the displayed item cancels an outstanding step without a needless slide.
    if (current?.id === item.id && current.kind === item.kind) {
      pendingStep.current = undefined
      return
    }
    void client.fetchQuery(heroReadyQuery(client, item)).then(() => {
      if (requestId !== previewRequest.current) return
      setSlide((s) => ({ direction, sequence: (s?.sequence ?? 0) + 1 }))
      setHovered(item)
    })
  }, [client])
  const hasHero = !!featured
  useEffect(() => {
    const el = hero.current
    const step = (event: Event) => stepHero((event as CustomEvent<number>).detail)
    el?.addEventListener('hero-step', step)
    return () => el?.removeEventListener('hero-step', step)
  }, [stepHero, hasHero, readyHero])
  // Phone: the hero is its own track of pages (PhoneHero), with no wait for the next page's details.
  const phone = usePhoneLayout()
  const phoneHero = phone && !embedded
  const phoneRow = at >= 0 ? heroRow : featured ? [featured] : []
  const shelves = (list: HomeRow[], heroSource = false) => list.map((row, index) => <Shelf key={row.id} name={row.name} items={row.items} all={row.to} heroTitle={heroSource && index === 0 ? featured : undefined} />)
  const loading = !resumeReady || !rowsReady
  const empty = resumeReady && rowsReady && !featured && libraryRows.length === 0 && deferredRows.length === 0
  return (
    <ChromeProvider value={chrome}>
      <div ref={page} className={embedded ? 'hm hm--embedded' : 'hm'} data-size={size} data-skin={chrome.skin}>
        {top}
        <Main embedded={embedded}>
          {loading && !featured && (!resumeListReady || !resumeSlots?.length) && <HomeLoading showShelf={!resumeListReady} />}
          {loading && !featured && resumeListReady && !!resumeSlots?.length && <div aria-busy="true"><HeroLoading sectionRef={hero} /></div>}
          {featured && phoneHero && <PhoneHero row={phoneRow} index={Math.max(0, at)} sectionRef={hero} onIndex={(i) => setHovered(phoneRow[i])} onPlay={(t) => void playHero(t)} />}
          {featured && !phoneHero && (readyHero ? <Billboard t={featured} sectionRef={hero} slide={slide} ready={readyHero} next={next} previous={previous} onNext={next && (() => stepHero(1))} onPrevious={previous && (() => stepHero(-1))} /> : <div aria-busy="true"><HeroLoading sectionRef={hero} /></div>)}
          {resumeSlots ? resumeSlots.some((slot) => slot.title || slot.pending) && <ContinueShelf slots={resumeSlots} preview={preview} featured={featured} /> : resuming.length > 0 && <Shelf name="Continue watching" items={resuming} wide preview={preview} reveal fade heroTitle={featured} />}
          {shelves(rows, resuming.length === 0)}
          {shelves(collections)}
          {shelves(libraryRows)}
          {deferredRows.map((row) => <DeferredShelf key={`${row.kind}:${row.id}`} row={row} storageKey={rowStorageKey} />)}
          {empty && <EmptyState>{emptyText}</EmptyState>}
        </Main>
      </div>
    </ChromeProvider>
  )
}

/** The post-sign-in front page: everything on it comes from moss. `chrome` decides how the glass pieces are drawn. */
export function HomePage({ chrome }: { chrome: Chrome }) {
  const { state } = useAuth()
  const rowStorageKey = `${ROW_STORE_PREFIX}${getConfig().apiBase || location.origin}:${state.status === 'signedIn' ? state.user.id : ''}`
  const { items: resuming, slots: resumeSlots, ready: resumeReady, listReady: resumeListReady } = useContinueWatching()
  const { rows, ready: rowsReady } = useHomeRows(rowStorageKey)
  const deferredRows = useDeferredRows()
  return <><SetItemAnswers /><HomeBody chrome={chrome} top={<TopBar />} data={{ resuming, resumeSlots, resumeListReady, resumeReady, rows, rowsReady, deferredRows, rowStorageKey }} /></>
}
