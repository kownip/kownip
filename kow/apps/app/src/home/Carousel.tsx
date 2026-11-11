import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { useNavigate } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { ChevronIcon, HeroActions, HeroButton, HeroIconButton, HeroTitle, InfoIcon, MoreIcon, PlayIcon, getConfig, mockMessage, posterSrc, request, useToast, type components } from '@kow/shared'
import { art, type Title } from './mock'
import { usePlayTitle } from './usePlayTitle'
import './Carousel.css'

/** The least time between two steps (ms): a tiny debounce, far shorter than the slide animation. */
const STEP_DEBOUNCE = 120
/** What starts a swipe: a wheel delta of at least this many px (a floor, so a brush does not count)... */
const MIN_DELTA = 12
/** ...whose delta grew by at least this many px per ms since the event before it. */
const MIN_ACCELERATION = 0.3

/** Set when playback starts from a slide, so Home can put focus back on that slide's Play button after the player closes. */
let returning: Title | undefined

/** A slide's backdrop and logo come from the title's own record; only the active slide and its neighbours ask for it. */
function useArtwork(t: Title) {
  const { data } = useQuery({
    queryKey: ['home-hero-art', t.kind, t.id],
    queryFn: () => request<components['schemas']['Movie'] | components['schemas']['Series']>(`/api/v1/${t.kind === 'movie' ? 'movies' : 'series'}/${encodeURIComponent(t.id)}`),
    staleTime: 60_000,
  })
  return { backdrop: posterSrc(data?.backdrop_url, getConfig().apiBase), logo: posterSrc(data?.logo_url, getConfig().apiBase), tagline: data?.tagline }
}

/** Fetches and decodes a neighbouring slide's artwork, so a step lands on a finished picture. Renders nothing. */
function Preload({ t }: { t: Title }) {
  const { backdrop, logo } = useArtwork(t)
  useEffect(() => {
    for (const url of [backdrop, logo]) if (url) { const image = new Image(); image.fetchPriority = 'low'; image.src = url }
  }, [backdrop, logo])
  return null
}

/** `direction` is set for a step: the slide arrives from that side (see Carousel.css). The first slide just fades in. */
function Slide({ t, direction }: { t: Title; direction?: number }) {
  const toast = useToast()
  const navigate = useNavigate()
  const { play } = usePlayTitle()
  const { backdrop, logo, tagline } = useArtwork(t)
  const r = t.resume
  const meta = [r?.label, t.year || undefined, t.genres.join(', ') || undefined].filter(Boolean).join(' · ')
  const picture = backdrop ? `url("${backdrop}") right center / auto 100% no-repeat` : art(t, true)
  return (
    <div className="car-slide" data-direction={direction} style={{ '--car-from': direction && direction < 0 ? '-8%' : '8%' } as CSSProperties}>
      <div className="hero-fill" style={{ '--hh': t.hue } as CSSProperties}>
        <div className="hero-art hero-blur" style={{ background: backdrop ? `url("${backdrop}") center / cover` : art(t, true) }} />
        <div className="hero-art hero-picture" style={{ background: picture }} />
        <div className="hero-scrim" />
      </div>
      <div className="hero-copy">
        {!r && <p className="hero-eyebrow">Just added</p>}
        <HeroTitle key={logo} title={t.title} src={logo} />
        {tagline && <p className="hero-eyebrow">“{tagline}”</p>}
        <p className="hero-meta">{meta}</p>
        {r && <p className="hm-left"><i className="hm-bar-progress"><i style={{ width: `${r.pos * 100}%` }} /></i>{r.left}</p>}
        <HeroActions>
          {t.playable !== false && <HeroButton primary data-hero-play onClick={() => { void play(t, undefined, () => { returning = t }) }}><PlayIcon />{r ? `Resume${r.label ? ` ${r.label}` : ''}` : 'Play'}</HeroButton>}
          <HeroButton data-hero-details onClick={() => navigate(`/title/${t.id}`)}><InfoIcon />Details</HeroButton>
          <HeroIconButton label="More actions" onClick={() => toast(mockMessage('More actions'))}><MoreIcon /></HeroIconButton>
        </HeroActions>
      </div>
    </div>
  )
}

/** Home's billboard: shows one title of `items` (Continue watching) and steps to its neighbours, wrapping at the ends.
    The arrows, the arrow keys (Home's scopes send `carousel-step` to the section), a swipe and a sideways wheel all
    step; the new slide slides in from the side it came from. */
