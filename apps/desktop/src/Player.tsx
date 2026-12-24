import { type RefObject, memo, useEffect, useState } from 'react'
import type { Line } from './api'
import { clock } from './format'

const SPEEDS = [1, 1.25, 1.5, 2]

interface Props {
  audio: RefObject<HTMLAudioElement | null>
  src: string
  lines: Line[]
  duration_ms: number
  position_ms: number
  onPosition: (ms: number) => void
}

export function Player({ audio, src, lines, duration_ms, position_ms, onPosition }: Props) {
  const [playing, setPlaying] = useState(false)
  const [speed, setSpeed] = useState(1)
  const [failed, setFailed] = useState(false)

  const toggle = () => {
    const player = audio.current!
    if (player.paused) player.play().catch(() => {})
    else player.pause()
  }

  // Events arrive only four times a second, which looks jerky.
  useEffect(() => {
    if (!playing) return
    let frame = requestAnimationFrame(function update() {
      if (audio.current) onPosition(audio.current.currentTime * 1000)
      frame = requestAnimationFrame(update)
    })
    return () => cancelAnimationFrame(frame)
  }, [playing, audio, onPosition])

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const busy = (event.target as Element).closest('input, textarea, button, dialog')
      if (event.key !== ' ' || busy) return
      event.preventDefault()
      toggle()
    }
    addEventListener('keydown', onKey)
    return () => removeEventListener('keydown', onKey)
  })

  const played = `${(100 * position_ms) / duration_ms}%`
  return (
    <footer className="player">
      <audio
        ref={audio}
        src={src}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onSeeked={(event) => onPosition(event.currentTarget.currentTime * 1000)}
        onError={() => setFailed(true)}
      />
      {failed ? (
        <p className="note bad">This recording cannot be played.</p>
      ) : (
        <>
          <button className="play" aria-label={playing ? 'Pause' : 'Play'} onClick={toggle}>
            {/* Both are there, so that one can turn into the other. */}
            <svg className={playing ? undefined : 'on'} viewBox="0 0 16 16" aria-hidden="true">
              <path d="M5 2.5v11l8.5-5.5z" />
            </svg>
            <svg className={playing ? 'on' : undefined} viewBox="0 0 16 16" aria-hidden="true">
              <path d="M4 3h3v10H4zM9 3h3v10H9z" />
            </svg>
          </button>
          <span className="time">{clock(position_ms)}</span>
          <div className="ribbon">
            <Ribbon lines={lines} duration_ms={duration_ms} />
            {position_ms > 0 && <div className="ahead" style={{ left: played }} />}
            <div className="needle" style={{ left: played }} />
            <input
              type="range"
              aria-label="Position in the recording"
              aria-valuetext={clock(position_ms)}
              min={0}
              max={duration_ms}
              step={1000}
              value={position_ms}
              onChange={(event) => {
                const ms = Number(event.target.value)
                onPosition(ms)
                audio.current!.currentTime = ms / 1000
              }}
            />
          </div>
          <span className="time">{clock(duration_ms)}</span>
          <button
            className="speed"
            aria-label={`Speed ${speed}, change`}
            onClick={() => {
              const next = SPEEDS[(SPEEDS.indexOf(speed) + 1) % SPEEDS.length]!
              audio.current!.playbackRate = next
              setSpeed(next)
            }}
          >
            {speed}×
          </button>
        </>
      )}
    </footer>
  )
}

/** Who spoke when: you above, the others below. */
const Ribbon = memo(function Ribbon({ lines, duration_ms }: Pick<Props, 'lines' | 'duration_ms'>) {
  return (
    <svg viewBox="0 0 1000 24" preserveAspectRatio="none" aria-hidden="true">
      {lines.map((line, i) => (
        <rect
          key={i}
          className={line.speaker}
          x={(1000 * line.start_ms) / duration_ms}
          width={Math.max(1.5, (1000 * (line.end_ms - line.start_ms)) / duration_ms)}
          y={line.speaker === 'me' ? 2 : 13}
          height={9}
        />
      ))}
    </svg>
  )
})
