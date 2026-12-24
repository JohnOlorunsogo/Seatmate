import { memo, useCallback, useEffect, useRef, useState } from 'react'
import {
  type Line,
  type Meeting,
  type MeetingNotes,
  type Reader,
  type Setup,
  type Transcript,
  api,
  audio as sound,
  on,
} from './api'
import { clock, details, duration, fullDate, heading, startTime, title } from './format'
import { DeleteDialog } from './Dialogs'
import { Mark } from './Mark'
import { NotesPage, type View, Views } from './Notes'
import { Player } from './Player'

interface Props {
  meeting: Meeting | undefined
  at_ms: number | undefined
  setup: Setup | undefined
  reader: Reader | null
  onOpenSetup: () => void
  onDelete: (id: string) => Promise<void>
  onProblem: (error: unknown) => void
}

export function MeetingPage(props: Props) {
  const { meeting, at_ms, setup, reader, onOpenSetup, onDelete, onProblem } = props
  const [transcript, setTranscript] = useState<Transcript | null>()
  const [notes, setNotes] = useState<MeetingNotes>()
  const [view, setView] = useState<View>()
  const [position_ms, setPosition] = useState(0)
  const [saved, setSaved] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const audio = useRef<HTMLAudioElement>(null)
  const list = useRef<HTMLOListElement>(null)
  const id = meeting?.id
  const state = meeting?.state.name

  useEffect(() => {
    if (!id) return
    let current = true
    void api.transcript(id).then((found) => current && setTranscript(found), onProblem)
    return () => {
      current = false
    }
  }, [id, state, onProblem])

  // Open what is most useful, but never switch while somebody is reading.
  useEffect(() => {
    if (!id) return
    let current = true
    const load = () =>
      void api.notes(id).then((found) => {
        if (!current) return
        setNotes(found)
        setView((view) => view ?? (found.notes ? 'summary' : 'transcript'))
      }, onProblem)
    load()
    const stop = on('library', load)
    return () => {
      current = false
      stop()
    }
  }, [id, onProblem])
  useEffect(() => {
    if (at_ms !== undefined) setView('transcript')
  }, [at_ms])
  useEffect(() => setSaved(false), [view])

  const seek = useCallback((ms: number, play: boolean) => {
    setPosition(ms)
    const player = audio.current
    if (!player) return
    player.currentTime = ms / 1000
    if (play) player.play().catch(() => {})
  }, [])

  // Go to the search result, but let the user press play.
  const lines = transcript?.lines
  const loaded = lines !== undefined && view === 'transcript'
  useEffect(() => {
    if (at_ms === undefined || !loaded) return
    seek(at_ms, false)
    document.querySelector(`[data-start="${at_ms}"]`)?.scrollIntoView({ block: 'center' })
  }, [at_ms, loaded, seek])

  const correct = useCallback(
    async (position: number, before: string, after: string) => {
      try {
        await api.correct(id!, position, before, after)
        setTranscript(
          (shown) =>
            shown && {
              ...shown,
              lines: shown.lines.map((line, i) => (i === position ? { ...line, text: after } : line)),
            },
        )
      } catch (error) {
        onProblem(error)
      }
    },
    [id, onProblem],
  )

  // Follow along, unless the user has scrolled somewhere else.
  const playing = lines?.findLastIndex((line) => line.start_ms <= position_ms + 50) ?? -1
  useEffect(() => {
    const [before, now] = [playing - 1, playing].map((i) => list.current?.children[i])
    if (audio.current?.paused !== false || !before || !now) return
    const [row, view] = [before.getBoundingClientRect(), list.current!.getBoundingClientRect()]
    if (row.bottom > view.top && row.top < view.bottom) now.scrollIntoView({ block: 'nearest' })
  }, [playing])

  if (!meeting) {
    return (
      <div className="empty">
        <Mark motion="working" />
        <h1>Saving the recording</h1>
      </div>
    )
  }
  const written = view !== 'transcript' && !!notes?.notes
  return (
    <article>
      <header>
        <Title key={meeting.title} meeting={meeting} onProblem={onProblem} />
        <p>
          {fullDate(meeting)}, {startTime(meeting)} · {duration(meeting.duration_ms)}
          {meeting.consent && ` · Consent: ${meeting.consent}`}
        </p>
        <div className="tools">
          {lines && lines.length > 0 && (
            <button
              disabled={!written && view !== 'transcript'}
              onClick={() =>
                void api
                  .export(
                    meeting.id,
                    written ? `Minutes, ${heading(meeting)}` : heading(meeting),
                    written ? details(meeting) : undefined,
                  )
                  .then(setSaved, onProblem)
              }
            >
              {saved ? 'Exported' : view === 'transcript' ? 'Export transcript…' : 'Export minutes…'}
            </button>
          )}
          <button
            className="delete"
            aria-label="Delete this meeting"
            title="Delete"
            onClick={() => setDeleting(true)}
          >
            <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
              <path d="M1.5 3.5h11M5 3.5v-2h4v2M3 3.5l.5 9h7l.5-9M5.8 6v4M8.2 6v4" />
            </svg>
          </button>
        </div>
        {view && <Views view={view} onView={setView} />}
      </header>
      {deleting && (
        <DeleteDialog
          title={title(meeting)}
          hasTranscript={!!lines?.length}
          onClose={() => setDeleting(false)}
          onDelete={() => onDelete(meeting.id)}
        />
      )}
      {meeting.interrupted && (
        <div className="notice">
          <p>This recording was interrupted and recovered. A part of the meeting may be missing.</p>
        </div>
      )}
      <Status meeting={meeting} setup={setup} onOpenSetup={onOpenSetup} onProblem={onProblem} />
      {notes && view && view !== 'transcript' && (
        <NotesPage
          key={view}
          meeting={meeting}
          found={notes}
          reader={reader}
          hasTranscript={!!lines?.length}
          view={view}
          onPlay={seek}
          onOpenSetup={onOpenSetup}
          onProblem={onProblem}
        />
      )}
      {lines && view === 'transcript' && (
        <ol className="transcript" ref={list}>
          {lines.length === 0 && <p className="note">Nobody said anything in this recording.</p>}
          {lines.map((line, i) => (
            <Said
              key={i}
              line={line}
              position={i}
              playing={i === playing && position_ms > 0}
              continues={lines[i - 1]?.speaker === line.speaker}
              onPlay={seek}
              onCorrect={correct}
            />
          ))}
        </ol>
      )}
      {meeting.duration_ms > 0 && (
        <Player
          audio={audio}
          src={sound.url(meeting.id)}
          lines={lines ?? NOTHING}
          duration_ms={meeting.duration_ms}
          position_ms={Math.min(position_ms, meeting.duration_ms)}
          onPosition={setPosition}
        />
      )}
    </article>
  )
}

