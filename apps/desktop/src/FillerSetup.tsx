import { useState } from 'react'
import { type Settings, api } from './api'

type List = 'fillers' | 'comma_fillers'

interface Props {
  settings: Settings
  onSave: (settings: Settings) => void
  onProblem: (error: unknown) => void
}

export function FillerSetup({ settings, onSave, onProblem }: Props) {
  const change = (list: List, words: string[]) => {
    const other = list === 'fillers' ? 'comma_fillers' : 'fillers'
    // A word added to one list leaves the other.
    const added = new Set(words.map((word) => word.toLowerCase()))
    onSave({
      ...settings,
      [list]: words,
      [other]: settings[other].filter((word) => !added.has(word.toLowerCase())),
    })
  }
  const reset = async () => {
    try {
      const { fillers, comma_fillers } = await api.usualSettings()
      onSave({ ...settings, fillers, comma_fillers })
    } catch (error) {
      onProblem(error)
    }
  }
  return (
    <>
      <label className="check-line">
        <input
          type="checkbox"
          checked={settings.remove_fillers}
          onChange={({ target }) => onSave({ ...settings, remove_fillers: target.checked })}
        />
        Leave these words, and stumbles like “I I”, out of new transcripts
      </label>
      {settings.remove_fillers && (
        <>
          <Words
            title="Always"
            note="For words that never mean anything when you say them."
            words={settings.fillers}
            onChange={(words) => change('fillers', words)}
          />
          <Words
            title="Only between commas"
            note="“It was, you know, late” is shortened. “Do you know him?” is not."
            words={settings.comma_fillers}
            onChange={(words) => change('comma_fillers', words)}
          />
          <button onClick={() => void reset()}>Restore the original list</button>
        </>
      )}
    </>
  )
}

interface WordsProps {
  title: string
  note: string
  words: string[]
  onChange: (words: string[]) => void
}

function Words({ title, note, words, onChange }: WordsProps) {
  const [draft, setDraft] = useState('')
  const has = (word: string) => words.some((other) => other.toLowerCase() === word.toLowerCase())
  const add = () => {
    // Several at once, separated by commas.
    const added = draft
      .split(',')
      .map((word) => word.trim())
      .filter((word) => word && !has(word))
    if (added.length > 0) onChange([...words, ...added])
    setDraft('')
  }
  return (
    <section className="words" aria-label={title}>
      <h3>{title}</h3>
      <p className="note">{note}</p>
      <ul>
        {words.map((word) => (
          <li key={word}>
            {word}
            <button
              aria-label={`Remove ${word}`}
              title="Remove"
              onClick={() => onChange(words.filter((other) => other !== word))}
            >
              <svg width="8" height="8" viewBox="0 0 8 8" aria-hidden="true">
                <path d="M1 1l6 6M7 1L1 7" />
              </svg>
            </button>
          </li>
        ))}
        {words.length === 0 && <li className="none">Nothing</li>}
      </ul>
      <form
        onSubmit={(event) => {
          event.preventDefault()
          add()
        }}
      >
        <input
          aria-label={`Add to “${title}”`}
          value={draft}
          placeholder="Add a word or phrase"
          maxLength={200}
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => setDraft(event.target.value)}
        />
        <button disabled={!draft.trim()}>Add</button>
      </form>
    </section>
  )
}
