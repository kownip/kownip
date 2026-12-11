import { scrollBehavior } from '@kow/shared'
import type { KeyboardEvent } from 'react'

const controls = 'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), li.poster-card[tabindex="0"], [tabindex]:not([tabindex="-1"])'

/** Move through the library's visible controls in the direction they appear on screen. */
export function libraryArrowNavigation(event: KeyboardEvent<HTMLDivElement>) {
  if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.nativeEvent.isComposing) return
  if (!['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(event.key)) return
  const target = event.target
  if (!(target instanceof HTMLElement) || target.matches('textarea, select, [contenteditable]:not([contenteditable="false"])') || target.closest('[role="menu"], [role="dialog"], dialog, [aria-expanded="true"][aria-haspopup]')) return
  if (target instanceof HTMLInputElement) {
    if (!target.closest('.lp-tools')) return
    if (event.key === 'ArrowLeft' && (target.selectionStart !== 0 || target.selectionEnd !== 0)) return
    if (event.key === 'ArrowRight' && (target.selectionStart !== target.value.length || target.selectionEnd !== target.value.length)) return
  }
  const current = target.closest<HTMLElement>(controls)
  if (!current || !event.currentTarget.contains(current)) return
  const rect = current.getBoundingClientRect()
  const horizontal = event.key === 'ArrowLeft' || event.key === 'ArrowRight'
  const direction = event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? -1 : 1
  const centerX = (rect.left + rect.right) / 2, centerY = (rect.top + rect.bottom) / 2
  const candidates = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(controls))
    .filter((el) => el !== current && !el.closest('.lp-card-more, [hidden], [inert], [aria-hidden="true"], [role="menu"], [role="dialog"], dialog') && el.getClientRects().length > 0)
    .map((el) => {
      const r = el.getBoundingClientRect()
      const dx = (r.left + r.right) / 2 - centerX, dy = (r.top + r.bottom) / 2 - centerY
      const forward = (horizontal ? dx : dy) * direction
      const cross = Math.abs(horizontal ? dy : dx)
      const aligned = horizontal ? r.top < rect.bottom && r.bottom > rect.top : r.left < rect.right && r.right > rect.left
      return { el, forward, aligned, score: forward + cross * 2 }
    })
    .filter((item) => item.forward > 1 && (!horizontal || item.aligned))
    .sort((a, b) => Number(b.aligned) - Number(a.aligned) || a.score - b.score)
  let next = candidates[0]?.el
  if (!next && event.key === 'ArrowLeft') {
    const rail = event.currentTarget.closest('.app')?.querySelector<HTMLElement>('.side-rail')
    next = rail?.querySelector<HTMLElement>('.side-rail-sub a[aria-current="page"]') ?? rail?.querySelector<HTMLElement>('a[data-to][aria-current="page"]') ?? undefined
  }
  if (!next) return
  event.preventDefault()
  next.focus({ preventScroll: true })
  next.scrollIntoView?.({ behavior: scrollBehavior(), block: 'nearest', inline: 'nearest' })
}