const NOTHING: Line[] = []

function Title({ meeting, onProblem }: Pick<Props, 'onProblem'> & { meeting: Meeting }) {
  const [text, setText] = useState(title(meeting))
  const save = () => {
    // An untouched automatic title stays automatic.
    if (text.trim() === title(meeting)) return
    void api.rename(meeting.id, text).catch(onProblem)
  }
  return (
    <h1>
      <input
        aria-label="Meeting title"
        value={text}
        maxLength={200}
        onChange={(event) => setText(event.target.value)}
        onBlur={save}
        onKeyDown={(event) => {
          if (event.key === 'Enter') event.currentTarget.blur()
        }}
      />
    </h1>
  )
}

function Status({ meeting, setup, onOpenSetup, onProblem }: Pick<Props, 'setup' | 'onOpenSetup' | 'onProblem'> & { meeting: Meeting }) {
  const { state } = meeting
  if (state.name === 'ready') return null
  if (state.name === 'failed') {
    return (
      <div className="notice bad">
        <p>Transcribing did not work: {state.error}. The recording is safe.</p>
        <button onClick={() => void api.retry(meeting.id).catch(onProblem)}>Try again</button>
      </div>
    )
  }
  if (state.name === 'transcribing') {
    return (
      <div className="notice">
        <Mark motion="working" />
        <p>{state.total ? 'Writing down what was said' : 'Preparing the audio'}</p>
        <progress aria-label="Transcription" max={state.total || 1} value={state.total ? state.done : undefined} />
      </div>
    )
  }
  if (setup && !setup.model_installed) {
    return (
      <div className="notice">
        <p>To write this down, Seatmate needs its speech model.</p>
        <button onClick={onOpenSetup}>Open Setup</button>
      </div>
    )
  }
  return (
    <div className={setup?.engine_problem ? 'notice bad' : 'notice'}>
      <p>
        {setup?.engine_problem
          ? `Transcription is not running: ${setup.engine_problem}. Seatmate keeps trying.`
          : 'Waiting to be transcribed'}
      </p>
    </div>
  )
}

interface SaidProps {
  line: Line
  position: number
  playing: boolean
  /** The same side spoke just before. */
  continues: boolean
  onPlay: (ms: number, play: boolean) => void
  onCorrect: (position: number, before: string, after: string) => Promise<void>
}

const Said = memo(function Said({ line, position, playing, continues, onPlay, onCorrect }: SaidProps) {
  const [draft, setDraft] = useState<string>()
  const finish = async (save: boolean) => {
    const text = draft?.trim()
    if (save && text && text !== line.text) await onCorrect(position, line.text, text)
    setDraft(undefined)
  }
  return (
    <li
      className={`${line.speaker} ${continues ? 'continues' : ''}`}
      data-start={line.start_ms}
      aria-current={playing || undefined}
      onClick={(event) => {
        const control = (event.target as Element).closest('button, textarea')
        const selecting = getSelection()?.isCollapsed === false
        if (!control && !selecting && draft === undefined) onPlay(line.start_ms, true)
      }}
    >
      <button
        className="time"
        aria-label={`Play from ${clock(line.start_ms)}`}
        onClick={() => onPlay(line.start_ms, true)}
      >
        {clock(line.start_ms)}
      </button>
      <span className="who">{line.speaker === 'me' ? 'Me' : 'Others'}</span>
      {draft === undefined ? (
        <>
          <p>{line.text}</p>
          <button className="edit" onClick={() => setDraft(line.text)}>
            Edit
          </button>
        </>
      ) : (
        <textarea
          autoFocus
          aria-label="Correct this line"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onBlur={() => void finish(true)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.shiftKey) {
              event.preventDefault()
              event.currentTarget.blur()
            } else if (event.key === 'Escape') void finish(false)
          }}
        />
      )}
    </li>
  )
})
