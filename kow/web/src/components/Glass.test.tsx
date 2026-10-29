import { expect, test } from 'vitest'
import { render, screen } from '@testing-library/react'
import { GLASS_ROLES } from '../materials/materials'
import { Glass } from './Glass'

test('Glass renders data-material for every chrome role it accepts', () => {
  render(
    <>
      {GLASS_ROLES.map((role) => (
        <Glass key={role} role={role} data-testid={role} />
      ))}
    </>,
  )
  for (const role of GLASS_ROLES) {
    const el = screen.getByTestId(role)
    expect(el).toHaveAttribute('data-material', role)
    expect(el).toHaveClass('kow-glass', `kow-glass--${role}`)
  }
})

test('Glass defaults to the menu role and keeps the element and props it is given', () => {
  render(<Glass as="section" aria-label="Account" data-testid="account" />)
  const el = screen.getByTestId('account')
  expect(el.tagName).toBe('SECTION')
  expect(el).toHaveAttribute('data-material', 'menu')
  expect(el).toHaveAttribute('aria-label', 'Account')
  expect(el).toHaveClass('kow-glass', 'kow-glass--menu')
})
