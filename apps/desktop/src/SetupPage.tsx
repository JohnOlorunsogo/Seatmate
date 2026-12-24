import { type ReactNode, useEffect, useState } from 'react'
import {
  type Heard,
  type Reader,
  type Recorder,
  type Settings,
  type Setup,
  type Track,
  api,
  on,
} from './api'
import { WriterSetup } from './WriterSetup'
import { meter } from './format'

export const isReady = (setup: Setup | undefined) =>
  !!setup?.model_installed && setup.sound_checked

interface Props {
  setup: Setup
  settings: Settings | undefined
  reader: Reader | null
  onSave: (settings: Settings, key: string | null) => Promise<void>
  recorder: Recorder | undefined
  onProblem: (error: unknown) => void
}

export function SetupPage({ setup, settings, reader, recorder, onSave, onProblem }: Props) {
  const openSettings = (pane: Parameters<typeof api.openSettings>[0]) =>
    void api.openSettings(pane).catch(onProblem)
  return (
    <div className="setup">
      <h1>Setup</h1>
      <p>
        {reader?.reader
          ? `Recordings never leave this Mac. Transcripts are sent to ${reader.reader} for the summaries.`
          : 'Recordings and transcripts never leave this Mac.'}
      </p>
      <ol>
        <Step title="Recorder" done={!!recorder?.connected}>
          {recorder?.connected ? (
            <p>
              Running. It is separate from this window, so a crash here cannot cost you a recording.
            </p>
          ) : recorder?.needs_approval ? (
            <>
              <p>macOS has turned the recorder off. Allow Seatmate under “Allow in the Background”.</p>
              <button onClick={() => openSettings('login_items')}>Open Login Items</button>
            </>
          ) : (
            <p>
              {recorder?.problem ? `Not running: ${recorder.problem}. Still trying.` : 'Starting…'}
            </p>
          )}
        </Step>
        <SoundCheck
          recorder={recorder}
          done={setup.sound_checked}
          onSettings={openSettings}
          onProblem={onProblem}
        />
        <Model setup={setup} onProblem={onProblem} />
        {settings && (
          <>
            <Step title="Filler words" done={false}>
              <label className="check-line">
                <input
                  type="checkbox"
                  checked={settings.remove_fillers}
                  onChange={({ target }) =>
                    void onSave({ ...settings, remove_fillers: target.checked }, null).catch(
                      onProblem,
                    )
                  }
                />
                Leave “um”, “uh” and stumbles like “I I” out of new transcripts
              </label>
            </Step>
            <Step title="Summaries and minutes" done={!!settings.writer}>
              <WriterSetup settings={settings} onSave={onSave} />
            </Step>
          </>
        )}
      </ol>
    </div>
  )
}

function Step({ title, done, children }: { title: string; done: boolean; children: ReactNode }) {
  return (
    <li className={done ? 'done' : undefined}>
      <h2>
        {title}
        {done && <span className="tag good">Ready</span>}
      </h2>
      {children}
    </li>
  )
}

interface SoundProps {
  recorder: Recorder | undefined
  done: boolean
  onSettings: (pane: 'microphone' | 'system_audio') => void
  onProblem: (error: unknown) => void
}

function SoundCheck({ recorder, done, onSettings, onProblem }: SoundProps) {
  const [tracks, setTracks] = useState<Track[]>()
  const [heard, setHeard] = useState<Heard>()
  const [checking, setChecking] = useState(false)
  useEffect(() => on('check', setTracks), [])

  const check = async () => {
    setChecking(true)
    setHeard(undefined)
    try {
      setHeard(await api.checkSound())
    } catch (error) {
      onProblem(error)
    } finally {
      setChecking(false)
      setTracks(undefined)
    }
  }

  const level = (name: Track['name']) =>
    meter(tracks?.find((track) => track.name === name)?.level ?? 0)
  return (
    <Step title="Sound" done={done && !(heard && !(heard.mic && heard.system))}>
      <p>
        Seatmate needs to hear your microphone and what your Mac plays. macOS asks you for both the
        first time. The check plays a short sound and records nothing.
      </p>
      {checking && (
        <div className="check">
          <span>Me</span>
          <meter aria-label="Microphone" className="me" value={level('mic')} />
          <span>Others</span>
          <meter aria-label="Computer sound" className="others" value={level('system')} />
        </div>
      )}
      {heard && !heard.mic && (
        <div className="notice bad" role="alert">
          <p>Your microphone is silent. Check that Seatmate may use it and that it is not muted.</p>
          <button onClick={() => onSettings('microphone')}>Open microphone settings</button>
        </div>
      )}
      {heard && !heard.system && (
        <div className="notice bad" role="alert">
          <p>
            Seatmate could not hear your Mac. Allow it under “System Audio Recording Only”, then
            check again.
          </p>
          <button onClick={() => onSettings('system_audio')}>Open audio settings</button>
        </div>
      )}
      {heard?.problems.map((problem) => (
        <p key={problem} className="note bad">
          {problem}
        </p>
      ))}
      <button
        className={done ? undefined : 'primary'}
        disabled={checking || !recorder?.connected || !!recorder.recording}
        onClick={() => void check()}
      >
        {checking ? 'Listening…' : done ? 'Check again' : 'Check the sound'}
      </button>
    </Step>
  )
}

function Model({ setup, onProblem }: Pick<Props, 'setup' | 'onProblem'>) {
  const megabytes = (bytes: number) => Math.round(bytes / 1e6)
  const total = megabytes(setup.model_bytes)
  return (
    <Step title="Speech model" done={setup.model_installed}>
      <p>
        Turns speech into text on this Mac: {setup.model_name}, {setup.model_licence}.
        {!setup.model_installed && ` A one-time download of ${total} MB.`}
      </p>
      {setup.downloading ? (
        <>
          <progress aria-label="Download" max={setup.model_bytes} value={setup.downloaded_bytes} />
          <p className="note time">
            {megabytes(setup.downloaded_bytes)} of {total} MB
          </p>
        </>
      ) : (
        !setup.model_installed && (
          <>
            {setup.download_error && (
              <p className="note bad" role="alert">
                {setup.download_error}. What has arrived is kept.
              </p>
            )}
            <button className="primary" onClick={() => void api.installModel().catch(onProblem)}>
              {setup.download_error || setup.downloaded_bytes > 0 ? 'Continue download' : 'Download'}
            </button>
          </>
        )
      )}
      {setup.engine_problem && <p className="note bad">Not running: {setup.engine_problem}</p>}
    </Step>
  )
}
