import { type CSSProperties, type ReactNode, useEffect, useState } from 'react'
import { type Item, type Meeting, type MeetingNotes, type Notes, type Reader, api } from './api'
import { Mark } from './Mark'
import { clock, details, duration, fullDate, startTime } from './format'

export type View = 'summary' | 'minutes' | 'transcript'

const VIEWS: [View, string][] = [
  ['summary', 'Summary'],
  ['minutes', 'Minutes'],
  ['transcript', 'Transcript'],
]

export function Views({ view, onView }: { view: View; onView: (view: View) => void }) {
  return (
    <div
      className="views"
      role="group"
      aria-label="Show"
      style={{ '--at': VIEWS.findIndex(([name]) => name === view) } as CSSProperties}
    >
      {VIEWS.map(([name, label]) => (
        <button key={name} aria-pressed={name === view} onClick={() => onView(name)}>
          {label}
        </button>
      ))}
    </div>
  )
}

interface Props {
  meeting: Meeting
  found: MeetingNotes
  /** `null` if no language model is set up. */
  reader: Reader | null
  /** Nothing can be written before there is a transcript. */
  hasTranscript: boolean
  view: 'summary' | 'minutes'
  onPlay: (ms: number, play: boolean) => void
  onOpenSetup: () => void
  onProblem: (error: unknown) => void
}

export function NotesPage(props: Props) {
  const { meeting, found, reader, hasTranscript, view, onPlay, onOpenSetup, onProblem } = props
  const { notes, state } = found
  const write = () => void api.writeNotes(meeting.id).catch(onProblem)
  const busy = state.name === 'waiting' || state.name === 'running'
  return (
    <div className="notes">
      {state.name === 'running' && (
        <div className="notice">
          <Mark motion="working" />
          <p>{notes ? 'Writing a new version' : 'Writing the summary and minutes'}</p>
          <progress
            aria-label="Summary"
            max={state.total || 1}
            value={state.total ? state.done : undefined}
          />
        </div>
      )}
      {state.name === 'waiting' && (
        <div className="notice">
          <p>
            {state.reason
              ? `No summary yet: ${state.reason}. Seatmate keeps trying.`
              : 'The summary is next in line.'}
          </p>
          {state.reason && <button onClick={onOpenSetup}>Open Setup</button>}
        </div>
      )}
      {state.name === 'failed' && (
        <div className="notice bad">
          <p>Writing the summary did not work: {state.error}.</p>
          <div className="tools">
            <button onClick={onOpenSetup}>Open Setup</button>
            {reader && <button onClick={write}>Try again</button>}
          </div>
        </div>
      )}
      {!notes && state.name === 'no' && (
        <div className="empty">
          <h1>No summary yet</h1>
          {!hasTranscript ? (
            <p>It is written from the transcript, which is not ready.</p>
          ) : reader ? (
            <>
              <p>
                {reader.model} can write the summary and the minutes of this meeting.
                {reader.reader && ` The transcript is sent to ${reader.reader} for that.`}
              </p>
              <button className="primary" onClick={write}>
                Write summary
              </button>
            </>
          ) : (
            <>
              <p>
                Choose a language model first. It can run on this Mac, in LM Studio or Ollama, or
                online with your own key.
              </p>
              <button className="primary" onClick={onOpenSetup}>
                Choose a model
              </button>
            </>
          )}
        </div>
      )}
      {notes &&
        (isEmpty(notes) ? (
          <p className="note">Too little was said in this meeting to sum it up.</p>
        ) : view === 'summary' ? (
          <Summary notes={notes} onPlay={onPlay} />
        ) : (
          <Minutes meeting={meeting} notes={notes} onPlay={onPlay} onProblem={onProblem} />
        ))}
      {notes && !busy && (
        <footer>
          <p className="note">
            Written by {found.model}. Language models make mistakes: press a time to hear what was
            said.
          </p>
          {reader && hasTranscript && <button onClick={write}>Write again</button>}
        </footer>
      )}
    </div>
  )
}

const isEmpty = (notes: Notes) =>
  !notes.overview &&
  ![notes.topics, notes.decisions, notes.actions, notes.questions].some((list) => list.length)

