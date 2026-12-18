import { useLayoutEffect, useRef, type KeyboardEvent, type ReactNode } from 'react'
import { placeOn, scrollBehavior, useMagnifier } from '@kow/shared'
import './LineTabs.css'

/** `count`: a number after the label while it is above zero (the open warnings of a downloader), as the shared Tabs show it. */
export interface LineTab { id: string; label: string; count?: number }

/** Dragging across the bar with a mouse scrubs the magnifier (see useMagnifier). */
const SLOP = 4

/** The width of the fade at an edge that hides tabs (--space-lg in LineTabs.css). */
const FADE = 24

/** The ids that tie a tab to its panel. The page gives its panel `role="tabpanel"`, `id={panel}` and
    `aria-labelledby={tab}`. */
export const lineTabIds = (prefix: string, id: string) => ({ tab: `${prefix}-tab-${id}`, panel: `${prefix}-panel-${id}` })

/** Tabs that switch the view of a page of data (Insights): text tabs on a hairline, with a line under the open tab.
    They are not the capsule tabs of a settings page, so the page does not read as settings.
    - Arrows, Home and End move the focus and do not choose (manual activation, as in the shared Tabs); Enter or Space
      chooses.
    - Press and drag across the bar with a mouse and the line becomes the magnifier's lens (useMagnifier); letting go
      chooses the tab under it.
    - When the tabs do not fit, the bar scrolls sideways, the edges that hide tabs fade out, and the open tab is kept
      in view. */
export function LineTabs({ label, prefix, tabs, value, onChange, end }: {
  label: string
  /** Prefix of the tab and panel ids (lineTabIds). */
  prefix: string
  tabs: LineTab[]
  value: string
  onChange: (id: string) => void
  /** A page's own control at the far right of the bar, on the same hairline (Releases' Reset all). Null while there is
      none; leave it out on a page that never has one. */
  end?: ReactNode
}) {
  const bar = useRef<HTMLDivElement>(null)
  const place = useRef<() => void>(() => undefined)
  const tabEls = (el: HTMLElement) => Array.from(el.querySelectorAll<HTMLElement>('[role="tab"]'))
  const magnifier = useMagnifier(bar, {
    items: tabEls,
    prefix: 'lt',
    stretchMax: 0.1,
    current: (el) => el.querySelector<HTMLElement>('[aria-selected="true"]') ?? undefined,
    gesture: (event) => (event.pointerType === 'touch' ? null : { vertical: false, slop: SLOP }),
    onPick: (tab) => {
      if (tab.dataset.tab && tab.dataset.tab !== value) onChange(tab.dataset.tab)
      else place.current()
    },
    onCancel: () => place.current(),
  })

  // The line rests under the open tab. It is measured, so it follows fonts and resizes; the first placement does not
  // slide. The edges that hide tabs are marked for the fade, and the open tab is scrolled into view.
  useLayoutEffect(() => {
    const el = bar.current
    if (!el) return
    const edges = () => {
      const start = el.scrollLeft > 1
      const end = el.scrollLeft + el.clientWidth < el.scrollWidth - 1
      el.toggleAttribute('data-edge-start', start)
      el.toggleAttribute('data-edge-end', end)
    }
    place.current = () => {
      const tab = el.querySelector<HTMLElement>('[aria-selected="true"]')
      if (!tab || el.hasAttribute('data-scrub')) return
      placeOn(el, 'lt', tab)
      edges()
    }
    place.current()
    const tab = el.querySelector<HTMLElement>('[aria-selected="true"]')
    if (tab && (tab.offsetLeft < el.scrollLeft + FADE || tab.offsetLeft + tab.offsetWidth > el.scrollLeft + el.clientWidth - FADE)) {
      el.scrollTo?.({ left: tab.offsetLeft - (el.clientWidth - tab.offsetWidth) / 2, behavior: scrollBehavior() })
    }
    const ready = requestAnimationFrame(() => el.setAttribute('data-ready', ''))
    el.addEventListener('scroll', edges, { passive: true })
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(() => place.current())
    observer?.observe(el)
    void document.fonts?.ready.then(() => place.current())
    return () => {
      cancelAnimationFrame(ready)
      el.removeEventListener('scroll', edges)
      observer?.disconnect()
    }
  }, [value, tabs])

  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    const at = tabs.findIndex((t) => t.id === event.currentTarget.dataset.tab)
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: tabs.length - 1 }[event.key]
    const next = to === undefined ? undefined : tabs[to]
    if (!next) return
    event.preventDefault()
    bar.current?.querySelector<HTMLElement>(`[data-tab="${CSS.escape(next.id)}"]`)?.focus()
  }

  const strip = (
    <div className="line-tabs" role="tablist" aria-label={label} ref={bar} {...magnifier}>
      {tabs.map((tab) => {
        const ids = lineTabIds(prefix, tab.id)
        return (
          <button
            key={tab.id}
            type="button"
            role="tab"
            data-tab={tab.id}
            id={ids.tab}
            aria-selected={tab.id === value}
            aria-controls={ids.panel}
            tabIndex={tab.id === value ? 0 : -1}
            onClick={() => onChange(tab.id)}
            onKeyDown={onKeyDown}
          >
            {tab.label}
            {!!tab.count && <span className="kow-tab-count">{tab.count}</span>}
          </button>
        )
      })}
      <span className="line-tabs-mark" aria-hidden="true" />
    </div>
  )
  // A page that passes `end` always gets the row, even while its control is not there yet, so the bar is not drawn
  // again (and its line does not jump) when the control appears.
  return end !== undefined ? <div className="line-tabs-row">{strip}<div className="line-tabs-end">{end}</div></div> : strip
}
