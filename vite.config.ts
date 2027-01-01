import { fileURLToPath } from 'node:url'
import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

const path = (relative: string): string => fileURLToPath(new URL(relative, import.meta.url))

// Set by `tauri android dev`: the phone reaches the dev server over the network.
const host = process.env.TAURI_DEV_HOST

export default defineConfig({
  plugins: [react()],
  resolve: { alias: { '@shared': path('./src/shared'), '@': path('./src') } },
  // Keeps the Rust compiler's output on screen next to Vite's.
  clearScreen: false,
  server: {
    // The port tauri.conf.json points the window at.
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: 'ws', host, port: 1421 } : undefined,
    watch: { ignored: ['**/src-tauri/**', '**/crates/**', '**/target/**'] }
  },
  test: {
    include: ['tests/**/*.test.ts'],
    environment: 'node'
  }
})
