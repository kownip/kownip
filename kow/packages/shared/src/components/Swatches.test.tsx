import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { Swatches } from './Swatches'

afterEach(cleanup)

const options = [{ id: 'a', label: 'Moss' }, { id: 'b', label: 'Ocean' }, { id: 'c', label: 'Canyon' }]

test('swatches are a radio group with one tab stop; Home and End choose the ends', () => {
  const onChange = vi.fn()
  render(<Swatches label="Colour" options={options} value="b" onChange={onChange} />)
  expect(screen.getByRole('radiogroup', { name: 'Colour' })).toBeInTheDocument()
  expect(screen.getAllByRole('radio').map((r) => r.getAttribute('tabindex'))).toEqual(['-1', '0', '-1'])
  fireEvent.keyDown(screen.getByRole('radio', { name: 'Ocean' }), { key: 'End' })
  expect(onChange).toHaveBeenLastCalledWith('c')
  fireEvent.keyDown(screen.getByRole('radio', { name: 'Ocean' }), { key: 'Home' })
  expect(onChange).toHaveBeenLastCalledWith('a')
  // A click on the chosen one is not a change.
  fireEvent.click(screen.getByRole('radio', { name: 'Ocean' }))
  expect(onChange).toHaveBeenCalledTimes(2)
})

test('a drag previews the swatch under the pointer; letting go chooses it, a cancel only ends the preview', () => {
  const onChange = vi.fn()
  const onPreview = vi.fn()
  render(<Swatches label="Colour" options={options} value="b" onChange={onChange} onPreview={onPreview} />)
  const group = screen.getByRole('radiogroup')
  const drag = () => {
    fireEvent.pointerDown(screen.getByRole('radio', { name: 'Ocean' }), { pointerId: 1, clientX: 0, button: 0, pointerType: 'touch' })
    // jsdom has no layout, so every dot is at 0 and the first one is under the pointer.
    fireEvent.pointerMove(group, { pointerId: 1, clientX: 20 })
  }
  drag()
  expect(onPreview).toHaveBeenLastCalledWith('a')
  fireEvent.pointerCancel(group, { pointerId: 1 })
  expect(onPreview).toHaveBeenLastCalledWith(null)
  expect(onChange).not.toHaveBeenCalled()

  drag()
  fireEvent.pointerUp(group, { pointerId: 1 })
  expect(onPreview).toHaveBeenLastCalledWith(null)
  expect(onChange).toHaveBeenCalledWith('a')
})
