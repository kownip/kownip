import { expect, test } from 'vitest'
import { render, screen, within } from '@testing-library/react'
import { CONTENT_ROLES } from '../materials/materials'
import { Surface } from './Surface'
import { Panel } from './Panel'
import { Tile } from './Tile'

test('Surface renders data-material for every content role it accepts', () => {
  render(
    <>
      {CONTENT_ROLES.map((role) => (
        <Surface key={role} variant={role} data-testid={role} />
      ))}
    </>,
  )
  for (const role of CONTENT_ROLES) {
    const el = screen.getByTestId(role)
    expect(el).toHaveAttribute('data-material', role)
    expect(el).toHaveClass('kow-surface', `kow-surface--${role}`)
  }
})

test('Panel is a quiet surface, not glass, and names its region', () => {
  render(<Panel title="Libraries">body</Panel>)
  const region = screen.getByRole('region', { name: 'Libraries' })
  expect(region).toHaveClass('kow-surface', 'kow-surface--panel')
  expect(region).not.toHaveClass('kow-glass')
  expect(region).toHaveAttribute('data-material', 'panel')
  expect(within(region).getByRole('heading', { level: 2 })).toHaveTextContent('Libraries')
})

test('Tile shows label, value and note; a pending Surface has its own material', () => {
  render(
    <>
      <Tile label="Moss" value="dev" note="API spec 0.6.0" />
      <Surface variant="pending" role="group" aria-label="Disk free">Not available yet</Surface>
    </>,
  )
  const tile = screen.getByRole('group', { name: 'Moss' })
  expect(tile).toHaveClass('kow-surface', 'kow-surface--tile')
  expect(tile).toHaveAttribute('data-material', 'tile')
  expect(within(tile).getByText('dev')).toBeInTheDocument()

  const pending = screen.getByRole('group', { name: 'Disk free' })
  expect(pending).toHaveClass('kow-surface', 'kow-surface--pending')
  expect(pending).toHaveAttribute('data-material', 'pending')
  expect(within(pending).getByText('Not available yet')).toBeInTheDocument()
})
