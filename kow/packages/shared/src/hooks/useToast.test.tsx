import { afterEach, expect, test } from 'vitest'
import { useEffect } from 'react'
import { act, cleanup, render, screen } from '@testing-library/react'
import { ToastProvider, useToast } from './useToast'

afterEach(cleanup)

type Show = ReturnType<typeof useToast>
let inner: Show | undefined

function Grab() {
  const show = useToast()
  useEffect(() => { inner = show }, [show])
  return null
}

/** A page with its own provider, and a sheet over it with another provider. */
function Page({ sheet }: { sheet: boolean }) {
  return <ToastProvider><p>page</p>{sheet && <ToastProvider><Grab /></ToastProvider>}</ToastProvider>
}

test('a lasting toast from a closed provider shows on the page under it', () => {
  const { rerender } = render(<Page sheet />)
  const show = inner!
  rerender(<Page sheet={false} />)
  act(() => show('Kept', { lasting: true }))
  expect(screen.getByText('Kept')).toBeInTheDocument()
})

test('a lasting toast on show moves to the page under it when its provider closes; a plain toast does not', () => {
  const { rerender } = render(<Page sheet />)
  act(() => inner!('Plain'))
  rerender(<Page sheet={false} />)
  expect(screen.queryByText('Plain')).toBeNull()
  rerender(<Page sheet />)
  act(() => inner!('Kept', { lasting: true }))
  rerender(<Page sheet={false} />)
  expect(screen.getByText('Kept')).toBeInTheDocument()
})

test('a lasting toast with no provider open waits for the next one', () => {
  const { rerender } = render(<ToastProvider><Grab /></ToastProvider>)
  const show = inner!
  rerender(<></>)
  act(() => show('Later', { lasting: true }))
  expect(screen.queryByText('Later')).toBeNull()
  rerender(<ToastProvider><p>next</p></ToastProvider>)
  expect(screen.getByText('Later')).toBeInTheDocument()
})
