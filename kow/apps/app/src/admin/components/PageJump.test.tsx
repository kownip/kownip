import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { PageJump } from './PageJump'

afterEach(cleanup)

test.each([false, true])('the field takes the width of the button, so the arrows beside it stay (short: %s)', (short) => {
  render(<PageJump page={3} pages={2094} short={short} onPage={vi.fn()} />)
  const button = screen.getByRole('button')
  const width = button.style.minWidth
  expect(width).not.toBe('')
  fireEvent.click(button)
  expect(screen.getByRole('spinbutton', { name: 'Page, 1 to 2094' }).parentElement!.style.minWidth).toBe(width)
})
