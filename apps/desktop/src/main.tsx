import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { App } from './App'

// `npm run dev` in a normal browser shows the window with made-up meetings.
if (import.meta.env.DEV) await import('./demo')

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
