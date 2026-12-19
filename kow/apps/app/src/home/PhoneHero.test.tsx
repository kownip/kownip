import { useRef } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { afterEach, expect, test, vi } from 'vitest'
import type { Title } from './model'
import { PhoneHero } from './PhoneHero'

vi.mock('./heroReady', async () => {
  const actual = await vi.importActual<typeof import('./heroReady')>('./heroReady')
  return { ...actual, heroReadyQuery: (_client: unknown, t: Title) => ({ queryKey: ['ph-test', t.id], queryFn: () => ({ detail: { overview: `About ${t.title}` } }) }) }
})
afterEach(cleanup)

const title = (id: string): Title => ({ id, title: `Show ${id}`, kind: 'series', genres: [], hue: 1, meta: '' })
const row = [title('a'), title('b')]
const onPlay = vi.fn()

function Where() { return <p data-testid="where">{useLocation().pathname}</p> }
function Hero() {
  const ref = useRef<HTMLElement>(null)
  return <PhoneHero row={row} index={0} sectionRef={ref} onIndex={() => {}} onPlay={onPlay} />
}
function setup() {
  onPlay.mockClear()
  const client = new QueryClient()
  const view = render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/']}>
        <Where />
        <Routes><Route path="*" element={<Hero />} /></Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
  const hero = view.container.querySelector<HTMLElement>('.ph-hero')!
  Object.defineProperty(hero, 'offsetWidth', { value: 400 })
  const page = hero.querySelector<HTMLElement>('.ph-page[data-current]')!
  return { hero, page }
}
const where = () => screen.getByTestId('where').textContent

test('a tap on the picture opens the title (the stretched name link takes it)', () => {
  const { page } = setup()
  // The click goes to the link's stretched ::after, which is the link itself.
  const link = page.querySelector<HTMLAnchorElement>('a.ph-name')!
  expect(link.getAttribute('href')).toBe('/title/a')
  fireEvent.click(link)
  expect(where()).toBe('/title/a')
})

test('the current page has one link and the neighbour pages keep out of the tab order', () => {
  const { hero } = setup()
  const links = hero.querySelectorAll('a')
  expect(links).toHaveLength(2)
  expect(links[1]!.tabIndex).toBe(-1)
})

test('Play does not open the title, and the overview only unfolds', async () => {
  const { page } = setup()
  fireEvent.click(within(page).getByRole('button', { name: /^Play/ }))
  expect(onPlay).toHaveBeenCalledTimes(1)
  expect(where()).toBe('/')
  const lede = await waitFor(() => { const el = page.querySelector<HTMLButtonElement>('.ph-lede'); expect(el).not.toBeNull(); return el! })
  fireEvent.click(lede)
  expect(lede).toHaveAttribute('aria-expanded', 'true')
  expect(where()).toBe('/')
})

test('the picture gets its blurred copy on the first open, and keeps it to fade out', async () => {
  const { page } = setup()
  const lede = await waitFor(() => { const el = page.querySelector<HTMLButtonElement>('.ph-lede'); expect(el).not.toBeNull(); return el! })
  expect(page.querySelector('.ph-calm')).toBeNull()
  fireEvent.click(lede)
  expect(page).toHaveAttribute('data-reading')
  const calm = page.querySelector('.ph-pic > .ph-calm')
  expect(calm).not.toBeNull()
  fireEvent.click(lede)
  expect(page).not.toHaveAttribute('data-reading')
  expect(page.querySelector('.ph-calm')).toBe(calm)
})

test('the info button opens the title once', () => {
  const { page } = setup()
  fireEvent.click(within(page).getByRole('button', { name: 'Details' }))
  expect(where()).toBe('/title/a')
})

test('a swipe does not open the title, and the track is not a link target while it turns', () => {
  const { hero, page } = setup()
  const link = page.querySelector<HTMLAnchorElement>('a.ph-name')!
  const at = (clientX: number) => ({ pointerId: 1, isPrimary: true, pointerType: 'touch', clientX, clientY: 100 })
  fireEvent.pointerDown(hero, at(300))
  fireEvent.pointerMove(hero, at(250))
  fireEvent.pointerMove(hero, at(100))
  expect(hero).toHaveAttribute('data-hero-dragging')
  fireEvent.pointerUp(hero, at(100))
  expect(hero).toHaveAttribute('data-hero-turning')
  fireEvent.click(link)
  expect(where()).toBe('/')
})
