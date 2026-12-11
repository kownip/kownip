import { expect, test } from 'vitest'
import { FLICK_VELOCITY, SWIPE_THRESHOLD, dragOffset, rubberBand, swipeAxis, swipeStep } from './heroSwipe'

const both = { hasPrevious: true, hasNext: true }

test('a drag turns the page only past a quarter of the width', () => {
  const width = 400
  expect(swipeStep({ dx: -(width * SWIPE_THRESHOLD - 1), width, velocity: 0, ...both })).toBe(0)
  expect(swipeStep({ dx: -width * SWIPE_THRESHOLD, width, velocity: 0, ...both })).toBe(1)
  expect(swipeStep({ dx: width * SWIPE_THRESHOLD, width, velocity: 0, ...both })).toBe(-1)
})

test('a fast flick turns the page however short, but not against its direction or as a twitch', () => {
  expect(swipeStep({ dx: -30, width: 400, velocity: -FLICK_VELOCITY, ...both })).toBe(1)
  expect(swipeStep({ dx: 30, width: 400, velocity: FLICK_VELOCITY * 2, ...both })).toBe(-1)
  expect(swipeStep({ dx: -30, width: 400, velocity: FLICK_VELOCITY, ...both })).toBe(0) // the finger went left, the flick right
  expect(swipeStep({ dx: -4, width: 400, velocity: -2, ...both })).toBe(0)
})

test('at the first and last page a swipe springs back, and the drag stretches like a rubber band', () => {
  expect(swipeStep({ dx: 300, width: 400, velocity: 0, hasPrevious: false, hasNext: true })).toBe(0)
  expect(swipeStep({ dx: -300, width: 400, velocity: -3, hasPrevious: true, hasNext: false })).toBe(0)
  const damped = dragOffset(300, 400, { hasPrevious: false, hasNext: true })
  expect(damped).toBeGreaterThan(0)
  expect(damped).toBeLessThan(150)
  expect(dragOffset(-120, 400, both)).toBe(-120)
  expect(Math.abs(rubberBand(10_000, 400))).toBeLessThan(400)
})

test('only a mostly sideways drag is a swipe; a vertical one is left to the page', () => {
  expect(swipeAxis(3, 2)).toBeNull()
  expect(swipeAxis(30, 5)).toBe('x')
  expect(swipeAxis(10, 30)).toBe('y')
  expect(swipeAxis(20, 19)).toBe('y')
})
