import { afterEach, expect, test } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { SubtitleCue } from './SubtitleCue'
import { DEFAULT_SUBTITLE_STYLE as D } from './style'

afterEach(cleanup)

test('draws i, b and u as elements, nested', () => {
  const { container } = render(<SubtitleCue text="a <i>b <b>c</b></i> <u>d</u>" style={D} />)
  expect(container.querySelector('i')?.textContent).toBe('b c')
  expect(container.querySelector('i b')?.textContent).toBe('c')
  expect(container.querySelector('u')?.textContent).toBe('d')
})

test('unclosed and stray tags do not break', () => {
  const { container } = render(<SubtitleCue text="</b>x <i>y" style={D} />)
  expect(container.querySelector('i')?.textContent).toBe('y')
  expect(container.textContent).toBe('x y')
})
