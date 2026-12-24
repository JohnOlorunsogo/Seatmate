import { useCallback, useEffect, useRef, useState } from 'react'
import { type Reader, type Service, type Settings, type Writer, api } from './api'

const SERVICES: [Service, string, string][] = [
  ['lm_studio', 'LM Studio', 'http://localhost:1234/v1'],
  ['ollama', 'Ollama', 'http://localhost:11434'],
  ['other', 'Another service', ''],
]

interface Props {
  settings: Settings
  onSave: (settings: Settings, key: string | null) => Promise<void>
}

export function WriterSetup({ settings, onSave }: Props) {
  const saved = settings.writer
  const [draft, setDraft] = useState<Writer | null>(saved)
  /** `null` leaves the key in the Keychain as it is. */
  const [key, setKey] = useState<string | null>(null)
  const [models, setModels] = useState<string[]>()
  const [reader, setReader] = useState<Reader>()
  const [problem, setProblem] = useState<string>()
  const [state, setState] = useState<'loading' | 'saving' | 'trying' | { seconds: number }>()
  /** Answers to an earlier choice are ignored. */
  const latest = useRef(0)

  const load = useCallback(async (writer: Writer, key: string | null) => {
    const request = ++latest.current
    setState('loading')
    setProblem(undefined)
    try {
      const models = await api.models(writer, key)
      if (request !== latest.current) return
      setModels(models)
      if (models.length === 0) setProblem('No language model is installed there yet')
      // The first one is a good guess where there is only one.
      if (!writer.model && models.length === 1)
        setDraft((draft) => draft && { ...draft, model: models[0]! })
    } catch (error) {
      if (request === latest.current) setProblem(String(error))
    }
    if (request === latest.current) setState(undefined)
  }, [])

  useEffect(() => {
    if (saved) void load(saved, null)
    // Only when the page opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load])

  // Say where the text goes before anything is sent there.
  const { service, address, model } = draft ?? {}
  useEffect(() => {
    if (!service || !address) return setReader(undefined)
    let current = true
    const writer: Writer = { service, address, model: model ?? '', automatic: true }
    api.describe(writer).then(
      (reader) => current && setReader(reader),
      () => current && setReader(undefined),
    )
    return () => {
      current = false
    }
  }, [service, address, model])

  const change = (part: Partial<Writer>) => {
    setDraft((draft) => draft && { ...draft, ...part })
    if (typeof state === 'object') setState(undefined)
  }

  const choose = (service: Service | 'off') => {
    latest.current++
    setModels(undefined)
    setProblem(undefined)
    setState(undefined)
    setKey(null)
    if (service === 'off') return setDraft(null)
    const usual = SERVICES.find(([name]) => name === service)![2]
    const automatic = draft?.automatic ?? true
    const next =
      saved?.service === service ? saved : { service, address: usual, model: '', automatic }
    setDraft(next)
    // An address somebody is still typing must not receive anything, least of all a key.
    if (next.address) void load(next, null)
  }

  const save = async () => {
    latest.current++
    setProblem(undefined)
    setState('saving')
    try {
      await onSave({ ...settings, writer: draft }, key)
      setKey(null)
      if (!draft) return setState(undefined)
      setState('trying')
      setState({ seconds: await api.tryWriter() })
    } catch (error) {
      setState(undefined)
      setProblem(String(error))
    }
  }

  const changed = key !== null || JSON.stringify(draft) !== JSON.stringify(saved)
  const busy = state === 'saving' || state === 'trying'
  return (
    <>
      <p>
        A language model writes them from the transcript, right after each meeting. Seatmate comes
        without one: use a model on this Mac, or a service online with your own key.
      </p>
      <fieldset className="choice" disabled={busy}>
        <legend className="hidden">Language model</legend>
        {([['off', 'Off'], ...SERVICES] as const).map(([name, label]) => (
          <label key={name}>
            <input
              type="radio"
              name="service"
              checked={(draft?.service ?? 'off') === name}
              onChange={() => choose(name)}
            />
            {label}
          </label>
        ))}
      </fieldset>
      {draft && (
        <form
          className="writer"
          onSubmit={(event) => {
            event.preventDefault()
            void save()
          }}
        >
          <label htmlFor="address">Address</label>
          <input
            id="address"
            value={draft.address}
            placeholder="https://api.example.com/v1"
            spellCheck={false}
            autoComplete="off"
            onChange={(event) => change({ address: event.target.value })}
          />
          <label htmlFor="key">{draft.service === 'other' ? 'API key' : 'Key, if needed'}</label>
          <div>
            <input
              id="key"
              type="password"
              value={key ?? ''}
              placeholder={
                reader?.has_key && key === null ? 'Kept in your Keychain' : 'None'
              }
              autoComplete="off"
              onChange={(event) => setKey(event.target.value || null)}
            />
            {reader?.has_key && key === null && (
              <button type="button" onClick={() => setKey('')}>
                Remove
              </button>
            )}
          </div>
          <label htmlFor="model">Model</label>
          <div>
            {models?.length ? (
              <select
                id="model"
                value={draft.model}
                onChange={(event) => change({ model: event.target.value })}
              >
                <option value="" disabled>
                  Choose a model
                </option>
                {[...new Set([...models, draft.model].filter(Boolean))].map((name) => (
                  <option key={name}>{name}</option>
                ))}
              </select>
            ) : (
              <input
                id="model"
                value={draft.model}
                placeholder="Its name"
                spellCheck={false}
                autoComplete="off"
                onChange={(event) => change({ model: event.target.value })}
              />
            )}
            <button
              type="button"
              disabled={!draft.address || !!busy || state === 'loading'}
              onClick={() => void load(draft, key)}
            >
              {state === 'loading' ? 'Asking…' : 'Show models'}
            </button>
          </div>
          <label className="check-line">
            <input
              type="checkbox"
              checked={draft.automatic}
              onChange={(event) => change({ automatic: event.target.checked })}
            />
            Write as soon as a meeting is transcribed
          </label>
          {reader && (
            <p className={reader.reader ? 'where away' : 'where'}>
              {!reader.reader
                ? 'Transcripts stay on this Mac.'
                : `Transcripts are sent to ${reader.reader}${
                    reader.nearby ? ', in your own network' : ''
                  }. The audio is not.`}
            </p>
          )}
        </form>
      )}
      {problem && (
        <p className="note bad" role="alert">
          {problem}.
        </p>
      )}
      {typeof state === 'object' && (
        <p className="note" role="status">
          It works. The model answered in {Math.max(1, Math.round(state.seconds))} s.
        </p>
      )}
      {(changed || busy) && (
        <button
          className="primary"
          disabled={busy || (!!draft && !(draft.address.trim() && draft.model.trim()))}
          onClick={() => void save()}
        >
          {state === 'saving' ? 'Saving…' : state === 'trying' ? 'Trying it out…' : 'Save'}
        </button>
      )}
    </>
  )
}
