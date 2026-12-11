import { afterEach, expect, test } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { SubtitleCue } from './SubtitleCue'
import { DEFAULT_SUBTITLE_STYLE as D } from './style'

afterEach(cleanup)

test('splits lines on newlines', () => {
  const { container } = render(<SubtitleCue text={'one\ntwo\r\nthree'} style={D} />)
  expect([...container.querySelectorAll('.kow-subtitle__line')].map((l) => l.textContent)).toEqual(['one', 'two', 'three'])
})

test('draws i, b and u as elements, nested', () => {
  const { container } = render(<SubtitleCue text="a <i>b <b>c</b></i> <u>d</u>" style={D} />)
  expect(container.querySelector('i')?.textContent).toBe('b c')
  expect(container.querySelector('i b')?.textContent).toBe('c')
  expect(container.querySelector('u')?.textContent).toBe('d')
})

test('other markup is text, never HTML', () => {
  const evil = '<img src=x onerror=alert(1)><script>boom()</script><i onclick="x()">hi</i>'
  const { container } = render(<SubtitleCue text={evil} style={D} />)
  expect(container.querySelector('img')).toBeNull()
  expect(container.querySelector('script')).toBeNull()
  expect(container.querySelector('[onclick]')).toBeNull()
  expect(container.textContent).toContain('<img src=x onerror=alert(1)>')
  expect(container.textContent).toContain('<i onclick="x()">hi')
})

test('unclosed and stray tags do not break', () => {
  const { container } = render(<SubtitleCue text="</b>x <i>y" style={D} />)
  expect(container.querySelector('i')?.textContent).toBe('y')
  expect(container.textContent).toBe('x y')
})

test('align and style custom properties land on the root', () => {
  const { container } = render(<SubtitleCue text="hi" style={{ ...D, size: 8 }} align="top" />)
  const root = container.firstElementChild as HTMLElement
  expect(root.dataset.align).toBe('top')
  expect(root.style.getPropertyValue('--sub-size')).toBe('8cqh')
})
