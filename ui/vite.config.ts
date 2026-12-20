import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// The Host header is kept: the backend compares it with the Origin.
const backend = { target: 'http://127.0.0.1:8080', changeOrigin: false }

export default defineConfig({
  plugins: [react()],
  server: { proxy: { '/api': backend, '/mcp': backend } },
})