type Play = Pick<Props, 'onPlay'>

function Summary({ notes, onPlay }: { notes: Notes } & Play) {
  // What has a section of its own is not repeated.
  const listed = new Set(
    [...notes.decisions, ...notes.actions, ...notes.questions].map((item) => item.text),
  )
  const points = notes.highlights.filter((item) => !listed.has(item.text))
  return (
    <>
      <p className="overview">{notes.overview}</p>
      <Section title="Key points" items={points} onPlay={onPlay} />
      <Results notes={notes} onPlay={onPlay} />
    </>
  )
}

function Results({ notes, onPlay }: { notes: Notes } & Play) {
  return (
    <>
      <Section title="Decisions" items={notes.decisions} onPlay={onPlay} />
      <Section title="Action items" items={notes.actions} onPlay={onPlay} />
      <Section title="Open questions" items={notes.questions} onPlay={onPlay} />
    </>
  )
}

interface MinutesProps extends Play {
  meeting: Meeting
  notes: Notes
  onProblem: (error: unknown) => void
}

function Minutes({ meeting, notes, onPlay, onProblem }: MinutesProps) {
  const [copied, setCopied] = useState(false)
  const [text, setText] = useState<string>()
  // Kept ready, because the clipboard only accepts it directly after a click.
  useEffect(() => {
    let current = true
    setCopied(false)
    void api.minutesText(meeting.id, details(meeting)).then((text) => {
      if (current) setText(text)
    }, onProblem)
    return () => {
      current = false
    }
  }, [meeting, notes, onProblem])

  return (
    <>
      <dl>
        <dt>Date</dt>
        <dd>
          {fullDate(meeting)}, {startTime(meeting)}
        </dd>
        <dt>Duration</dt>
        <dd>{duration(meeting.duration_ms)}</dd>
        <dt>
          <label htmlFor="attendees">Attendees</label>
        </dt>
        <dd>
          <input
            id="attendees"
            key={meeting.attendees}
            defaultValue={meeting.attendees ?? ''}
            placeholder="Add names"
            maxLength={500}
            onBlur={({ target }) => {
              if (target.value.trim() !== (meeting.attendees ?? ''))
                void api.setAttendees(meeting.id, target.value).catch(onProblem)
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter') event.currentTarget.blur()
            }}
          />
        </dd>
        <button
          disabled={!text}
          onClick={() =>
            void navigator.clipboard.writeText(text!).then(() => setCopied(true), onProblem)
          }
        >
          {copied ? 'Copied' : 'Copy minutes'}
        </button>
      </dl>
      <h2>Summary</h2>
      <p className="overview">{notes.overview}</p>
      {notes.topics.length > 0 && <h2>Discussion</h2>}
      {notes.topics.map((topic, i) => (
        <Section key={i} level={3} title={topic.title} items={topic.points} onPlay={onPlay} />
      ))}
      <Results notes={notes} onPlay={onPlay} />
    </>
  )
}

interface SectionProps extends Play {
  title: string
  items: (Item & { owner?: string | null; due?: string | null })[]
  level?: 2 | 3
}

function Section({ title, items, level = 2, onPlay }: SectionProps) {
  if (items.length === 0) return null
  const Heading = `h${level}` as const
  return (
    <section>
      <Heading>{title}</Heading>
      <ul>
        {items.map((item, i) => (
          <li key={i}>
            <At ms={item.start_ms} onPlay={onPlay} />
            <p>
              {item.owner && <Owner name={item.owner} />}
              {item.text}
              {item.due && <span className="due">{item.due}</span>}
            </p>
          </li>
        ))}
      </ul>
    </section>
  )
}

function Owner({ name }: { name: string }): ReactNode {
  const side = { Me: 'me', Others: 'others' }[name]
  return <strong className={side}>{name}</strong>
}

function At({ ms, onPlay }: { ms: number | null } & Play) {
  if (ms === null) return <span />
  return (
    <button className="time" aria-label={`Play from ${clock(ms)}`} onClick={() => onPlay(ms, true)}>
      {clock(ms)}
    </button>
  )
}
