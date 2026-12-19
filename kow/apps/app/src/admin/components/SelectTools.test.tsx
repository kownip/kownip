import { afterEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { SelectTools } from './SelectTools'
import { Toolbar } from './Toolbar'
import { useRowSelection } from '../hooks/useRowSelection'

afterEach(cleanup)

const word = (n: number) => `${n} ${n === 1 ? 'row' : 'rows'}`

function Page({ ids }: { ids: string[] }) {
  const select = useRowSelection(ids)
  return (
    <>
      <Toolbar label="Row actions">
        <SelectTools select={select} count={word} all="rows">
          <button type="button">Remove</button>
        </SelectTools>
      </Toolbar>
      <output>{[...select.selection].join()}</output>
    </>
  )
}

const names = () => within(screen.getByRole('toolbar')).getAllByRole('button').map((b) => b.getAttribute('aria-label') ?? b.textContent)
const button = (name: string) => screen.getByRole('button', { name })

test('the select-mode button becomes the X in place and keeps focus, and select all ends the group of actions', () => {
  render(<Page ids={['a', 'b']} />)
  const mode = button('Select mode')
  expect(names()).toEqual(['Select mode'])
  expect(mode).not.toHaveAttribute('data-swap')
  mode.focus()
  fireEvent.click(mode)
  expect(names()).toEqual(['Remove', 'Select all 2 rows', 'Leave select mode'])
  expect(button('Leave select mode')).toBe(mode)
  expect(mode).toHaveFocus()
  expect(mode).toHaveAttribute('data-swap')
  fireEvent.click(button('Select all 2 rows'))
  expect(screen.getByRole('status')).toHaveTextContent('a,b')
  expect(button('Deselect all 2 rows')).toHaveAttribute('aria-pressed', 'true')
  fireEvent.click(mode)
  expect(button('Select mode')).toBe(mode)
  expect(mode).toHaveFocus()
  expect(screen.getByRole('status')).toBeEmptyDOMElement()
})

test('Escape leaves the mode, and the mode can be left when no row is left', () => {
  const { rerender } = render(<Page ids={['a']} />)
  fireEvent.click(button('Select mode'))
  fireEvent.keyDown(window, { key: 'Escape' })
  expect(names()).toEqual(['Select mode'])
  fireEvent.click(button('Select mode'))
  rerender(<Page ids={[]} />)
  expect(button('Select all rows')).toBeDisabled()
  fireEvent.click(button('Leave select mode'))
  expect(button('Select mode')).toBeDisabled()
})
