import { useEffect, useRef, useSyncExternalStore } from 'react'

// Narrower than any desktop window can get (see `minWidth` in tauri.conf.json).
const narrow = window.matchMedia('(max-width: 720px)')
const watch = (changed: () => void): (() => void) => {
  narrow.addEventListener('change', changed)
  return () => narrow.removeEventListener('change', changed)
}

/** True on a phone-sized screen, where the app is laid out as a phone app. */
export function usePhone(): boolean {
  return useSyncExternalStore(watch, () => narrow.matches)
}

// What the system's Back closes, the one opened last first.
const closers: (() => void)[] = []

/** While `open`, Back closes this instead of leaving the app. */
export function useBack(close: () => void, open = true): void {
  const latest = useRef(close)
  latest.current = close
  useEffect(() => {
    if (!open) return
    const closer = (): void => latest.current()
    closers.push(closer)
    return () => void closers.splice(closers.indexOf(closer), 1)
  }, [open])
}

declare global {
  interface Window {
    /** Asked by the Android shell on Back. False: nothing to close, the app goes to the background. */
    soffyBack?(): boolean
    /** Told by the Android shell: the height of the status bar the page is drawn behind. */
    soffyInset?(top: number): void
    /** The Android shell itself, for what the page has to tell it. */
    soffyShell?: {
      /** How many sessions and tunnels are open: it keeps them connected in the background. */
      connected(open: number): void
    }
  }
}

// Remembered, so the next start is right from its first frame.
const INSET = 'soffy:inset-top'
const applyInset = (top: number): void =>
  document.documentElement.style.setProperty('--inset-top', `${top}px`)
window.soffyInset = (top) => {
  applyInset(top)
  localStorage.setItem(INSET, String(top))
}
applyInset(Number(localStorage.getItem(INSET)) || 0)

window.soffyBack = () => {
  const closer = closers[closers.length - 1]
  closer?.()
  return closer !== undefined
}
