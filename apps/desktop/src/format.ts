import type { Details, Meeting } from './api'

export function clock(ms: number): string {
  const seconds = Math.floor(Math.max(0, ms) / 1000)
  const minutes = Math.floor(seconds / 60)
  const two = (value: number) => String(value).padStart(2, '0')
  return minutes >= 60
    ? `${Math.floor(minutes / 60)}:${two(minutes % 60)}:${two(seconds % 60)}`
    : `${minutes}:${two(seconds % 60)}`
}

export function duration(ms: number): string {
  const minutes = Math.round(ms / 60_000)
  if (minutes < 1) return `${Math.round(ms / 1000)} s`
  return minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`
}

const time = (ms: number) =>
  new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })

const date = (ms: number, options: Intl.DateTimeFormatOptions = {}) =>
  new Date(ms).toLocaleDateString(undefined, { day: 'numeric', month: 'long', ...options })

export const startTime = (meeting: Meeting) => time(meeting.started_unix_ms)

export const fullDate = (meeting: Meeting) =>
  date(meeting.started_unix_ms, { weekday: 'long', year: 'numeric' })

export const title = (meeting: Meeting) => meeting.title ?? `Meeting at ${startTime(meeting)}`

/** For a file outside Seatmate, where the date is not shown next to it. */
export const heading = (meeting: Meeting) =>
  `${title(meeting)}, ${date(meeting.started_unix_ms, { year: 'numeric' })}`

export const details = (meeting: Meeting): Details => ({
  title: title(meeting),
  when: `${fullDate(meeting)}, ${startTime(meeting)}`,
  duration: duration(meeting.duration_ms),
})

export function day(ms: number, now = Date.now()): string {
  const midnight = (at: number) => new Date(at).setHours(0, 0, 0, 0)
  // Rounded, because a day can have 23 or 25 hours.
  const ago = Math.round((midnight(now) - midnight(ms)) / 86_400_000)
  if (ago === 0) return 'Today'
  if (ago === 1) return 'Yesterday'
  const thisYear = new Date(ms).getFullYear() === new Date(now).getFullYear()
  return date(ms, thisYear ? { weekday: 'long' } : { year: 'numeric' })
}

/** Height of a level meter, 0 to 1. Loudness is heard in decibels, so equal steps look equal. */
export function meter(level: number): number {
  if (level <= 0) return 0
  return Math.min(1, Math.max(0, 1 + (20 * Math.log10(level)) / 54))
}

/** Splits "the [budget] is" into plain and matching parts. */
export function matches(excerpt: string): { text: string; match: boolean }[] {
  return excerpt
    .split(/\[([^[\]]*)\]/)
    .map((text, i) => ({ text, match: i % 2 === 1 }))
    .filter((part) => part.text !== '')
}
