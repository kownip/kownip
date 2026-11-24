// The Home hero at phone width. One track holds the previous, the current and the next page, each complete (backdrop,
// clear art, facts, buttons). The track follows the finger and slides as one piece, so no page fades out, fades in
// or mounts again during a swipe or an auto-advance. Each page reads its own details: a page shows its title text and
// buttons at once, and the backdrop, the clear art and the overview fill in where they are when they arrive.
import { useCallback, useEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { Link, useNavigate } from 'react-router'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HeroButton, HeroIconButton, InfoIcon, MoreIcon, PlayIcon, mockMessage, useToast } from '@kow/shared'
import { art, type Title } from './mock'
import { heroReadyQuery } from './heroReady'
import { useHeroSwipe } from './heroSwipe'
import { useBackdropScroll } from '../phone/backdropScroll'
import './PhoneHero.css'

/** How long a page shows before the next one turns in (ms). */
export const HERO_AUTO_MS = 8000

const reducedMotion = () => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false

/** The pages the track holds around `index`: the neighbours, and the first page after the last one (for the
    auto-advance, which wraps; a swipe stops at the ends). Each title is in the list once. */
export function trackPages(row: readonly Title[], index: number): { pages: { t: Title; wrap?: boolean }[]; slot: number } {
  const pages: { t: Title; wrap?: boolean }[] = []
  if (index > 0) pages.push({ t: row[index - 1]! })
  const slot = pages.length
  pages.push({ t: row[index]! })
  if (index < row.length - 1) pages.push({ t: row[index + 1]! })
  else if (row.length > 2) pages.push({ t: row[0]!, wrap: true })
  return { pages, slot }
}

/** Which way the auto-advance turns from `index`: forward, except from the last page of two, where the first page
    is the previous one. */
export function autoDirection(length: number, index: number): 1 | -1 {
  return length === 2 && index === 1 ? -1 : 1
}

export function PhoneHero({ row, index, sectionRef, onIndex, onPlay }: {
  row: readonly Title[]
  index: number
  sectionRef: RefObject<HTMLElement | null>
  onIndex: (index: number) => void
  onPlay: (t: Title) => void
}) {
  const current = row[index]!
  const { pages, slot } = trackPages(row, index)
  const live = useRef({ row, index, onIndex })
  useEffect(() => { live.current = { row, index, onIndex } })
  const [held, setHeld] = useState(false)
  const swipeable = row.length > 1

  const step = useCallback((direction: number) => {
    const { row: r, index: i, onIndex: go } = live.current
    sectionRef.current?.removeAttribute('data-wrapping')
    go((i + direction + r.length) % r.length)
  }, [sectionRef])
  const turn = useHeroSwipe(sectionRef, {
    enabled: swipeable,
    hasPrevious: index > 0,
    hasNext: index < row.length - 1,
    pageKey: `${current.kind}:${current.id}`,
    onStep: step,
    onHold: setHeld,
  })
  useBackdropScroll(sectionRef, true)

  // The auto-advance: the same track and the same slide as a swipe. Off while a finger is down and under reduced motion.
  useEffect(() => {
    if (!swipeable || held || reducedMotion()) return
    const timer = window.setTimeout(() => {
      const direction = autoDirection(row.length, index)
      if (direction === 1 && index === row.length - 1) sectionRef.current?.setAttribute('data-wrapping', '')
      turn(direction)
    }, HERO_AUTO_MS)
    return () => window.clearTimeout(timer)
  }, [swipeable, held, index, row.length, turn, sectionRef])

  return (
    <section ref={sectionRef} className="hero ph-hero" tabIndex={-1} aria-roledescription="carousel" aria-label={`${current.resume ? 'Resume' : 'Featured'} ${current.title}`}>
      <div className="ph-track" style={{ '--ph-slot': slot } as CSSProperties}>
        {pages.map((p, i) => <Page key={`${p.t.kind}:${p.t.id}`} t={p.t} current={i === slot} wrap={p.wrap} onPlay={onPlay} />)}
      </div>
      {row.length > 1 && (
        <div className="hm-pages ph-pages" aria-hidden="true">
          {row.map((t, i) => <i key={`${t.kind}:${t.id}`} data-on={i === index || undefined} />)}
        </div>
      )}
    </section>
  )
}

function Page({ t, current, wrap, onPlay }: { t: Title; current: boolean; wrap?: boolean; onPlay: (t: Title) => void }) {
  const client = useQueryClient()
  const navigate = useNavigate()
  const toast = useToast()
  // Neighbours read theirs too, so they are ready before they slide in.
  const { data: ready } = useQuery(heroReadyQuery(client, t))
  const r = t.resume
  const facts = [r?.label, t.year || undefined, t.genres.join(', ') || undefined].filter(Boolean).join(' · ')
  const overview = ready?.detail?.overview
  const [logoFailed, setLogoFailed] = useState(false)
  const logo = ready?.logo && !logoFailed ? ready.logo : undefined
  const backdrop = ready?.backdrop ? `url("${ready.backdrop}")` : art(t, true)
  const Heading = current ? 'h1' : 'p'
  return (
    <div className="ph-page" data-current={current || undefined} data-wrap={wrap || undefined} aria-hidden={!current || undefined} inert={!current}>
      <div className="ph-art" style={{ backgroundImage: backdrop }} aria-hidden="true"><div className="ph-scrim" /></div>
      <div className="ph-copy">
        <Link className="ph-name" to={`/title/${t.id}`} tabIndex={current ? undefined : -1}>
          <Heading className="ph-name-box">
            {logo ? <img className="ph-logo" src={logo} alt={t.title} draggable={false} onError={() => setLogoFailed(true)} /> : <span className="ph-name-text">{t.title}</span>}
          </Heading>
        </Link>
        {facts && <p className="ph-facts">{facts}</p>}
        {overview && <p className="ph-lede">{overview}</p>}
        <div className="ph-actions">
          {t.playable !== false && (
            <HeroButton primary data-hero-play onClick={() => onPlay(t)}>
              <PlayIcon />{r ? `Resume${r.label ? ` ${r.label}` : ''}` : 'Play'}
            </HeroButton>
          )}
          <HeroIconButton label="Details" data-hero-details onClick={() => void navigate(`/title/${t.id}`)}><InfoIcon /></HeroIconButton>
          <HeroIconButton label="More actions" onClick={() => toast(mockMessage('More actions'))}><MoreIcon /></HeroIconButton>
        </div>
      </div>
    </div>
  )
}
