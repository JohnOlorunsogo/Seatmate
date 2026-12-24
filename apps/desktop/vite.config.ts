import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [react()],
  // The oldest supported system is macOS 15, whose web view is Safari 18.
  build: { target: 'safari18' },
  server: { port: 5183, strictPort: true },
})
