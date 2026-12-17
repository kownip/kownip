import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { InfoIcon, ScanIcon, isKeyboardInput, useAuth, scrollBehavior, reducedMotion, type MenuEntry } from '@kow/shared'
import { seriesResumeQuery } from '../../queries/titles'
import { type Progress } from '../playback'
import { useSeriesMonitoring } from '../Monitoring'
import { episodeActivity, useAcquisitionActions, useImportRefresh, useTitleAcquisition } from '../acquisition'
import { ChipCount, OverviewStrip, segmentLabel, segmentState, type SeasonCount } from '../AcquisitionStatus'
import { usePhoneLayout } from '../../phone/PhoneChrome'
import { mainFile } from '../titleMore'
import { SegmentsDialog } from '../SegmentsDialog'
import { type SwipeChoices } from '../SwipeRow'
import { useSwipes, type SwipeSlot } from '../swipeActions'
import { type Episode, type EpisodeListItem, type OwnedEpisode, type Play, type RowMonitor, type Season, type Series, episodeEyebrow, episodeKey, episodePlace, isOwned, seasonName } from './model'
import { useEpisodeSearches } from './episodeSearches'
import { useListAfterPage, useListedSeasons, useSeriesGuide, useWatchedToggle } from './hooks'
import { EpisodeDetails, SeasonDetails, episodeLinks, seasonCurrent } from './EpisodeDetails'
import { EpisodeSheet, PhoneEpisodeRow, SWIPE_KEYS, episodeSwipe } from './PhoneEpisode'
import { EpisodeRow, MissingRow, revealRow } from './EpisodeRow'

let returningEpisode: { seriesId: string; season: number; episodeId: string } | undefined

/** The list position where a row rests: near the top, with the episode before it showing above. */
const restTop = (row: HTMLElement) => {
  const before = row.previousElementSibling
  return before instanceof HTMLElement ? Math.max(0, before.offsetTop - 12) : 0
}

/** Season chips directly above a scrolling episode list. The list opens with the episode to watch near the top
    and fades before its top and bottom edges. */
