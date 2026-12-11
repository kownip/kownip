import { render, screen, within } from '@testing-library/react'
import { expect, test } from 'vitest'
import { Tip, Toolbar, ToolDivider, ToolGroup } from './Toolbar'

test('the toolbar is a labelled toolbar with its lead before its tools', () => {
  render(
    <Toolbar label="Things" lead={<span>3 things</span>}>
      <ToolGroup>
        <button type="button" className="icon-btn" aria-label="Add">
          <Tip>Add</Tip>
        </button>
      </ToolGroup>
      <ToolDivider />
      <ToolGroup bulk>
        <button type="button" className="icon-btn" aria-label="Remove" />
      </ToolGroup>
    </Toolbar>,
  )
  const toolbar = screen.getByRole('toolbar', { name: 'Things' })
  const lead = within(toolbar).getByText('3 things')
  const add = within(toolbar).getByRole('button', { name: 'Add' })
  expect(Boolean(lead.compareDocumentPosition(add) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true)
  expect(toolbar.querySelector('.tool-divider')).toHaveAttribute('aria-hidden', 'true')
  expect(toolbar.querySelector('.tool-group.bulk')).not.toBeNull()
  // The tip is decoration: the accessible name comes from the button's own label.
  expect(toolbar.querySelector('.tip')).toHaveAttribute('aria-hidden', 'true')
})
