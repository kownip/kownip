import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import { HeroTitle } from './Hero'

afterEach(cleanup)

describe('HeroTitle', () => {
  it('uses the logo as the accessible heading', () => {
    render(<HeroTitle title="Example title" src="/logo.png" />)
    expect(screen.getByRole('heading', { name: 'Example title' }).querySelector('img')).toBeTruthy()
    expect(screen.queryByText('Example title')).toBeNull()
  })

  it('keeps the title available if the logo fails to load', () => {
    render(<HeroTitle title="Example title" src="/logo.png" />)
    const logo = screen.getByRole('img', { name: 'Example title' })
    fireEvent.error(logo)
    expect(screen.queryByRole('img')).toBeNull()
    expect(screen.getByRole('heading', { name: 'Example title' })).toBeTruthy()
  })

  it('uses text when no logo is available', () => {
    render(<HeroTitle title="Example title" />)
    expect(screen.getByRole('heading', { name: 'Example title' }).textContent).toBe('Example title')
  })
})
