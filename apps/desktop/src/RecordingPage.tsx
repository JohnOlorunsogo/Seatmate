import { useEffect, useRef, useState } from 'react'
import type { Recorder, Track } from './api'
import { clock, meter } from './format'

/** Newest last. The recorder reports about four times a second, so this is 20 seconds. */
const HISTORY = 80

interface Props {
  recorder: Recorder | undefined
  stopping: boolean
  onStop: () => void
}

export function RecordingPage({ recorder, stopping, onStop }: Props) {
  const recording = recorder?.recording
  const [history, setHistory] = useState<[number, number][]>([])
  const seen = useRef(-1)
  useEffect(() => {
    if (!recording || recording.elapsed_ms === seen.current) return
    seen.current = recording.elapsed_ms
    const level = (name: Track['name']) =>
      meter(recording.tracks.find((track) => track.name === name)?.level ?? 0)
    setHistory((before) => [...before, [level('mic'), level('system')] as [number, number]].slice(-HISTORY))
  }, [recording])

  if (!recording) {
    return (
      <div className="empty">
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
  return (
    <div className="recording">
      <p className="timer" role="timer">
        {clock(recording.elapsed_ms)}
      </p>
      <Lanes history={history} />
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
function Lanes({ history }: { history: [number, number][] }) {
  const last = history.at(-1) ?? [0, 0]
  return (
    <div className="lanes">
      <span className="me">Me</span>
      <span className="others">Others</span>
      <svg viewBox={`0 0 ${HISTORY} 100`} preserveAspectRatio="none" aria-hidden="true">
        {history.map(([me, others], i) => {
          const x = HISTORY - history.length + i + 0.2
          return (
            <g key={i}>
              <rect className="me" x={x} width="0.6" y={49 - 46 * me} height={46 * me + 0.5} />
              <rect className="others" x={x} width="0.6" y="50.5" height={46 * others + 0.5} />
            </g>
          )
        })}
      </svg>
      <meter className="hidden" aria-label="Your loudness" value={last[0]} />
      <meter className="hidden" aria-label="Loudness of the others" value={last[1]} />
    </div>
  )
}
