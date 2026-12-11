import { expect, test } from 'vitest'
import { render, screen, within } from '@testing-library/react'
import { FormSection } from './FormSection'

test('FormSection names its region with the title and shows the about line beside the content', () => {
  render(
    <FormSection id="s" title="File sizes" about="Limits per minute.">
      <p>Content</p>
    </FormSection>,
  )
  const region = screen.getByRole('region', { name: 'File sizes' })
  expect(within(region).getByRole('heading', { level: 2, name: 'File sizes' })).toBeTruthy()
  expect(within(region).getByText('Limits per minute.')).toBeTruthy()
  expect(within(region).getByText('Content')).toBeTruthy()
})
