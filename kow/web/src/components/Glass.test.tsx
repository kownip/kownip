import { expect, test } from 'vitest'
import { render, screen } from '@testing-library/react'
import { Glass } from './Glass'

test('Glass carries a class per variant', () => {
  render(
    <>
      <Glass variant="panel" data-testid="panel" />
      <Glass variant="tile" data-testid="tile" />
      <Glass variant="pending" data-testid="pending" />
    </>,
  )
  expect(screen.getByTestId('panel')).toHaveClass('kow-glass', 'kow-glass--panel')
  expect(screen.getByTestId('tile')).toHaveClass('kow-glass', 'kow-glass--tile')
  expect(screen.getByTestId('pending')).toHaveClass('kow-glass', 'kow-glass--pending')
})
