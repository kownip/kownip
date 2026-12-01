import { expect, test } from 'vitest'
import { fireEvent, render } from '@testing-library/react'
import { Avatar } from './Avatar'

test('a photo shows as a lazy, decorative image instead of the initials', () => {
  const { container } = render(<Avatar name="Ana Lead" src="/images/people/p1/profile?w=320" />)
  const img = container.querySelector('img')!
  expect(img).toHaveAttribute('src', '/images/people/p1/profile?w=320')
  expect(img).toHaveAttribute('alt', '')
  expect(img).toHaveAttribute('loading', 'lazy')
  expect(img).toHaveAttribute('decoding', 'async')
  expect(container.querySelector('.avatar-disc')).not.toHaveTextContent('AL')
})

test('without a photo the disc shows the initials', () => {
  for (const src of [undefined, null, '']) {
    const { container, unmount } = render(<Avatar name="Ana Lead" src={src} />)
    expect(container.querySelector('img')).toBeNull()
    expect(container.querySelector('.avatar-disc')).toHaveTextContent('AL')
    unmount()
  }
})

test('a photo that fails to load falls back to the initials; a new photo is tried again', () => {
  const { container, rerender } = render(<Avatar name="Ana Lead" src="/a" />)
  fireEvent.error(container.querySelector('img')!)
  expect(container.querySelector('img')).toBeNull()
  expect(container.querySelector('.avatar-disc')).toHaveTextContent('AL')
  rerender(<Avatar name="Ana Lead" src="/b" />)
  expect(container.querySelector('img')).toHaveAttribute('src', '/b')
})
