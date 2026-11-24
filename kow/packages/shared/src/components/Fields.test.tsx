import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { AngleDial, Checkbox, ChoiceList, ColorField, OptionPicker, Segmented, Slider, Switch } from './Fields'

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

test('Segmented with icons names each option by its label and shows the icon only', () => {
  const onChange = vi.fn()
  const { container } = render(
    <Segmented label="View" options={['list', 'cards']} labels={{ list: 'List', cards: 'Cards' }}
      icons={{ list: <svg data-testid="list-icon" />, cards: <svg data-testid="cards-icon" /> }} value="list" onChange={onChange} />,
  )
  expect(screen.getByRole('radiogroup', { name: 'View' }).classList.contains('kow-segmented-icons')).toBe(true)
  expect(screen.getByRole<HTMLInputElement>('radio', { name: 'List' }).checked).toBe(true)
  expect(screen.getByTestId('cards-icon')).toBeTruthy()
  expect(container.textContent).toBe('')
  expect(container.querySelector('label[data-option="cards"]')?.getAttribute('title')).toBe('Cards')
  fireEvent.click(screen.getByRole('radio', { name: 'Cards' }))
  expect(onChange).toHaveBeenCalledWith('cards')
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

test('Slider names itself, shows its value and reports numbers', () => {
  const onChange = vi.fn()
  render(<Slider label="Size" value={50} min={0} max={100} step={5} unit="%" onChange={onChange} />)
  const el = screen.getByRole('slider', { name: 'Size' }) as HTMLInputElement
  expect(el.value).toBe('50')
  expect(el.getAttribute('aria-valuetext')).toBe('50%')
  expect(screen.getByText('50%')).toBeTruthy()
  fireEvent.change(el, { target: { value: '65' } })
  expect(onChange).toHaveBeenCalledWith(65)
})

test('Slider uses format and honours disabled', () => {
  render(<Slider label="Opacity" value={0.5} min={0} max={1} step={0.1} format={(v) => `${Math.round(v * 100)} per cent`} disabled onChange={() => {}} />)
  expect(screen.getByText('50 per cent')).toBeTruthy()
  expect(screen.getByRole('slider', { name: 'Opacity' })).toBeDisabled()
})

test('ColorField selects a preset and marks the chosen one', () => {
  const onChange = vi.fn()
  render(<ColorField label="Text colour" value="#FFFFFF" swatches={['#ffffff', '#ffff00']} onChange={onChange} />)
  expect(screen.getByRole('group', { name: 'Text colour' })).toBeTruthy()
  expect((screen.getByRole('radio', { name: '#ffffff' }) as HTMLInputElement).checked).toBe(true)
  screen.getByRole('radio', { name: '#ffff00' }).click()
  expect(onChange).toHaveBeenCalledWith('#ffff00')
})

test('ColorField custom colour reports a hex and is selected for a non-preset value', () => {
  const onChange = vi.fn()
  const { container } = render(<ColorField label="Text colour" value="#123456" swatches={['#ffffff']} onChange={onChange} />)
  expect((screen.getByRole('radio', { name: '#ffffff' }) as HTMLInputElement).checked).toBe(false)
  expect(container.querySelector('.kow-swatch-custom')?.hasAttribute('data-selected')).toBe(true)
  fireEvent.change(screen.getByLabelText('Text colour custom'), { target: { value: '#abcdef' } })
  expect(onChange).toHaveBeenCalledWith('#abcdef')
})

test('ColorField disables every control', () => {
  render(<ColorField label="Edge" value="#ffffff" swatches={['#ffffff', '#000000']} disabled onChange={() => {}} />)
  expect(screen.getByRole('radio', { name: '#000000' })).toBeDisabled()
  expect(screen.getByLabelText('Edge custom')).toBeDisabled()
})

test('OptionPicker is a radio group, draws each option in its face and reports the choice', () => {
  const onChange = vi.fn()
  render(
    <OptionPicker
      label="Font"
      options={[
        { value: 'sans', label: 'Sans', style: { fontFamily: 'Arial' } },
        { value: 'serif', label: 'Serif', style: { fontFamily: 'Georgia' } },
      ]}
      value="sans"
      onChange={onChange}
    />,
  )
  expect(screen.getByRole('radiogroup', { name: 'Font' })).toBeTruthy()
  expect(screen.getByText('Serif').style.fontFamily).toBe('Georgia')
  expect((screen.getByRole('radio', { name: 'Sans' }) as HTMLInputElement).checked).toBe(true)
  screen.getByRole('radio', { name: 'Serif' }).click()
  expect(onChange).toHaveBeenCalledWith('serif')
})

test('AngleDial is a slider that turns by step with the arrows and wraps around', () => {
  const onChange = vi.fn()
  render(<AngleDial label="Edge angle" value={0} step={5} onChange={onChange} />)
  const dial = screen.getByRole('slider', { name: 'Edge angle' })
  expect(dial.getAttribute('aria-valuenow')).toBe('0')
  fireEvent.keyDown(dial, { key: 'ArrowRight' })
  expect(onChange).toHaveBeenLastCalledWith(5)
  fireEvent.keyDown(dial, { key: 'ArrowLeft' })
  expect(onChange).toHaveBeenLastCalledWith(355)
  fireEvent.keyDown(dial, { key: 'PageUp' })
  expect(onChange).toHaveBeenLastCalledWith(45)
})

test('a disabled AngleDial ignores keys', () => {
  const onChange = vi.fn()
  render(<AngleDial label="Edge angle" value={90} disabled onChange={onChange} />)
  fireEvent.keyDown(screen.getByRole('slider', { name: 'Edge angle' }), { key: 'ArrowRight' })
  expect(onChange).not.toHaveBeenCalled()
})

test('Checkbox is a native checkbox that toggles, takes a label, and can be mixed', () => {
  const onChange = vi.fn()
  const { rerender } = render(<Checkbox label="Scan now" checked={false} onChange={onChange} />)
  const box = screen.getByRole('checkbox', { name: 'Scan now' }) as HTMLInputElement
  fireEvent.click(box)
  expect(onChange).toHaveBeenCalledTimes(1)
  rerender(<Checkbox aria-label="All" checked={false} indeterminate onChange={onChange} />)
  expect((screen.getByRole('checkbox', { name: 'All' }) as HTMLInputElement).indeterminate).toBe(true)
  rerender(<Checkbox label="Off" disabled checked={false} onChange={onChange} />)
  expect(screen.getByRole('checkbox', { name: 'Off' })).toBeDisabled()
})
