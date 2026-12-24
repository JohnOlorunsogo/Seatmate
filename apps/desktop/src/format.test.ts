import { expect, test } from 'vitest'
import { clock, day, duration, matches, meter } from './format'

test('times', () => {
  expect([0, 59_999, 60_000, 3_599_999, 3_600_000, 37_230_000, -5].map(clock)).toEqual([
    '0:00', '0:59', '1:00', '59:59', '1:00:00', '10:20:30', '0:00',
  ])
  expect([4_000, 95_000, 3_540_000, 5_400_000].map(duration)).toEqual([
    '4 s', '2 min', '59 min', '1 h 30 min',
  ])
})

test('days follow the calendar, not 24 hours', () => {
  const now = new Date(2026, 11, 24, 0, 30).getTime()
  expect(day(new Date(2026, 11, 24, 0, 1).getTime(), now)).toBe('Today')
  expect(day(new Date(2026, 11, 23, 23, 59).getTime(), now)).toBe('Yesterday')
  expect(day(new Date(2026, 11, 22, 23, 59).getTime(), now)).toContain('22')
  expect(day(new Date(2025, 11, 24).getTime(), now)).toContain('2025')
})

test('the meter shows silence, quiet speech and loud speech', () => {
  expect(meter(0)).toBe(0)
  expect(meter(0.0001)).toBe(0)
  expect(meter(0.05)).toBeGreaterThan(0.4)
  expect(meter(1)).toBe(1)
})

test('search matches are separated', () => {
  expect(matches('the [budget] is [done]')).toEqual([
    { text: 'the ', match: false },
    { text: 'budget', match: true },
    { text: ' is ', match: false },
    { text: 'done', match: true },
  ])
  expect(matches('an odd ] bracket [')).toEqual([{ text: 'an odd ] bracket [', match: false }])
})