export function Carousel({ items, sectionRef }: { items: Title[]; sectionRef: RefObject<HTMLElement | null> }) {
  const count = items.length
  const [at, setAt] = useState(() => Math.max(0, items.findIndex((t) => t.id === returning?.id)))
  const [direction, setDirection] = useState<number>()
  const index = Math.min(at, count - 1)
  const current = items[index]!
  const step = useRef<(by: number) => void>(() => {})
  useLayoutEffect(() => { step.current = (by: number) => { if (count > 1) { setDirection(by); setAt((index + by + count) % count) } } })

  // Coming back from the player: put focus back on the Play button of the slide that was playing.
  useLayoutEffect(() => {
    if (!returning) return
    sectionRef.current?.querySelector<HTMLElement>('[data-hero-play]')?.focus({ preventScroll: true })
    returning = undefined
  }, [sectionRef])

  useEffect(() => {
    const el = sectionRef.current
    if (!el) return
    const onStep = (e: Event) => step.current((e as CustomEvent<number>).detail)
    let touch: { x: number; y: number } | undefined
    const start = (e: TouchEvent) => { const p = e.touches[0]; touch = e.touches.length === 1 && p ? { x: p.clientX, y: p.clientY } : undefined }
    const end = (e: TouchEvent) => {
      const p = e.changedTouches[0]
      if (touch && p && Math.abs(p.clientX - touch.x) >= 50 && Math.abs(p.clientX - touch.x) > Math.abs(p.clientY - touch.y)) step.current(p.clientX < touch.x ? 1 : -1)
      touch = undefined
    }
    // One step per swipe, found by acceleration: how fast the delta grows, in px per ms of the time between two events. A
    // swipe's start is a steep rise (a tail's jitter is a shallow one, and its fall is negative), so a step fires when
    // that acceleration reaches MIN_ACCELERATION on a delta of at least MIN_DELTA px. Then the handler disarms and ignores
    // the rest of that swipe. It rearms when the deltas have decayed to half of the swipe's peak, after a 150 ms pause, or
    // when the direction turns round, so a new swipe inside the tail is caught the moment it accelerates. The animation
    // never holds a step back; STEP_DEBOUNCE only stops two steps landing back to back.
    let armed = true
    let previous = 0
    let peak = 0
    let lastEvent = 0
    let lastStep = 0
    let lastDirection = 0
    const wheel = (e: WheelEvent) => {
      if (e.ctrlKey || Math.abs(e.deltaX) <= Math.abs(e.deltaY)) return
      e.preventDefault()
      const direction = Math.sign(e.deltaX)
      const px = Math.abs(e.deltaX) * (e.deltaMode === WheelEvent.DOM_DELTA_LINE ? 16 : e.deltaMode === WheelEvent.DOM_DELTA_PAGE ? el.clientWidth : 1)
      const now = Date.now()
      const fresh = now - lastEvent > 150 || direction !== lastDirection // a new run of events: it starts from rest
      if (fresh) { armed = true; previous = 0 }
      const dt = fresh ? 16 : Math.max(8, now - lastEvent) // a nominal frame at the start; never divide by ~0
      lastEvent = now
      lastDirection = direction
      const acceleration = (px - previous) / dt
      previous = px
      if (!armed) {
        peak = Math.max(peak, px)
        if (px < peak / 2) armed = true
        return
      }
      if (px < MIN_DELTA || acceleration < MIN_ACCELERATION || now - lastStep < STEP_DEBOUNCE) return
      armed = false
      peak = px
      lastStep = now
      step.current(direction)
    }
    el.addEventListener('carousel-step', onStep)
    el.addEventListener('touchstart', start, { passive: true })
    el.addEventListener('touchend', end)
    el.addEventListener('wheel', wheel, { passive: false })
    return () => { el.removeEventListener('carousel-step', onStep); el.removeEventListener('touchstart', start); el.removeEventListener('touchend', end); el.removeEventListener('wheel', wheel) }
  }, [sectionRef])

  const previous = items[(index - 1 + count) % count]!
  const next = items[(index + 1) % count]!
  return (
    <section ref={sectionRef} className="hero car" tabIndex={-1} data-material="tile" aria-roledescription="carousel" aria-label={`${current.resume ? 'Resume' : 'Featured'} ${current.title}`}>
      <Slide key={`${current.kind}-${current.id}`} t={current} direction={direction} />
      {count > 1 && <>
        <Preload t={previous} />
        <Preload t={next} />
        <button type="button" className="car-nav car-prev" aria-label={`Previous: ${previous.title}`} onClick={() => step.current(-1)}><span className="car-disc" data-material="control"><ChevronIcon /></span></button>
        <button type="button" className="car-nav" aria-label={`Next: ${next.title}`} onClick={() => step.current(1)}><span className="car-disc" data-material="control"><ChevronIcon /></span></button>
      </>}
    </section>
  )
}
