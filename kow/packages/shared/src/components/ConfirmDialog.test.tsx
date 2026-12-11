import { afterEach, expect, test } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useEffect, useState } from 'react'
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

