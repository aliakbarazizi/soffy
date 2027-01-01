import type { ReactNode } from 'react'
import { call } from '../api'
import { useApp } from '../store'

/**
 * Minimize, maximize and close, drawn by Soffy where it draws the title bar
 * too: on Windows, whose own bar would sit above the tabs. Nothing elsewhere.
 */
export function WindowControls(): ReactNode {
  const shown = useApp((s) => s.info?.platform === 'win32')
  const maximized = useApp((s) => s.maximized)
  if (!shown) return null
  const size = maximized ? 'Restore' : 'Maximize'
  return (
    // A press must not take the keyboard from the terminal: after maximizing,
    // typing goes on where it was.
    <div className="window-controls" onMouseDown={(e) => e.preventDefault()}>
      <button
        type="button"
        tabIndex={-1}
        aria-label="Minimize"
        title="Minimize"
        onClick={() => void call('window:minimize')}
      >
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 5.5h10" />
        </svg>
      </button>
      <button
        type="button"
        tabIndex={-1}
        aria-label={size}
        title={size}
        onClick={() => void call('window:toggleMaximize')}
      >
        <svg viewBox="0 0 10 10" aria-hidden="true">
          {maximized ? (
            <path d="M2.5 2.5v-2h7v7h-2m-7-5h7v7h-7z" />
          ) : (
            <path d="M.5.5h9v9h-9z" />
          )}
        </svg>
      </button>
      <button
        type="button"
        tabIndex={-1}
        className="close"
        aria-label="Close"
        title="Close"
        onClick={() => void call('window:close')}
      >
        <svg viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 0l10 10M10 0L0 10" />
        </svg>
      </button>
    </div>
  )
}
