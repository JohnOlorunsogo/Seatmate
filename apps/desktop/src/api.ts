// Everything the window asks of the app. The Rust side is in src-tauri/src.
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export type Speaker = 'me' | 'others'

export type Progress =
  | { name: 'waiting' }
  | { name: 'transcribing'; done: number; total: number }
  | { name: 'ready' }
  | { name: 'failed'; error: string }

export interface Meeting {
  id: string
  title: string | null
  started_unix_ms: number
  duration_ms: number
  interrupted: boolean
  consent: string | null
  state: Progress
}

export interface Line {
  speaker: Speaker
  start_ms: number
  end_ms: number
  text: string
}

export interface Transcript {
  model: string
  lines: Line[]
}

export interface Hit {
  meeting_id: string
  speaker: Speaker
  start_ms: number
  excerpt: string
}

export interface Track {
  name: 'mic' | 'system'
  state: 'opening' | 'recording' | 'finished' | 'failed'
  level: number
  warning: string | null
  /** Complete silence for this long, after there was sound. */
  pause_ms?: number
}

export interface Recording {
  id: string
  elapsed_ms: number
  warnings: string[]
  tracks: Track[]
}

export interface Recorder {
  connected: boolean
  needs_approval: boolean
  problem: string | null
  recording: Recording | null
  notice: string | null
}

export interface Setup {
  sound_checked: boolean
  model_name: string
  model_licence: string
  model_bytes: number
  model_installed: boolean
  downloading: boolean
  downloaded_bytes: number
  download_error: string | null
  engine_problem: string | null
}

export interface Heard {
  mic: boolean
  system: boolean
  problems: string[]
}

export type SettingsPane = 'microphone' | 'system_audio' | 'login_items'

interface Events {
  recorder: Recorder
  library: null
  setup: Setup
  check: Track[]
  ask_to_record: null
  ask_to_quit: null
  problem: string
}

export const api = {
  meetings: () => invoke<Meeting[]>('meetings'),
  transcript: (id: string) => invoke<Transcript | null>('transcript', { id }),
  rename: (id: string, title: string) => invoke<void>('rename', { id, title }),
  correct: (id: string, position: number, before: string, after: string) =>
    invoke<void>('correct', { id, position, before, after }),
  search: (words: string) => invoke<Hit[]>('search', { words }),
  retry: (id: string) => invoke<void>('retry', { id }),
  delete: (id: string) => invoke<void>('delete', { id }),
  export: (id: string, heading: string) => invoke<boolean>('export', { id, heading }),
  recorder: () => invoke<Recorder>('recorder'),
  start: (consent: string) => invoke<void>('start', { consent }),
  stop: () => invoke<string | null>('stop'),
  setup: () => invoke<Setup>('setup'),
  installModel: () => invoke<void>('install_model'),
  checkSound: () => invoke<Heard>('check_sound'),
  openSettings: (pane: SettingsPane) => invoke<void>('open_settings', { pane }),
  quit: () => invoke<void>('quit'),
}

/** Returns a function that stops listening. */
export function on<E extends keyof Events>(event: E, handler: (payload: Events[E]) => void) {
  const listening = listen<Events[E]>(event, ({ payload }) => handler(payload))
  return () => void listening.then((stop) => stop())
}

export const audio = { url: (id: string) => `seatmate-audio://localhost/${id}` }
