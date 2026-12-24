// Made-up meetings for working on the screens in a normal browser. Never part of the app.
import { emit } from '@tauri-apps/api/event'
import { mockIPC } from '@tauri-apps/api/mocks'
import { audio } from './api'
import type { Heard, Hit, Line, Meeting, Recorder, Setup, Track } from './api'

const MINUTE = 60_000
const minutesAgo = (minutes: number) => Date.now() - minutes * MINUTE

const TALK: [Line['speaker'], string][] = [
  ['me', 'Good morning, Amaka. Can you hear me well?'],
  ['others', 'Yes, very clearly. Kwame is joining from Accra in a minute, he is just finishing another call.'],
  ['me', 'No problem. Shall we start with the delivery dates?'],
  ['others', 'Let’s do that. The first container clears the port on Tuesday, so the shops should have stock by Friday at the latest.'],
  ['others', 'That is if the papers go in today.'],
  ['me', 'I will send the papers before lunch. Who signs for the second container?'],
  ['others', 'Kwame does. He needs the invoice number first.'],
  ['me', 'Okay.'],
  ['others', 'And the budget: we are about four percent over, mostly fuel. I would rather tell the client now than in January.'],
  ['me', 'Agreed. I’ll write to them this afternoon and copy both of you.'],
]

const lines: Line[] = Array.from({ length: 6 }, () => TALK)
  .flat()
  .map(([speaker, text], i) => ({ speaker, text, start_ms: 4_000 + i * 30_000, end_ms: 4_000 + i * 30_000 + text.length * 190 }))

const meeting = (id: string, ago: number, length: number, more: Partial<Meeting> = {}): Meeting => ({
  id, title: null, started_unix_ms: minutesAgo(ago), duration_ms: length * MINUTE,
  interrupted: false, consent: 'everyone agreed', state: { name: 'ready' }, ...more,
})
const meetings: Meeting[] = [
  meeting('new', 12, 8, { state: { name: 'transcribing', done: 7, total: 19 } }),
  meeting('delivery', 95, 31, { title: 'Delivery dates with Amaka and Kwame' }),
  meeting('failed', 60 * 26, 47, { state: { name: 'failed', error: 'the transcription engine crashed 3 times in a row' } }),
  meeting('recovered', 60 * 28, 62, { title: 'Interview: operations lead', interrupted: true }),
  meeting('waiting', 60 * 24 * 6, 25, { state: { name: 'waiting' } }),
]

const setup: Setup = {
  sound_checked: false,
  model_name: 'Parakeet TDT v3, compressed', model_licence: 'CC-BY-4.0 (NVIDIA)',
  model_bytes: 660_024_212, model_installed: true, downloading: false, downloaded_bytes: 0,
  download_error: null, engine_problem: null,
}
const recorder: Recorder = { connected: true, needs_approval: false, problem: null, recording: null, notice: null }

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms))
const voice = (time: number, talks: boolean) => (talks ? 0.05 + 0.4 * Math.abs(Math.sin(time * 5) * Math.sin(time * 1.7)) : 0.002)
const track = (name: Track['name'], level: number): Track => ({ name, state: 'recording', level, warning: null })
const tracks = (seconds: number) => {
  const mine = Math.floor(seconds / 4) % 2 === 0
  return [track('mic', voice(seconds, mine)), track('system', voice(seconds, !mine))]
}

let timer: ReturnType<typeof setInterval> | undefined
const commands: Record<string, (args: any) => unknown> = {
  meetings: () => structuredClone(meetings),
  transcript: ({ id }) => (['delivery', 'recovered'].includes(id) ? { model: 'demo', lines: structuredClone(lines) } : null),
  rename: ({ id, title }) => {
    meetings.find((meeting) => meeting.id === id)!.title = title || null
    void emit('library')
  },
  correct: ({ position, after }) => void (lines[position]!.text = after),
  search: ({ words }): Hit[] =>
    lines
      .filter((line) => line.text.toLowerCase().includes(words.toLowerCase()))
      .slice(0, 8)
      .map((line) => ({
        meeting_id: 'delivery', speaker: line.speaker, start_ms: line.start_ms,
        excerpt: line.text.replace(new RegExp(words.replace(/\W/g, '\\$&'), 'i'), '[$&]'),
      })),
  retry: () => {},
  delete: async ({ id }) => {
    await wait(300)
    meetings.splice(meetings.findIndex((meeting) => meeting.id === id), 1)
    void emit('library')
  },
  export: () => true,
  recorder: () => structuredClone(recorder),
  start: () => {
    const begun = Date.now()
    timer = setInterval(() => {
      const elapsed_ms = Date.now() - begun
      recorder.recording = { id: 'live', elapsed_ms, warnings: [], tracks: tracks(elapsed_ms / 1000) }
      void emit('recorder', structuredClone(recorder))
    }, 250)
  },
  stop: () => {
    clearInterval(timer)
    recorder.recording = null
    meetings.unshift(meeting('live', 0, 1, { state: { name: 'waiting' } }))
    void emit('library')
    void emit('recorder', structuredClone(recorder))
  },
  setup: () => ({ ...setup }),
  install_model: async () => {
    for (let done = 0; done <= 1; done += 0.05) {
      void emit('setup', { ...setup, downloading: done < 1, model_installed: false, downloaded_bytes: done * setup.model_bytes })
      await wait(200)
    }
    void emit('setup', setup)
  },
  check_sound: async (): Promise<Heard> => {
    for (let i = 0; i < 12; i++) {
      void emit('check', tracks(i / 4))
      await wait(250)
    }
    setup.sound_checked = !location.search.includes('deaf')
    void emit('setup', { ...setup })
    return { mic: true, system: setup.sound_checked, problems: [] }
  },
  open_settings: () => {},
  quit: () => {},
}

// Half an hour of silence, 8-bit at 8 kHz.
const samples = 31 * 60 * 8000
const wav = new DataView(new ArrayBuffer(44 + samples))
const text = (at: number, value: string) => [...value].forEach((c, i) => wav.setUint8(at + i, c.charCodeAt(0)))
text(0, 'RIFF')
wav.setUint32(4, 36 + samples, true)
text(8, 'WAVEfmt ')
;[16, 0x10001, 8000, 8000, 0x80001].forEach((value, i) => wav.setUint32(16 + 4 * i, value, true))
text(36, 'data')
wav.setUint32(40, samples, true)
new Uint8Array(wav.buffer, 44).fill(128)
const silence = URL.createObjectURL(new Blob([wav], { type: 'audio/wav' }))
audio.url = () => silence

mockIPC((command, args) => commands[command]?.(args), { shouldMockEvents: true })
// For trying out other states from the console or an address like `?setup`.
if (location.search.includes('setup')) setup.model_installed = false
Object.assign(window, { demo: { meetings, setup, recorder, emit } })
