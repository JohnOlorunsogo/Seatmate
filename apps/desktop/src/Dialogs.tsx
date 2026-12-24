import { type ReactNode, useEffect, useRef, useState } from 'react'
import { api } from './api'

const NOTICE =
  "I'd like to record this call to get a written transcript. The recording stays on my computer. Is everyone okay with that?"

function Dialog({ onClose, children }: { onClose: () => void; children: ReactNode }) {
  const dialog = useRef<HTMLDialogElement>(null)
  // The browser's own dialog keeps the focus inside and closes on Escape.
  useEffect(() => {
    const element = dialog.current!
    element.showModal()
    return () => element.close()
  }, [])
  return (
    <dialog
      ref={dialog}
      aria-labelledby="dialog-title"
      onCancel={(event) => {
        event.preventDefault()
        onClose()
      }}
    >
      {children}
    </dialog>
  )
}

interface ConsentProps {
  onClose: () => void
  onProblem: (error: unknown) => void
}

export function ConsentDialog({ onClose, onProblem }: ConsentProps) {
  const [copied, setCopied] = useState(false)
  const [starting, setStarting] = useState(false)

  const start = async (consent: string) => {
    setStarting(true)
    try {
      await api.start(consent)
    } catch (error) {
      onProblem(error)
    }
    onClose()
  }

  return (
    <Dialog onClose={onClose}>
      <h2 id="dialog-title">Does everyone know?</h2>
      <p>
        Many places require everyone on a call to agree before it is recorded. You can paste this
        into the meeting chat:
      </p>
      <div className="chat-notice">
        <p>{NOTICE}</p>
        <button
          onClick={() =>
            void navigator.clipboard.writeText(NOTICE).then(() => setCopied(true), onProblem)
          }
        >
          {copied ? 'Copied' : 'Copy'}
        </button>
      </div>
      <div className="actions">
        <button disabled={starting} onClick={onClose}>
          Cancel
        </button>
        <button disabled={starting} onClick={() => void start('only me')}>
          It’s only me
        </button>
        <button className="primary" disabled={starting} onClick={() => void start('everyone agreed')}>
          Everyone agreed, record
        </button>
      </div>
    </Dialog>
  )
}

interface DeleteProps {
  title: string
  hasTranscript: boolean
  onClose: () => void
  onDelete: () => Promise<void>
}

export function DeleteDialog({ title, hasTranscript, onClose, onDelete }: DeleteProps) {
  const [deleting, setDeleting] = useState(false)
  return (
    <Dialog onClose={onClose}>
      <h2 id="dialog-title">Delete “{title}”?</h2>
      <p>
        The recording moves to the Trash.
        {hasTranscript &&
          ' The transcript and your corrections are deleted for good. Export them first if you want to keep them.'}
      </p>
      <div className="actions">
        <button disabled={deleting} onClick={onClose}>
          Cancel
        </button>
        <button
          className="primary"
          disabled={deleting}
          onClick={() => {
            setDeleting(true)
            void onDelete().finally(onClose)
          }}
        >
          Delete
        </button>
      </div>
    </Dialog>
  )
}

export function QuitDialog({ onClose, onQuit }: { onClose: () => void; onQuit: () => void }) {
  return (
    <Dialog onClose={onClose}>
      <h2 id="dialog-title">Stop recording and quit?</h2>
      <p>
        What you have recorded so far is saved. To keep recording, close the window instead:
        Seatmate stays in the menu bar.
      </p>
      <div className="actions">
        <button onClick={onClose}>Keep recording</button>
        <button className="primary" onClick={onQuit}>
          Stop and quit
        </button>
      </div>
    </Dialog>
  )
}
