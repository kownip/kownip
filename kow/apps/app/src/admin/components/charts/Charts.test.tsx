import { afterEach, expect, test } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { BarList, ColumnChart, Heatmap, LineChart, type ChartSeries } from './index'
import { niceTicks } from './chartScale'

afterEach(cleanup)

const two: ChartSeries[] = [{ id: 'm', name: 'Movies', color: '1' }, { id: 'e', name: 'Episodes', color: '2' }]
const columns = [
  { key: 'a', label: 'Dec 1', long: 'Mon, Dec 1', values: [2, 3] },
  { key: 'b', label: 'Dec 2', long: 'Tue, Dec 2', values: [1, 0], extra: [{ name: 'Size', value: '1 GB' }] },
]
const live = (plot: HTMLElement) => plot.querySelector('[aria-live]')

test('a column chart is a named figure with a keyboard-readable plot, a legend and a table', () => {
  render(<ColumnChart label="Plays per day" category="Day" series={two} columns={columns} format={String} empty="Nothing." />)
  const figure = screen.getByRole('figure', { name: 'Plays per day' })
  // the drawing itself is hidden: the plot, the legend and the table carry the numbers
  expect(figure.querySelector('svg')).toHaveAttribute('aria-hidden', 'true')
  expect(within(within(figure).getByRole('list', { name: 'Legend' })).getAllByRole('listitem').map((li) => li.textContent)).toEqual(['Movies', 'Episodes'])

  const plot = within(figure).getByRole('group', { name: 'Plays per day. The arrow keys read each day.' })
  expect(plot).toHaveAttribute('tabindex', '0')
  fireEvent.keyDown(plot, { key: 'ArrowRight' })
  expect(live(plot)).toHaveTextContent('Mon, Dec 1: Movies 2, Episodes 3, Total 5')
  fireEvent.keyDown(plot, { key: 'ArrowRight' })
  expect(live(plot)).toHaveTextContent('Tue, Dec 2: Movies 1, Episodes 0, Total 1, Size 1 GB')
  fireEvent.keyDown(plot, { key: 'Home' })
  expect(live(plot)).toHaveTextContent('Mon, Dec 1')
  fireEvent.keyDown(plot, { key: 'Escape' })
  expect(live(plot)).toHaveTextContent('')

  const table = within(figure).getByRole('table', { name: 'Plays per day' })
  expect(within(table).getAllByRole('columnheader').map((th) => th.textContent)).toEqual(['Day', 'Movies', 'Episodes', 'Total', 'Size'])
  expect(within(table).getByRole('rowheader', { name: 'Tue, Dec 2' })).toBeInTheDocument()
})

test('a pointer over a column shows its tooltip, hidden from screen readers, which read the live line instead', () => {
  render(<ColumnChart label="Plays per day" category="Day" series={two} columns={columns} format={String} empty="Nothing." />)
  const plot = screen.getByRole('group', { name: /Plays per day/ })
  // jsdom lays nothing out: the plot is 640 wide from x 0, so x 600 is over the second column
  fireEvent.pointerMove(plot, { clientX: 600, clientY: 50 })
  const tip = plot.querySelector('.chart-tip')
  expect(tip).toHaveAttribute('aria-hidden', 'true')
  expect(tip).toHaveTextContent('Tue, Dec 2')
  expect(live(plot)).toHaveTextContent('')
  fireEvent.pointerLeave(plot)
  expect(plot.querySelector('.chart-tip')).toBeNull()
})

test('one series has no legend, and a chart with nothing in it says so instead of drawing', () => {
  const one: ChartSeries[] = [{ id: 'p', name: 'People', color: 'accent' }]
  render(<LineChart label="People per day" category="Day" series={one} points={[{ key: 'a', label: 'Dec 1', long: 'Mon, Dec 1', values: [3] }, { key: 'b', label: 'Dec 2', long: 'Tue, Dec 2', values: [5] }]} format={String} empty="Nobody." />)
  const figure = screen.getByRole('figure', { name: 'People per day' })
  expect(within(figure).queryByRole('list', { name: 'Legend' })).toBeNull()
  const plot = within(figure).getByRole('group', { name: /People per day/ })
  fireEvent.keyDown(plot, { key: 'End' })
  expect(live(plot)).toHaveTextContent('Tue, Dec 2: People 5')
  cleanup()

  render(<ColumnChart label="Plays per day" category="Day" series={two} columns={columns.map((c) => ({ ...c, values: [0, 0] }))} format={String} empty="Nobody played anything." />)
  const empty = screen.getByRole('figure', { name: 'Plays per day' })
  expect(empty).toHaveTextContent('Nobody played anything.')
  expect(empty.querySelector('svg')).toBeNull()
  expect(within(empty).queryByRole('table')).toBeNull()
})

test('a heatmap reads cell by cell, the up and down arrows moving a row, and has a table of every cell', () => {
  const values = [1, 0, 0, 4]
  render(
    <Heatmap label="Plays by hour" rows={['Mon', 'Tue']} columns={['00', '01']} marks={[0]} values={values}
      cellName={(r, c) => `${['Monday', 'Tuesday'][r]} ${c}:00`} format={String} valueName="Plays" empty="None." />,
  )
  const figure = screen.getByRole('figure', { name: 'Plays by hour' })
  const plot = within(figure).getByRole('group', { name: 'Plays by hour. The arrow keys read each hour.' })
  fireEvent.keyDown(plot, { key: 'ArrowRight' })
  expect(live(plot)).toHaveTextContent('Monday 0:00: Plays 1')
  fireEvent.keyDown(plot, { key: 'ArrowDown' })
  expect(live(plot)).toHaveTextContent('Tuesday 0:00: Plays 0')
  fireEvent.keyDown(plot, { key: 'End' })
  expect(live(plot)).toHaveTextContent('Tuesday 1:00: Plays 4')
  // the darkest step is the largest value; an empty cell has none
  const cells = plot.querySelectorAll('.chart-heat-grid .chart-heat-cell')
  expect([...cells].map((c) => c.getAttribute('data-level'))).toEqual(['2', '0', '0', '5'])
  const table = within(figure).getByRole('table', { name: 'Plays by hour' })
  expect(within(table).getAllByRole('row')).toHaveLength(3)
})

test('a bar list is a named list whose figures are text and whose bars are decoration', () => {
  render(<BarList label="Movies by plays" ordered items={[{ key: 'a', name: 'Heat', value: 6, display: '6 plays', detail: '2 h' }, { key: 'b', name: 'Ran', value: 3, display: '3 plays' }]} empty="None." />)
  const list = screen.getByRole('list', { name: 'Movies by plays' })
  expect(list.tagName).toBe('OL')
  const items = within(list).getAllByRole('listitem')
  expect(items[0]).toHaveTextContent('Heat6 plays2 h')
  expect(items[0]!.querySelector('.chart-bar-track')).toHaveAttribute('aria-hidden', 'true')
  expect(items[1]!.querySelector<HTMLElement>('.chart-bar-fill')!.style.inlineSize).toBe('50%')
  cleanup()
  render(<BarList label="Movies by plays" items={[]} empty="Nobody played a movie." />)
  expect(screen.getByText('Nobody played a movie.')).toBeInTheDocument()
  expect(screen.queryByRole('list')).toBeNull()
})

test('axis ticks are round numbers that reach the largest value', () => {
  expect(niceTicks(0)).toEqual([0, 1])
  expect(niceTicks(7)).toEqual([0, 2, 4, 6, 8])
  expect(niceTicks(95)).toEqual([0, 50, 100])
  expect(niceTicks(1234)).toEqual([0, 500, 1000, 1500])
})
