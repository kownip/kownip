import { expect, test } from 'vitest'
import { render, screen, within } from '@testing-library/react'
import { Rows } from './Rows'

test('Rows renders its items as a list and merges a className', () => {
  render(
    <Rows className="extra">
      <li>First</li>
      <li>Second</li>
    </Rows>,
  )
  const list = screen.getByRole('list')
  expect(list).toHaveClass('kow-rows', 'extra')
  const items = within(list).getAllByRole('listitem')
  expect(items).toHaveLength(2)
  expect(items[0]).toHaveTextContent('First')
  expect(items[1]).toHaveTextContent('Second')
})
