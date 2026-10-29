import { useLayoutEffect, useRef, type KeyboardEvent } from 'react'
import { useMagnifier } from '../hooks/useMagnifier'
import './Tabs.css'

export interface TabItem { id: string; label: string }

/** Dragging across the bar with a mouse scrubs the magnifier (see useMagnifier). */
const SLOP = 4

/** Tabs for the areas of one page: a row of text tabs that scrolls sideways when it is too wide. The page
    renders the panel and gives it `role="tabpanel"` with `id={tabPanelId(id)}`. Arrows, Home and End move. */
export const tabPanelId = (id: string) => `tabpanel-${id}`

export function Tabs({ label, tabs, value, onChange }: { label: string; tabs: TabItem[]; value: string; onChange: (id: string) => void }) {
  const place = useRef<() => void>(() => undefined)
  const tabEls = (bar: HTMLElement) => Array.from(bar.querySelectorAll<HTMLElement>('[role="tab"]'))
  const list = useRef<HTMLDivElement>(null)
  const magnifier = useMagnifier(list, {
    items: tabEls,
    prefix: 'tab',
    stretchMax: 0.1,
    current: (bar) => bar.querySelector<HTMLElement>('[aria-selected="true"]') ?? undefined,
    gesture: (event) => (event.pointerType === 'touch' ? null : { vertical: false, slop: SLOP }),
    onPick: (tab) => {
      if (tab.dataset.tab && tab.dataset.tab !== value) onChange(tab.dataset.tab)
      else place.current()
    },
    onCancel: () => place.current(),
  })
  // One capsule slides under the chosen tab, as in the phone tab bar. It is measured, so it follows
  // wrapping, fonts and resizes, and it is placed without a slide the first time.
  useLayoutEffect(() => {
    const bar = list.current
    if (!bar) return
    const place_ = () => {
      const tab = bar.querySelector<HTMLElement>('[aria-selected="true"]')
      if (!tab) return
      bar.style.setProperty('--tab-x', `${tab.offsetLeft}px`)
      bar.style.setProperty('--tab-w', `${tab.offsetWidth}px`)
      requestAnimationFrame(() => bar.setAttribute('data-ready', ''))
    }
    place.current = place_
    place_()
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(place_)
    observer?.observe(bar)
    void document.fonts?.ready.then(place_)
    return () => observer?.disconnect()
  }, [value, tabs])

  const onKeyDown = (event: KeyboardEvent) => {
    const at = tabs.findIndex((t) => t.id === value)
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: tabs.length - 1 }[event.key]
    if (to === undefined) return
    event.preventDefault()
    const next = tabs[(to + tabs.length) % tabs.length]
    if (!next) return
    onChange(next.id)
    list.current?.querySelector<HTMLElement>(`[data-tab="${next.id}"]`)?.focus()
  }

  return (
    <div className="kow-tabs" role="tablist" aria-label={label} ref={list} data-material="control"
      {...magnifier}
    >
      <span className="kow-tab-pill" aria-hidden="true" />
      {tabs.map((tab) => (
        <button
          key={tab.id}
          type="button"
          role="tab"
          data-tab={tab.id}
          id={`tab-${tab.id}`}
          aria-selected={tab.id === value}
          aria-controls={tabPanelId(tab.id)}
          tabIndex={tab.id === value ? 0 : -1}
          onClick={() => onChange(tab.id)}
          onKeyDown={onKeyDown}
        >
          {tab.label}
        </button>
      ))}
    </div>
  )
}
