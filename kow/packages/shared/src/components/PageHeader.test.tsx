import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { PageHeader, PageHeaderLead } from './PageHeader'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

/** A screen as wide as a phone (760px and below) or wider. */
const screenIs = (phone: boolean) =>
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: phone && query.includes('max-width: 760px'), addEventListener: vi.fn(), removeEventListener: vi.fn() })))

const head = (
  <PageHeader title="Settings" lead="All the server settings, by area." summary="Server settings." actions={<button type="button">Help</button>} phoneActions={<button type="button">Gear</button>}>
    <button type="button">Advanced</button>
  </PageHeader>
)

test('wide: the lead shows, and the controls sit at the right of the lead', () => {
  screenIs(false)
  render(head)
  expect(screen.getByRole('heading', { level: 1, name: 'Settings' }).parentElement).toHaveClass('kow-page-title')
  expect(screen.getByText('All the server settings, by area.')).toHaveClass('kow-page-lead')
  expect(screen.queryByText('Server settings.')).toBeNull()
  expect(screen.getByRole('button', { name: 'Advanced' }).parentElement).toHaveClass('kow-page-leadrow')
  expect(screen.getByRole('button', { name: 'Help' }).parentElement).toHaveClass('kow-page-title')
  expect(screen.queryByRole('button', { name: 'Gear' })).toBeNull()
})

test('phone: the summary shows, and the controls move to the title row', () => {
  screenIs(true)
  render(head)
  expect(screen.getByText('Server settings.')).toHaveClass('kow-page-lead')
  expect(screen.queryByText('All the server settings, by area.')).toBeNull()
  expect(screen.getByRole('button', { name: 'Advanced' }).parentElement).toHaveClass('kow-page-title')
  expect(screen.getByRole('button', { name: 'Gear' }).parentElement).toHaveClass('kow-page-title')
  expect(document.querySelector('.kow-page-leadrow')).toBeNull()
})

test('a lead with no summary shows at every width; with neither, nothing is drawn', () => {
  screenIs(true)
  const { container } = render(<PageHeaderLead lead="Only a lead." />)
  expect(screen.getByText('Only a lead.')).toBeInTheDocument()
  cleanup()
  render(<PageHeaderLead />)
  expect(container.querySelector('.kow-page-lead')).toBeNull()
  expect(document.querySelector('.kow-page-lead')).toBeNull()
})
