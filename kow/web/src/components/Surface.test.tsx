import { expect, test } from 'vitest'
import { render, screen, within } from '@testing-library/react'
import { Surface } from './Surface'
import { Panel } from './Panel'
import { PendingTile, Tile } from './Tile'

test('Surface carries a class per variant', () => {
  render(
    <>
      <Surface variant="panel" data-testid="panel" />
      <Surface variant="tile" data-testid="tile" />
      <Surface variant="pending" data-testid="pending" />
    </>,
  )
  expect(screen.getByTestId('panel')).toHaveClass('kow-surface', 'kow-surface--panel')
  expect(screen.getByTestId('tile')).toHaveClass('kow-surface', 'kow-surface--tile')
  expect(screen.getByTestId('pending')).toHaveClass('kow-surface', 'kow-surface--pending')
})

test('Panel is a quiet surface, not glass, and names its region', () => {
  render(<Panel title="Libraries">body</Panel>)
  const region = screen.getByRole('region', { name: 'Libraries' })
  expect(region).toHaveClass('kow-surface', 'kow-surface--panel')
  expect(region).not.toHaveClass('kow-glass')
  expect(within(region).getByRole('heading', { level: 2 })).toHaveTextContent('Libraries')
})

test('Tile shows label, value and note; PendingTile is a pending surface', () => {
  render(
    <>
      <Tile label="Moss" value="dev" note="API spec 0.6.0" />
      <PendingTile label="Disk free" />
    </>,
  )
  const tile = screen.getByRole('group', { name: 'Moss' })
  expect(tile).toHaveClass('kow-surface', 'kow-surface--tile')
  expect(within(tile).getByText('dev')).toBeInTheDocument()

  const pending = screen.getByRole('group', { name: 'Disk free' })
  expect(pending).toHaveClass('kow-surface', 'kow-surface--pending')
  expect(within(pending).getByText('Not available yet')).toBeInTheDocument()
})
