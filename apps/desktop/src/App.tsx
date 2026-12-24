import { useCallback, useEffect, useRef, useState } from 'react'
import {
  type Meeting,
  type Reader,
  type Recorder,
  type Settings,
  type Setup,
  api,
  on,
} from './api'
import { ConsentDialog, QuitDialog } from './Dialogs'
import { Mark } from './Mark'
import { MeetingPage } from './MeetingPage'
import { RecordingPage } from './RecordingPage'
import { SetupPage, isReady } from './SetupPage'
import { Sidebar } from './Sidebar'

export type Page =
  | { name: 'recording' }
  | { name: 'setup' }
  /** `at_ms` is a search result to show. */
  | { name: 'meeting'; id: string; at_ms?: number }

export function App() {
  const [meetings, setMeetings] = useState<Meeting[]>()
  const [recorder, setRecorder] = useState<Recorder>()
  const [setup, setSetup] = useState<Setup>()
  const [settings, setSettings] = useState<Settings>()
  /** `null` if no language model is set up. */
  const [reader, setReader] = useState<Reader | null>(null)
  const [page, setPage] = useState<Page>()
  const [dialog, setDialog] = useState<'consent' | 'quit'>()
  const [problem, setProblem] = useState<string>()
  const [stopping, setStopping] = useState(false)
  const fail = useCallback((error: unknown) => setProblem(String(error)), [])

  const loadSettings = useCallback(async () => {
    const settings = await api.settings()
    setReader(settings.writer && (await api.describe(settings.writer)))
    setSettings(settings)
  }, [])

  // One after the other, or an older change could overwrite a newer one.
  const saving = useRef<Promise<unknown>>(Promise.resolve())
  const saveSettings = useCallback(
    (settings: Settings, key: string | null) => {
      // Shown at once, so that the next change builds on this one.
      setSettings(settings)
      const saved = saving.current.then(() => api.saveSettings(settings, key))
      const last = saved.catch(() => {})
      saving.current = last
      return saved.finally(async () => {
        if (saving.current === last) await loadSettings()
      })
    },
    [loadSettings],
  )

  useEffect(() => {
    const load = () => void api.meetings().then(setMeetings, fail)
    const stops = [
      on('recorder', setRecorder),
      on('setup', setSetup),
      on('library', load),
      on('ask_to_record', () => setDialog('consent')),
      on('ask_to_quit', () => setDialog('quit')),
      on('problem', setProblem),
    ]
    load()
    void api.recorder().then(setRecorder, fail)
    void api.setup().then(setSetup, fail)
    void loadSettings().catch(fail)
    return () => stops.forEach((stop) => stop())
  }, [fail, loadSettings])

  // A recording may be started or ended from the menu bar, or may have outlived the app.
  const recordingId = recorder?.recording?.id
  const lastRecording = useRef<string>(undefined)
  useEffect(() => {
    if (recordingId) {
      lastRecording.current = recordingId
      setDialog((open) => (open === 'consent' ? undefined : open))
      setPage({ name: 'recording' })
    } else if (recorder?.connected && lastRecording.current) {
      const id = lastRecording.current
      lastRecording.current = undefined
      setPage((page) => (page?.name === 'recording' ? { name: 'meeting', id } : page))
      setDialog((open) => (open === 'quit' ? undefined : open))
    }
  }, [recordingId, recorder?.connected])

  // What to show first: whatever is missing, or else the latest meeting.
  const ready = isReady(setup)
  const start: Page | undefined =
    setup && !ready
      ? { name: 'setup' }
      : meetings?.[0]
        ? { name: 'meeting', id: meetings[0].id }
        : undefined
  const shown = page ?? start

  const stop = async () => {
    setStopping(true)
    try {
      await api.stop()
    } catch (error) {
      fail(error)
    } finally {
      setStopping(false)
    }
  }

  const remove = async (id: string) => {
    try {
      await api.delete(id)
      setMeetings((shown) => shown?.filter((meeting) => meeting.id !== id))
      // On to the latest one, unless something else was opened meanwhile.
      const next = meetings?.find((meeting) => meeting.id !== id)
      setPage((page) =>
        page && !(page.name === 'meeting' && page.id === id)
          ? page
          : next && { name: 'meeting', id: next.id },
      )
    } catch (error) {
      fail(error)
    }
  }

  return (
    <div className="app">
      <Sidebar
        meetings={meetings}
        recorder={recorder}
        setupDone={ready}
        page={shown}
        onOpen={setPage}
        onRecord={() => setDialog('consent')}
        onProblem={fail}
      />
      <main>
        {/* The window has no title bar, so this is where to grab it. */}
        <div className="grip" data-tauri-drag-region />
        {problem && (
          <div className="notice bad" role="alert">
            <p>{problem}</p>
            <button onClick={() => setProblem(undefined)}>Dismiss</button>
          </div>
        )}
        {recorder?.notice && !recorder.recording && (
          <div className="notice bad" role="status">
            <p>The last recording ended early: {recorder.notice}</p>
          </div>
        )}
        {shown?.name === 'recording' ? (
          <RecordingPage recorder={recorder} stopping={stopping} onStop={() => void stop()} />
        ) : shown?.name === 'setup' && setup ? (
          <SetupPage
            setup={setup}
            settings={settings}
            reader={reader}
            recorder={recorder}
            onSave={saveSettings}
            onProblem={fail}
          />
        ) : shown?.name === 'meeting' ? (
          <MeetingPage
            key={shown.id}
            meeting={meetings?.find((meeting) => meeting.id === shown.id)}
            at_ms={shown.at_ms}
            setup={setup}
            reader={reader}
            onOpenSetup={() => setPage({ name: 'setup' })}
            onDelete={remove}
            onProblem={fail}
          />
        ) : (
          meetings &&
          setup && (
            <div className="empty">
              <Mark motion="drawn" />
              <h1>Nothing recorded yet</h1>
              <p>
                Join a call in any app, then press Record. Seatmate writes down both sides when
                you stop.
              </p>
            </div>
          )
        )}
      </main>
      {dialog === 'consent' && (
        <ConsentDialog reader={reader} onClose={() => setDialog(undefined)} onProblem={fail} />
      )}
      {dialog === 'quit' && (
        <QuitDialog
          onClose={() => setDialog(undefined)}
          onQuit={() => void api.quit().catch(fail)}
        />
      )}
    </div>
  )
}
