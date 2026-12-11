import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { ErrorBoundary } from './ErrorBoundary'

function Boom({ fail }: { fail: boolean }): React.ReactNode {
  if (fail) throw new Error('Cannot read properties of undefined')
  return <p>screen content</p>
}

beforeEach(() => {
  // React and the boundary both report the error; keep the test output clean.
  vi.spyOn(console, 'error').mockImplementation(() => {})
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

test('a render error shows the crash panel, not a blank page', () => {
  render(<ErrorBoundary><Boom fail /></ErrorBoundary>)
  expect(screen.getByRole('alert')).toHaveTextContent('This screen stopped working')
  // The raw message stays behind Details.
  expect(screen.getByRole('alert')).not.toHaveTextContent('Cannot read properties')
  expect(screen.getByRole('button', { name: 'Reload' })).toBeInTheDocument()
})

test('Reload reloads the page', () => {
  const reload = vi.fn()
  vi.spyOn(window, 'location', 'get').mockReturnValue({ ...window.location, reload })
  render(<ErrorBoundary><Boom fail /></ErrorBoundary>)
  fireEvent.click(screen.getByRole('button', { name: 'Reload' }))
  expect(reload).toHaveBeenCalledOnce()
})

test('a new reset key shows the children again', () => {
  const { rerender } = render(<ErrorBoundary resetKey="/title/1"><Boom fail /></ErrorBoundary>)
  expect(screen.getByRole('alert')).toBeInTheDocument()
  // The same key keeps the panel, even when the child would now render.
  rerender(<ErrorBoundary resetKey="/title/1"><Boom fail={false} /></ErrorBoundary>)
  expect(screen.getByRole('alert')).toBeInTheDocument()
  rerender(<ErrorBoundary resetKey="/library"><Boom fail={false} /></ErrorBoundary>)
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  expect(screen.getByText('screen content')).toBeInTheDocument()
})

test('a custom fallback gets the error', () => {
  render(<ErrorBoundary fallback={(e) => <p>fallback: {(e as Error).message}</p>}><Boom fail /></ErrorBoundary>)
  expect(screen.getByText('fallback: Cannot read properties of undefined')).toBeInTheDocument()
})
