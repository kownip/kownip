import { afterEach, describe, expect, it, vi } from 'vitest'
import { animateHistory } from './slide'

const popped = () => new Promise<void>((resolve) => window.addEventListener('popstate', () => setTimeout(resolve, 0), { once: true }))

describe('animateHistory', () => {
  afterEach(() => { delete (document as { startViewTransition?: unknown }).startViewTransition })

  it('replays a back move between preferences and admin with a fade, not a slide', async () => {
    const seen: (string | undefined)[] = []
    const start = vi.fn((cb: () => void) => { seen.push(document.documentElement.dataset.slide); cb(); return { finished: Promise.resolve() } })
    Object.assign(document, { startViewTransition: start })
    history.pushState(null, '', '#/preferences')
    animateHistory()
    const router = vi.fn()
    window.addEventListener('popstate', router)
    history.pushState(null, '', '#/admin/dashboard')
    const done = popped()
    history.back()
    await done
    await vi.waitFor(() => expect(router).toHaveBeenCalledTimes(1))
    expect(start).not.toHaveBeenCalled()
    expect(seen).toEqual([])
    window.removeEventListener('popstate', router)
  })

  it('leaves a move outside the shell pages alone', async () => {
    const start = vi.fn()
    Object.assign(document, { startViewTransition: start })
    history.pushState(null, '', '#/title/t1')
    history.pushState(null, '', '#/preferences')
    const router = vi.fn()
    window.addEventListener('popstate', router)
    const done = popped()
    history.back()
    await done
    expect(start).not.toHaveBeenCalled()
    expect(router).toHaveBeenCalledTimes(1)
    window.removeEventListener('popstate', router)
  })
})
