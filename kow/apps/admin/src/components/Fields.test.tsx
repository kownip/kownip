import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { ChoiceList, Switch } from './Fields'

afterEach(cleanup)

test('Switch renders role=switch, reflects aria-checked, and toggles on click', () => {
  const onChange = vi.fn()
  const { rerender } = render(<Switch label="Advanced" checked={false} onChange={onChange} />)
  const el = screen.getByRole('switch', { name: 'Advanced' })
  expect(el.getAttribute('aria-checked')).toBe('false')
  fireEvent.click(el)
  expect(onChange).toHaveBeenCalledTimes(1)
  expect(onChange).toHaveBeenCalledWith(true)

  onChange.mockClear()
  rerender(<Switch label="Advanced" checked onChange={onChange} />)
  fireEvent.click(el)
  expect(onChange).toHaveBeenCalledWith(false)
})

test('Switch is a native button so Space and Enter activate it', () => {
  const onChange = vi.fn()
  render(<Switch label="Advanced" checked={false} onChange={onChange} />)
  const el = screen.getByRole('switch', { name: 'Advanced' })
  expect(el.tagName).toBe('BUTTON')
  expect(el.getAttribute('type')).toBe('button')
})

test('a disabled Switch cannot be clicked', () => {
  const onChange = vi.fn()
  render(<Switch label="Advanced" checked={false} disabled onChange={onChange} />)
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  expect(onChange).not.toHaveBeenCalled()
})

test('ChoiceList marks the value checked and disables unavailable choices', () => {
  const onChange = vi.fn()
  render(
    <ChoiceList
      label="Theme"
      choices={[
        { value: 'glass', label: 'Glass' },
        { value: 'flat-black', label: 'Flat black', hint: 'Coming soon', disabled: true },
        { value: 'original', label: 'Original', hint: 'Coming soon', disabled: true },
      ]}
      value="glass"
      onChange={onChange}
    />,
  )
  expect((screen.getByRole('radio', { name: /Glass/ }) as HTMLInputElement).checked).toBe(true)
  expect(screen.getByRole('radio', { name: /Flat black/ })).toBeDisabled()
  expect(screen.getByRole('radio', { name: /Original/ })).toBeDisabled()
  expect(screen.getAllByText('Coming soon')).toHaveLength(2)
  // A native click respects `disabled`; a synthetic dispatch would not.
  screen.getByRole('radio', { name: /Flat black/ }).click()
  expect(onChange).not.toHaveBeenCalled()
})
