import { useEffect, useRef, useState } from 'react'
import type { Recorder, Track } from './api'
import { Mark } from './Mark'
import { clock, meter } from './format'

/** Newest last. The recorder reports about four times a second, so this is 20 seconds. */
const HISTORY = 80

interface Moment {
  at: number
  me: number
  others: number
}

interface Props {
  recorder: Recorder | undefined
  stopping: boolean
  onStop: () => void
}

export function RecordingPage({ recorder, stopping, onStop }: Props) {
  const recording = recorder?.recording
  const [history, setHistory] = useState<Moment[]>([])
  const seen = useRef(-1)
  useEffect(() => {
    if (!recording || recording.elapsed_ms === seen.current) return
    seen.current = recording.elapsed_ms
    const level = (name: Track['name']) =>
      meter(recording.tracks.find((track) => track.name === name)?.level ?? 0)
    setHistory((before) => {
      const next = { at: (before.at(-1)?.at ?? 0) + 1, me: level('mic'), others: level('system') }
      return [...before, next].slice(-HISTORY - 2)
    })
  }, [recording])

  if (!recording) {
    return (
      <div className="empty">
        <Mark motion="working" />
        <h1>Reconnecting to the recorder</h1>
        <p>It is a separate program and restarts by itself. Audio saved so far is safe.</p>
      </div>
    )
  }
  const warnings = [
    ...recording.warnings,
    ...recording.tracks.flatMap((track) =>
      track.warning ? [`${SIDE[track.name]}: ${track.warning}`] : [],
    ),
  ]
  const quiet = recording.tracks.filter((track) => track.pause_ms !== undefined && !track.warning)
  const opening = recording.tracks.filter((track) => track.state === 'opening')
  const now = history.at(-1) ?? { at: 0, me: 0, others: 0 }
  return (
    <div className="recording">
      <Mark levels={[now.me, now.others]} />
      <p className="timer" role="timer">
        {clock(recording.elapsed_ms)}
      </p>
      <Lanes history={history} now={now} />
      {opening.length > 0 && (
        <p className="note">
          Waiting for {opening.map((track) => SIDE[track.name].toLowerCase()).join(' and ')}. macOS
          may be asking for permission.
        </p>
      )}
      {warnings.map((warning) => (
        <p key={warning} className="note bad" role="alert">
          {warning}
        </p>
      ))}
      <button className="stop" disabled={stopping} onClick={onStop}>
        {stopping ? 'Saving…' : 'Stop recording'}
      </button>
      {quiet.length === 0 ? (
        <p className="note">
          You can close this window. Recording goes on, and the menu bar shows the time.
        </p>
      ) : (
        // In place of the line above, so that the button stays where it is.
        <p className="note time">
          {quiet.map((track) => `${SIDE[track.name]}: quiet for ${clock(track.pause_ms!)}. `)}
          That is normal while nobody is speaking.
        </p>
      )}
    </div>
  )
}

const SIDE = { mic: 'Your microphone', system: 'The others' }

/** Your side rises from the middle, theirs hangs below it. */
function Lanes({ history, now }: { history: Moment[]; now: Moment }) {
  return (
    <div className="lanes">
      <span className="me">Me</span>
      <span className="others">Others</span>
      <svg viewBox={`0 0 ${HISTORY} 100`} preserveAspectRatio="none" aria-hidden="true">
        {/* Each bar keeps its place, and all of them glide left together. */}
        <g style={{ transform: `translateX(${HISTORY - now.at}px)` }}>
          {history.map(({ at, me, others }) => (
            <g key={at}>
              <rect className="me" x={at + 0.2} width="0.6" rx="0.3" ry="1" y={48 - 45 * me} height={45 * me + 1.5} />
              <rect className="others" x={at + 0.2} width="0.6" rx="0.3" ry="1" y="50.5" height={45 * others + 1.5} />
            </g>
          ))}
        </g>
      </svg>
      <meter className="hidden" aria-label="Your loudness" value={now.me} />
      <meter className="hidden" aria-label="Loudness of the others" value={now.others} />
    </div>
  )
}
