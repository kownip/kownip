import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, render, screen, within } from '@testing-library/react'
import { MarkedText, SETTINGS_FADE_MS, SettingsArea, SettingsEmpty, SettingsGroup, SettingsRow, SettingsSection } from './Settings'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

/** matchMedia that answers `reduce` for reduced motion and false for everything else. */
const motion = (reduce: boolean) =>
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: reduce && query.includes('reduce'), addEventListener: vi.fn(), removeEventListener: vi.fn() })))

test('a row marks its setting, shows its tag and tone, and draws the control with a Saved stamp', () => {
  render(
    <ul>
      <SettingsRow id="sub-style" name="Subtitle style" nameId="n1" desc="How subtitles look." tag="Coming soon" tone="planned" meta={<code>KEY</code>} saved={false}>
        <button type="button">Change</button>
      </SettingsRow>
    </ul>,
  )
  const row = screen.getByRole('listitem')
  expect(row).toHaveAttribute('data-setting', 'sub-style')
  expect(row).toHaveAttribute('data-tone', 'planned')
  expect(within(row).getByText('Coming soon')).toHaveClass('kow-set-tag')
  expect(within(row).getByText('Subtitle style')).toHaveAttribute('id', 'n1')
  expect(within(row).getByText('How subtitles look.')).toHaveClass('kow-set-desc')
  expect(within(row).getByText('KEY').parentElement).toHaveClass('kow-set-meta')
  expect(within(row).getByRole('status')).toHaveTextContent('')
  expect(within(row).getByRole('button', { name: 'Change' }).parentElement).toHaveClass('kow-set-control')
})

test('a row with no control, tag or tone draws none of them', () => {
  render(<ul><SettingsRow name="Passkeys" desc="On" /></ul>)
  const row = screen.getByRole('listitem')
  expect(row).not.toHaveAttribute('data-setting')
  expect(row).not.toHaveAttribute('data-tone')
  expect(row.querySelector('.kow-set-control, .kow-set-tag, .kow-set-meta')).toBeNull()
  expect(screen.queryByRole('status')).toBeNull()
})

test('a row shows its error as an alert and Saved when saved', () => {
  render(<ul><SettingsRow name="Port" error="Not a number." saved><input aria-label="Port" /></SettingsRow></ul>)
  expect(screen.getByRole('alert')).toHaveTextContent('Not a number.')
  expect(screen.getByRole('status')).toHaveTextContent('Saved')
})

test('marked text turns **bold** and _italic_ into strong and em', () => {
  const { container } = render(<MarkedText text={'Use **Large** for _far_ screens.\nNext line.'} />)
  expect(container.querySelector('strong')).toHaveTextContent('Large')
  expect(container.querySelector('em')).toHaveTextContent('far')
  expect(container.firstChild).toHaveClass('kow-set-marked')
  expect(container.textContent).toBe('Use Large for far screens.\nNext line.')
})

test('a section is an intro beside a body; a group is a heading over a labelled list of rows', () => {
  render(
    <SettingsSection title="Swipe actions" about="What a swipe does." lead={<p>Preview</p>} note={<p>Note</p>} data-x="1">
      <SettingsGroup title="Swipe left" label="Left swipes">
        <SettingsRow name="Short swipe" />
      </SettingsGroup>
      <SettingsEmpty>Nothing here.</SettingsEmpty>
    </SettingsSection>,
  )
  const section = document.querySelector('section.kow-set-section')!
  expect(section).toHaveAttribute('data-x', '1')
  expect(Array.from(section.children).map((c) => c.className)).toEqual(['kow-set-lead', 'kow-set-intro', 'kow-set-body'])
  const intro = section.querySelector('.kow-set-intro')!
  expect(within(intro as HTMLElement).getByRole('heading', { level: 2, name: 'Swipe actions' })).toBeInTheDocument()
  expect(intro.textContent).toBe('Swipe actionsWhat a swipe does.Note')
  expect(screen.getByRole('heading', { level: 3, name: 'Swipe left' })).toHaveClass('kow-set-group-title')
  expect(within(screen.getByRole('list', { name: 'Left swipes' })).getByText('Short swipe')).toBeInTheDocument()
  expect(screen.getByText('Nothing here.')).toHaveClass('kow-set-empty')
})

test('an area with a tab is that tab\'s tabpanel', () => {
  render(<SettingsArea area="video" tab="video">{(a) => <p>{a}</p>}</SettingsArea>)
  const panel = screen.getByRole('tabpanel')
  expect(panel).toHaveAttribute('id', 'tabpanel-video')
  expect(panel).toHaveAttribute('aria-labelledby', 'tab-video')
  render(<SettingsArea area="general">{() => <p>General</p>}</SettingsArea>)
  expect(screen.getAllByRole('tabpanel')).toHaveLength(1)
})

test('a new area: the old body fades out, then the new one is drawn; a newer choice restarts the wait', () => {
  motion(false)
  vi.useFakeTimers()
  const draw = (area: string) => <SettingsArea area={area}>{(a) => <p>Body {a}</p>}</SettingsArea>
  const { rerender, container } = render(draw('a'))
  const fade = container.querySelector('.kow-set-fade')!
  expect(fade).not.toHaveAttribute('data-leaving')
  rerender(draw('b'))
  expect(fade).toHaveAttribute('data-leaving')
  expect(screen.getByText('Body a')).toBeInTheDocument()
  act(() => { vi.advanceTimersByTime(SETTINGS_FADE_MS - 50) })
  rerender(draw('c'))
  act(() => { vi.advanceTimersByTime(SETTINGS_FADE_MS - 50) })
  expect(screen.getByText('Body a')).toBeInTheDocument()
  act(() => { vi.advanceTimersByTime(50) })
  expect(screen.getByText('Body c')).toBeInTheDocument()
  expect(screen.queryByText('Body b')).toBeNull()
  expect(fade).not.toHaveAttribute('data-leaving')
})

test('with reduced motion the new area is drawn at once', () => {
  motion(true)
  const draw = (area: string) => <SettingsArea area={area}>{(a) => <p>Body {a}</p>}</SettingsArea>
  const { rerender, container } = render(draw('a'))
  rerender(draw('b'))
  expect(screen.getByText('Body b')).toBeInTheDocument()
  expect(container.querySelector('.kow-set-fade')).not.toHaveAttribute('data-leaving')
})
