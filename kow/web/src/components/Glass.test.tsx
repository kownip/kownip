import { expect, test } from 'vitest'
import { render, screen, within } from '@testing-library/react'
import { Glass } from './Glass'
import { Panel } from './Panel'
import { PendingTile, Tile } from './Tile'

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

test('Panel renders its title as an h2 and names the region', () => {
  render(<Panel title="Libraries">body</Panel>)
  const region = screen.getByRole('region', { name: 'Libraries' })
  expect(within(region).getByRole('heading', { level: 2 })).toHaveTextContent('Libraries')
})

test('Tile shows label, value and note; PendingTile shows the not-available note', () => {
  render(
    <>
      <Tile label="Moss" value="dev" note="API spec 0.6.0" />
      <PendingTile label="Disk free" />
    </>,
  )
  expect(within(screen.getByRole('group', { name: 'Moss' })).getByText('dev')).toBeInTheDocument()
  expect(
    within(screen.getByRole('group', { name: 'Disk free' })).getByText('Not available yet'),
  ).toBeInTheDocument()
})
