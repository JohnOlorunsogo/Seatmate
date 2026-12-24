import { useDeferredValue, useEffect, useState } from 'react'
import { type Hit, type Meeting, type Recorder, api } from './api'
import type { Page } from './App'
import { Mark } from './Mark'
import { clock, day, duration, matches, startTime, title } from './format'

interface Props {
  meetings: Meeting[] | undefined
  recorder: Recorder | undefined
  setupDone: boolean
  page: Page | undefined
  onOpen: (page: Page) => void
  onRecord: () => void
  onProblem: (error: unknown) => void
}

export function Sidebar(props: Props) {
  const { meetings, recorder, page, onOpen, onProblem } = props
  const [words, setWords] = useState('')
  const query = useDeferredValue(words.trim())
  const [hits, setHits] = useState<Hit[]>([])

  useEffect(() => {
    if (!query) return setHits([])
    let current = true
    const wait = setTimeout(
      () => void api.search(query).then((found) => current && setHits(found), onProblem),
      120,
    )
    return () => {
      current = false
      clearTimeout(wait)
    }
    // A finished transcript can add results.
  }, [query, meetings, onProblem])

  const open = page?.name === 'meeting' ? page.id : undefined
  const recording = recorder?.recording
  return (
    <nav aria-label="Meetings">
      <div className="brand" data-tauri-drag-region>
        <Mark />
        <span>Seatmate</span>
      </div>
      <div className="top">
        {recording ? (
          <button
            className="record live"
            aria-current={page?.name === 'recording' ? 'page' : undefined}
            onClick={() => onOpen({ name: 'recording' })}
          >
            <span className="lamp" />
            Recording
            <span className="time">{clock(recording.elapsed_ms)}</span>
          </button>
        ) : (
          <button className="record" disabled={!recorder?.connected} onClick={props.onRecord}>
            <span className="lamp" />
            Record a meeting
          </button>
        )}
        <div className="search">
          <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
            <path d="M9.5 9.5l3 3M10.5 6a4.5 4.5 0 1 1-9 0 4.5 4.5 0 0 1 9 0z" />
          </svg>
          <input
            type="search"
            placeholder="Search what was said"
            aria-label="Search what was said"
            value={words}
            onChange={(event) => setWords(event.target.value)}
          />
        </div>
      </div>
      <div className="list">
        {query ? (
          <Results query={query} hits={hits} meetings={meetings ?? []} onOpen={onOpen} />
        ) : (
          byDay(meetings ?? []).map(([name, group]) => (
            <section key={name}>
              <h2>{name}</h2>
              {group.map((meeting) => (
                <button
                  key={meeting.id}
                  className="meeting"
                  aria-current={open === meeting.id ? 'page' : undefined}
                  onClick={() => onOpen({ name: 'meeting', id: meeting.id })}
                >
                  <strong>{title(meeting)}</strong>
                  <small>
                    {meeting.title && `${startTime(meeting)} · `}
                    {duration(meeting.duration_ms)}
                    <State meeting={meeting} />
                  </small>
                </button>
              ))}
            </section>
          ))
        )}
      </div>
      <button
        className="setup-link"
        aria-current={page?.name === 'setup' ? 'page' : undefined}
        onClick={() => onOpen({ name: 'setup' })}
      >
        Setup
        {!props.setupDone && <span className="tag">Unfinished</span>}
      </button>
    </nav>
  )
}

function State({ meeting }: { meeting: Meeting }) {
  const { state } = meeting
  if (state.name === 'failed') return <span className="tag bad">Failed</span>
  if (state.name === 'waiting') return <span className="tag">Waiting</span>
  if (state.name === 'transcribing') {
    const percent = state.total ? ` ${Math.floor((100 * state.done) / state.total)}%` : ''
    return (
      <span className="tag">
        <Mark motion="working" />
        Transcribing{percent}
      </span>
    )
  }
  return meeting.interrupted ? <span className="tag">Recovered</span> : null
}

function byDay(meetings: Meeting[]): [string, Meeting[]][] {
  return [...Map.groupBy(meetings, (meeting) => day(meeting.started_unix_ms))]
}

interface ResultsProps {
  query: string
  hits: Hit[]
  meetings: Meeting[]
  onOpen: (page: Page) => void
}

function Results({ query, hits, meetings, onOpen }: ResultsProps) {
  const said = Map.groupBy(hits, (hit) => hit.meeting_id)
  const inTitle = (meeting: Meeting) => title(meeting).toLowerCase().includes(query.toLowerCase())
  const found = meetings.filter((meeting) => said.has(meeting.id) || inTitle(meeting))
  if (!found.length) return <p className="none">Nobody said that in a transcribed meeting.</p>
  return found.map((meeting) => (
    <section key={meeting.id}>
      <button className="meeting" onClick={() => onOpen({ name: 'meeting', id: meeting.id })}>
        <strong>{title(meeting)}</strong>
        <small>
          {day(meeting.started_unix_ms)} · {duration(meeting.duration_ms)}
        </small>
      </button>
      {said.get(meeting.id)?.map((hit, i) => (
        <button
          key={i}
          className={`hit ${hit.speaker}`}
          onClick={() => onOpen({ name: 'meeting', id: meeting.id, at_ms: hit.start_ms })}
        >
          <span className="time">{clock(hit.start_ms)}</span>
          <span>
            {matches(hit.excerpt).map((part, i) =>
              part.match ? <mark key={i}>{part.text}</mark> : part.text,
            )}
          </span>
        </button>
      ))}
    </section>
  ))
}
