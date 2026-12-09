import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useEffect, useRef, useState } from 'react'
import { ConfirmDialog } from './ConfirmDialog'

afterEach(cleanup)

/** Lets a test end the pending state without moving focus away from the dialog. */
let finishPending: () => void = () => {}

function Harness() {
  const [pending, setPending] = useState(false)
  useEffect(() => {
    finishPending = () => setPending(false)
  }, [])
  return (
    <ConfirmDialog
      title="Remove 2 libraries?"
      confirmLabel="Remove 2 libraries"
      pendingLabel="Removing…"
      pending={pending}
      onConfirm={() => setPending(true)}
      onCancel={() => {}}
    >
      <p>The files on disk stay where they are.</p>
    </ConfirmDialog>
  )
}

test('after a pending confirmation ends, Tab stays inside the dialog', () => {
  render(<Harness />)
  const dialog = screen.getByRole('alertdialog', { name: 'Remove 2 libraries?' })
  const cancel = screen.getByRole('button', { name: 'Cancel' })
  const confirm = screen.getByRole('button', { name: 'Remove 2 libraries' })

  expect(dialog).toHaveFocus()
  fireEvent.click(confirm)
  expect(dialog).toHaveFocus()
  expect(confirm).toBeDisabled()

  act(() => finishPending())
  expect(dialog).toHaveFocus()

  // Focus rests on the dialog itself once the requests settle. Shift+Tab must go to the last
  // control, and Tab to the first, instead of escaping to the page behind.
  fireEvent.keyDown(dialog, { key: 'Tab', shiftKey: true })
  expect(confirm).toHaveFocus()

  fireEvent.keyDown(dialog, { key: 'Tab' })
  expect(cancel).toHaveFocus()

  dialog.focus()
  fireEvent.keyDown(dialog, { key: 'Tab' })
  expect(cancel).toHaveFocus()
})

test('the confirm button is primary by default and danger only when asked', () => {
  const { rerender } = render(
    <ConfirmDialog title="Scan Films?" confirmLabel="Scan" onConfirm={() => {}} onCancel={() => {}}>
      <p>It may take a while.</p>
    </ConfirmDialog>,
  )
  expect(screen.getByRole('button', { name: 'Scan' })).toHaveClass('primary')
  expect(screen.getByRole('button', { name: 'Scan' })).not.toHaveClass('danger')

  rerender(
    <ConfirmDialog title="Remove Films?" confirmLabel="Remove Films" tone="danger" onConfirm={() => {}} onCancel={() => {}}>
      <p>The files stay.</p>
    </ConfirmDialog>,
  )
  expect(screen.getByRole('button', { name: 'Remove Films' })).toHaveClass('danger')
})

/** A bulk remove: confirming drops the selection, which unmounts the button that opened the dialog. */
function BulkHarness({ fallback }: { fallback?: boolean }) {
  const [open, setOpen] = useState(false)
  const [gone, setGone] = useState(false)
  const returnTo = useRef<HTMLButtonElement>(null)
  return (
    <>
      <button ref={returnTo} type="button">Select all 3 libraries</button>
      {!gone && (
        <button type="button" onClick={() => setOpen(true)}>Remove 2 selected libraries</button>
      )}
      {open && (
        <ConfirmDialog
          title="Remove 2 libraries?"
          confirmLabel="Remove 2 libraries"
          tone="danger"
          returnFocus={fallback ? returnTo : undefined}
          onConfirm={() => { setGone(true); setOpen(false) }}
          onCancel={() => setOpen(false)}
        >
          <p>The files on disk stay where they are.</p>
        </ConfirmDialog>
      )}
    </>
  )
}

test('a confirm whose opener unmounted moves focus to the fallback target', () => {
  render(<BulkHarness fallback />)
  const opener = screen.getByRole('button', { name: 'Remove 2 selected libraries' })
  opener.focus()
  fireEvent.click(opener)
  fireEvent.click(screen.getByRole('button', { name: 'Remove 2 libraries' }))

  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Remove 2 selected libraries' })).toBeNull()
  expect(screen.getByRole('button', { name: 'Select all 3 libraries' })).toHaveFocus()
})

test('without a fallback, a closed dialog whose opener is gone does not steal focus', () => {
  render(<BulkHarness />)
  const opener = screen.getByRole('button', { name: 'Remove 2 selected libraries' })
  opener.focus()
  fireEvent.click(opener)
  fireEvent.click(screen.getByRole('button', { name: 'Remove 2 libraries' }))

  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(screen.getByRole('button', { name: 'Select all 3 libraries' })).not.toHaveFocus()
})

test('Enter confirms and Escape cancels, from the dialog as it opens', () => {
  const onConfirm = vi.fn()
  const onCancel = vi.fn()
  render(<ConfirmDialog layer="page" title="Remove?" confirmLabel="Remove" onConfirm={onConfirm} onCancel={onCancel}>Body</ConfirmDialog>)
  // The native dialog carries the role; focus rests on the panel inside it, not on Cancel.
  const panel = screen.getByRole('alertdialog').querySelector<HTMLElement>('.confirm')
  expect(panel).toHaveFocus()
  fireEvent.keyDown(panel!, { key: 'Enter' })
  expect(onConfirm).toHaveBeenCalledTimes(1)
  fireEvent.keyDown(panel!, { key: 'Escape' })
  expect(onCancel).toHaveBeenCalledTimes(1)
})

test('Enter on the Cancel button is left to the button, not taken as yes', () => {
  const onConfirm = vi.fn()
  render(<ConfirmDialog layer="page" title="Remove?" confirmLabel="Remove" onConfirm={onConfirm} onCancel={() => undefined}>Body</ConfirmDialog>)
  fireEvent.keyDown(screen.getByRole('button', { name: 'Cancel' }), { key: 'Enter' })
  expect(onConfirm).not.toHaveBeenCalled()
})

test.each(['drawer', 'page'] as const)('a render while the %s dialog is open leaves focus where it is', (layer) => {
  const dialog = () => <ConfirmDialog layer={layer} title="Remove?" confirmLabel="Remove" onConfirm={() => {}} onCancel={() => {}}>Body</ConfirmDialog>
  const view = render(dialog())
  const cancel = screen.getByRole('button', { name: 'Cancel' })
  cancel.focus()
  view.rerender(dialog())
  expect(cancel).toHaveFocus()
})
