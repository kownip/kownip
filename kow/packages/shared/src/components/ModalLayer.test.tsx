import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { Drawer } from './Drawer'
import { Menu } from './Menu'

afterEach(cleanup)

function drawerWithMenu(onClose: () => void) {
  return render(
    <Drawer title="Edit" onClose={onClose}>
      <Menu label="Schedule" triggerClassName="btn" triggerLabel="Schedule" items={[{ label: 'Every hour', onSelect: () => undefined }]}>
        Schedule
      </Menu>
    </Drawer>,
  )
}

test('the drawer is an open native dialog, and a menu inside it draws inside the dialog', () => {
  drawerWithMenu(() => undefined)
  const dialog = screen.getByRole('dialog', { name: 'Edit' })
  expect(dialog.tagName).toBe('DIALOG')
  expect(dialog).toHaveAttribute('open')
  fireEvent.click(screen.getByRole('button', { name: 'Schedule' }))
  // Outside the open modal dialog the page is inert, so the menu must not portal to <body>.
  expect(dialog).toContainElement(screen.getByRole('menu', { name: 'Schedule' }))
})

test('Escape closes an open menu first and the drawer only on the next press', () => {
  const onClose = vi.fn()
  drawerWithMenu(onClose)
  const trigger = screen.getByRole('button', { name: 'Schedule' })
  fireEvent.click(trigger)
  fireEvent.keyDown(trigger, { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(onClose).not.toHaveBeenCalled()
  fireEvent.keyDown(trigger, { key: 'Escape' })
  expect(onClose).toHaveBeenCalledTimes(1)
})