export function SeasonList({ series, progress, progressPending, play, onCurrent, focus, reveal, fillViewport, overview }: {
  series: Series; progress: Map<string, Progress>; progressPending: boolean; play: Play
  onCurrent: (ep: OwnedEpisode, season: Season) => void; focus?: Episode
  /** Scroll the page down to the episode once the list is ready (arriving from Continue watching or an episode link). */
  reveal?: boolean
  fillViewport: boolean
  /** The Download overview strip under the chips: shown or not, and the switch (its × turns it off). */
  overview?: { shown: boolean; setShown: (on: boolean) => void }
}) {
  const guide = useSeriesGuide(series.id)
  const listed = useListedSeasons(series)
  const { state: auth } = useAuth()
  const admin = auth.status === 'signedIn' && auth.user.is_admin
  const acquisition = useTitleAcquisition(series.id)
  const justAdded = useImportRefresh(series.id, acquisition.data)
  const acqActions = useAcquisitionActions(series.id)
  const acqItems = acquisition.data?.items ?? []
  /** What moss does to fetch (or upgrade) an episode, or null. */
  const activityOf = (e: EpisodeListItem) => episodeActivity(acqItems, e.season_number, e.number, isOwned(e))
  /** A season's chip count: held, all aired ones, and on the way. Undefined until the guide arrives. */
  const countOf = (n: number): SeasonCount | undefined => {
    if (!guide.data) return undefined
    const eps = guide.data.items.filter((e) => e.season_number === n && e.availability !== 'unaired')
    return { owned: eps.filter(isOwned).length, total: eps.length, coming: eps.filter((e) => !isOwned(e) && activityOf(e)).length }
  }
  const monitoring = useSeriesMonitoring(series.id)
  const searches = useEpisodeSearches(series, monitoring)
  /** The episode whose Intro and credits dialog is open. */
  const [segmentsOf, setSegmentsOf] = useState<EpisodeListItem>()
  /** An administrator's entries for an episode: the searches, then Intro and credits when the episode has a file. */
  const adminEntries = (e: EpisodeListItem): MenuEntry[] => [
    ...searches.entries(e),
    ...(admin && isOwned(e) && mainFile(e.files) ? [{ label: 'Intro and credits…', icon: <ScanIcon />, onSelect: () => setSegmentsOf(e) }] : []),
  ]
  const swipeSettings = useSwipes()
  const toggleWatched = useWatchedToggle()
  /** An administrator's dimming for a row; nothing for anyone else. */
  const monitorOf = (e: EpisodeListItem): RowMonitor | undefined =>
    monitoring.on ? { unmonitored: !monitoring.wanted(e.season_number, e.number) } : undefined
  // Until the guide arrives the chips come from the seasons the series itself lists; specials go last, as moss orders them.
  const seasons: Season[] = guide.data?.seasons ?? listed.toSorted((a, b) => (a.number || Infinity) - (b.number || Infinity))
  const resume = useQuery(seriesResumeQuery(series.id))
  const numberOf = (seasonId: string | undefined) => series.seasons.find((s) => s.id === seasonId)?.number
  const resumeSeason = numberOf(resume.data?.items.find((i) => i.next_episode?.series_id === series.id)?.next_episode?.season_id)
  const [chosen, setChosen] = useState<number | undefined>(() => returningEpisode?.seriesId === series.id ? returningEpisode.season : undefined)
  const [seasonDirection, setSeasonDirection] = useState<-1 | 0 | 1>(0)
  const season = seasons.find((s) => s.number === (chosen ?? numberOf(focus?.season_id) ?? resumeSeason)) ?? seasons.find((s) => s.number > 0) ?? seasons[0]
  const items = (guide.data?.items ?? []).filter((e) => e.season_number === season?.number)
  const settled = !!guide.data && !progressPending
  // The episode to watch: one part way through, else the first not yet watched, else the first. One the server lacks cannot be it.
  const current = seasonCurrent(items, progress)
  const [picked, setPicked] = useState<{ season?: number; id: string }>()
  const selectedId = picked && picked.season === season?.number ? picked.id : (numberOf(focus?.season_id) === season?.number ? focus?.id : undefined) ?? current?.id
  /** The key of the episode whose details are open: its id, or "season-number" for one the server does not hold. */
  const [details, setDetails] = useState<string>()
  /** The number of the season whose details are open (from the info button on its chip). */
  const [seasonInfo, setSeasonInfo] = useState<number>()
  const phone = usePhoneLayout()
  const [sheet, setSheet] = useState<EpisodeListItem>()
  const scroller = useRef<HTMLUListElement>(null)
  const stopFollowing = useRef<() => void>(() => {})
  const placed = useRef<number | undefined>(undefined)
  const revealed = useRef(false)
  // Switching season empties the list until the new episodes arrive; holding its last height keeps the page from
  // getting shorter, which would pull the scroll position up.
  const [held, setHeld] = useState(0)

  useEffect(() => () => stopFollowing.current(), [])
  // The list is keyed by season, so a new season is a new element.
  useListAfterPage(scroller, !fillViewport && !phone, season?.number)

  /** A phone row's swipes, from the settings: Play and Play from beginning play as the episode's sheet does. */
  const swipesOf = (e: EpisodeListItem): SwipeChoices => {
    const p = isOwned(e) ? progress.get(e.id) : undefined
    const auto = searches.entries(e)[0]
    const act = {
      start: (at: number) => {
        if (!isOwned(e) || !season) return
        play(e.id, at, e.title || `Episode ${e.number}`, episodeEyebrow(series.title, season, e), () => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: e.id } })
      },
      toggleWatched: () => { if (isOwned(e)) toggleWatched(e.id, p, (e.runtime_s ?? 0) * 1000, e.series_id) },
      search: auto && auto !== 'separator' && 'onSelect' in auto ? auto.onSelect : undefined,
    }
    const out: SwipeChoices = {}
    for (const slot of Object.keys(SWIPE_KEYS) as SwipeSlot[]) out[SWIPE_KEYS[slot]] = episodeSwipe(swipeSettings[slot], e, p, act)
    return out
  }

  // Reveal a restored episode after returning from playback.
  const keepFocusedVisible = () => {
    const list = scroller.current
    const active = document.activeElement
    const row = active instanceof Element ? active.closest<HTMLElement>('.td-ep') : null
    if (!list || !row || !list.contains(row)) return
    revealRow(row)
  }

  // One scroll loop follows the changing geometry instead of starting a second smooth scroll at transition end.
  // distance() says how far the list still has to scroll.
  const follow = (el: HTMLElement, row: HTMLElement, distance: () => number, instant = false) => {
    stopFollowing.current()
    let frame = 0
    let started = 0
    let previous = 0
    const stop = () => {
      cancelAnimationFrame(frame)
      window.removeEventListener('wheel', stop)
      window.removeEventListener('touchstart', stop)
      window.removeEventListener('pointerdown', stop)
      stopFollowing.current = () => {}
    }
    stopFollowing.current = stop
    window.addEventListener('wheel', stop, { passive: true })
    window.addEventListener('touchstart', stop, { passive: true })
    window.addEventListener('pointerdown', stop, { passive: true })
    const step = (time: number) => {
      if (!row.isConnected || !el.contains(document.activeElement)) return stop()
      if (!started) { started = time; previous = time }
      const delta = distance()
      const fraction = instant ? 1 : 1 - Math.exp(-Math.max(1, time - previous) / 85)
      previous = time
      if (Math.abs(delta) > 0.5) el.scrollTop += delta * fraction
      if (time - started < 500 || (Math.abs(delta) > 1 && time - started < 1500)) frame = requestAnimationFrame(step)
      else stop()
    }
    frame = requestAnimationFrame(step)
  }

  // Follow the expanding keyboard selection only while it crosses the list's visible edges (inside its fades).
  const followFocused = () => {
    const el = scroller.current
    const active = document.activeElement
    const row = active instanceof Element ? active.closest<HTMLElement>('.td-ep') : null
    if (!row || !el) return
    const listBox = el.getBoundingClientRect()
    const rowBox = row.getBoundingClientRect()
    const pageDelta = rowBox.top < 0 ? Math.min(0, Math.max(rowBox.top, listBox.top)) : rowBox.bottom > window.innerHeight ? Math.max(0, Math.min(rowBox.bottom, listBox.bottom) - window.innerHeight) : 0
    if (pageDelta) window.scrollBy({ top: pageDelta, behavior: scrollBehavior() })
    follow(el, row, () => {
      // The list's scroll padding holds its edge fades plus a margin, so the row stops clear of the fades.
      const bounds = el.getBoundingClientRect()
      const item = row.getBoundingClientRect()
      const pad = getComputedStyle(el)
      const top = bounds.top + (parseFloat(pad.scrollPaddingTop) || 0)
      const bottom = bounds.bottom - (parseFloat(pad.scrollPaddingBottom) || 0)
      return item.top < top ? item.top - top : item.bottom > bottom ? Math.min(item.bottom - bottom, item.top - top) : 0
    }, reducedMotion())
  }

  const select = (id: string) => {
    if (!season) return
    stopFollowing.current()
    setPicked({ season: season.number, id })
    const row = [...(scroller.current?.querySelectorAll<HTMLElement>('[data-ep]') ?? [])].find((item) => item.dataset.ep === id)
    row?.querySelector<HTMLElement>('.td-pick')?.focus({ preventScroll: true })
    return row
  }

  /** A click on a row selects it and brings it to its resting place, with the season chips under the bar. */
  const pick = (id: string) => {
    const row = select(id)
    const el = scroller.current
    if (!row || !el) return
    const instant = reducedMotion()
    // With the hero folded the chips already rest there, and only the list scrolls.
    el.closest('.td:not([data-hero-collapsed])')?.querySelector('.td-lhead')?.scrollIntoView?.({ block: 'start', behavior: scrollBehavior() })
    follow(el, row, () => Math.min(restTop(row), el.scrollHeight - el.clientHeight) - el.scrollTop, instant)
  }

  useEffect(() => { if (settled && current && season) onCurrent(current, season) }, [settled, current, season, onCurrent])

  useLayoutEffect(() => {
    const el = scroller.current
    if (!el || !settled) return
    if (returningEpisode?.seriesId === series.id && returningEpisode.season === season?.number) {
      const row = [...el.querySelectorAll<HTMLElement>('[data-ep]')].find((item) => item.dataset.ep === returningEpisode?.episodeId)
      const pick = row?.querySelector<HTMLElement>('.td-pick')
      if (pick) {
        const episodeId = returningEpisode.episodeId
        requestAnimationFrame(() => {
          const currentRow = [...(scroller.current?.querySelectorAll<HTMLElement>('[data-ep]') ?? [])].find((item) => item.dataset.ep === episodeId)
          const currentPick = currentRow?.querySelector<HTMLElement>('.td-pick')
          if (!currentPick?.isConnected || returningEpisode?.episodeId !== episodeId) return
          currentPick.focus({ preventScroll: true })
          returningEpisode = undefined
          keepFocusedVisible()
        })
      }
    }
    const row = selectedId ? el.querySelector<HTMLElement>(`[data-ep="${selectedId}"]`) : null
    if (placed.current !== season?.number) { // once per season: the row to watch starts at its resting place
      placed.current = season?.number
      el.scrollTop = row ? restTop(row) : 0
    }
    if (reveal && focus && row && !revealed.current) {
      revealed.current = true
      requestAnimationFrame(() => {
        el.closest('.td:not([data-hero-collapsed])')?.querySelector('.td-lhead')?.scrollIntoView?.({ block: 'start', behavior: scrollBehavior() })
        el.scrollTop = restTop(row)
      })
    }
    const set = () => {
      const first = el.querySelector<HTMLElement>('[data-ep]')
      el.toggleAttribute('data-top', el.scrollTop > (first?.offsetTop ?? 0) + 4)
      el.toggleAttribute('data-end', el.scrollTop + el.clientHeight < el.scrollHeight - 4)
    }
    set()
    el.addEventListener('scroll', set, { passive: true })
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(set)
    watch?.observe(el)
    return () => { watch?.disconnect(); el.removeEventListener('scroll', set) }
  }, [settled, season?.number, selectedId, reveal, focus, series.id])

  if (!season) return null
  const chooseSeason = (n: number) => {
    if (n === season.number) return
    setHeld(scroller.current?.offsetHeight ?? 0); setSeasonDirection(n < season.number ? -1 : 1); setChosen(n)
  }
  // The sheet follows the list: an episode that arrives while its sheet is open turns into the owned one.
  const sheetEp = sheet && ((guide.data?.items ?? []).find((e) => e.season_number === sheet.season_number && e.number === sheet.number) ?? sheet)
  return (
    <section className="td-list" aria-label="Episodes">
      <div className="td-lhead">
        <div className="td-chips" role="group" aria-label="Season">
          {seasons.map((s) => {
            // The counts, bars and checks belong to the Download overview: they show only while it is on.
            const count = overview?.shown ? countOf(s.number) : undefined
            const on = s.number === season.number
            return (
              <span key={s.number} className="td-chip-slot" data-on={on || undefined}>
                {/* On a phone the whole chosen chip opens the season's details (the info button is a small target there). */}
                <button type="button" className={`td-chip quiet${count ? ' acq-chip' : ''}`} data-material="control" aria-pressed={on}
                  aria-label={count ? `${seasonName(s)}, ${count.owned} of ${count.total}` : undefined}
                  aria-haspopup={phone && on ? 'dialog' : undefined}
                  onClick={() => (phone && on ? setSeasonInfo(s.number) : chooseSeason(s.number))}>
                  {seasonName(s)}{count && <ChipCount count={count} />}
                </button>
                {/* The chosen chip grows an info button that opens the season's details. */}
                <button type="button" className="td-chip-info" aria-label={`About ${seasonName(s)}`} inert={!on} tabIndex={on ? undefined : -1}
                  onClick={() => setSeasonInfo(s.number)}><InfoIcon /></button>
              </span>
            )
          })}
        </div>
        <span className="td-count">{items.length} {items.length === 1 ? 'episode' : 'episodes'}</span>
      </div>
      {overview?.shown && countOf(season.number) && (
        <OverviewStrip name={seasonName(season)} count={countOf(season.number)!} compact={phone} onClose={() => overview.setShown(false)}
          segments={items.map((e) => {
            const { state, progress: share } = segmentState(isOwned(e), isOwned(e) ? null : activityOf(e))
            return { key: episodeKey(e), label: segmentLabel(e.number, e.title ?? '', state, share), state, progress: share }
          })} />
      )}
      {guide.isError && <p className="tp-error" role="alert">The episodes could not be loaded.</p>}
      <ul key={season.number} ref={scroller} className="td-scroll" data-season-transition={settled && seasonDirection ? (seasonDirection > 0 ? 'forward' : 'backward') : undefined} style={settled || fillViewport ? undefined : { minHeight: held }}>
        {phone ? items.map((e) => <PhoneEpisodeRow key={isOwned(e) ? e.id : `${e.season_number}-${e.number}`} ep={e} progress={isOwned(e) ? progress.get(e.id) : undefined} onOpen={() => setSheet(e)} monitor={monitorOf(e)} swipes={swipesOf(e)}
          acq={activityOf(e)} searching={searches.searching(e)} justAdded={justAdded(e.season_number, e.number)} />)
        : items.map((e) => !isOwned(e) ? <MissingRow key={episodeKey(e)} ep={e} eyebrow={episodeEyebrow(series.title, season, e)} monitor={monitorOf(e)} searches={searches.entries(e)} searching={searches.searching(e)} acq={activityOf(e)} admin={admin} actions={acqActions} onChoose={searches.choose(e)} selected={episodeKey(e) === selectedId} onSelect={() => pick(episodeKey(e))} onFocus={() => { stopFollowing.current(); setPicked({ season: season.number, id: episodeKey(e) }); if (isKeyboardInput()) followFocused() }} onDetails={() => setDetails(episodeKey(e))} /> : (
          <EpisodeRow key={e.id} ep={e} monitor={monitorOf(e)} adminEntries={adminEntries(e)} searching={searches.searching(e)} acq={activityOf(e)} admin={admin} actions={acqActions} justAdded={justAdded(e.season_number, e.number)} progress={progress.get(e.id)} eyebrow={episodeEyebrow(series.title, season, e)} selected={e.id === selectedId} play={play}
            onSelect={() => pick(e.id)} onFocus={() => { stopFollowing.current(); setPicked({ season: season.number, id: e.id }); if (isKeyboardInput()) followFocused() }} onDetails={() => setDetails(e.id)} rememberReturn={() => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: e.id } }} />
        ))}
      </ul>
      {phone && sheetEp && <EpisodeSheet ep={sheetEp} season={season} adminEntries={adminEntries(sheetEp)} links={(full) => episodeLinks(series, sheetEp, full)} progress={isOwned(sheetEp) ? progress.get(sheetEp.id) : undefined} eyebrow={episodeEyebrow(series.title, season, sheetEp)} play={play} onClose={() => setSheet(undefined)}
        acq={activityOf(sheetEp)} admin={admin} actions={acqActions} onChoose={searches.choose(sheetEp)}
        rememberReturn={isOwned(sheetEp) ? () => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: sheetEp.id } } : undefined} />}
      {!phone && details && items.some((e) => episodeKey(e) === details) && <EpisodeDetails items={items} current={details} onStep={(key) => { setDetails(key); select(key) }} series={series} season={season} progress={progress} play={play}
        adminEntries={adminEntries} onClose={() => setDetails(undefined)} rememberReturn={(id) => { returningEpisode = { seriesId: series.id, season: season.number, episodeId: id } }} />}
      {seasonInfo !== undefined && seasons.some((s) => s.number === seasonInfo) && (
        <SeasonDetails series={series} seasons={seasons} number={seasonInfo} episodes={guide.data?.items ?? []} progress={progress} play={play}
          onStep={(n) => { setSeasonInfo(n); chooseSeason(n) }} onClose={() => setSeasonInfo(undefined)}
          rememberReturn={(n, id) => { returningEpisode = { seriesId: series.id, season: n, episodeId: id } }} />
      )}
      {searches.dialog}
      {segmentsOf?.id && mainFile(segmentsOf.files) && (
        <SegmentsDialog series={series} onClose={() => setSegmentsOf(undefined)} episode={{
          id: segmentsOf.id, season: segmentsOf.season_number, fileId: mainFile(segmentsOf.files)!.id, fileCount: segmentsOf.files.length,
          name: [episodePlace(season, segmentsOf.number), segmentsOf.title].filter(Boolean).join(' · '),
        }} />
      )}
    </section>
  )
}
