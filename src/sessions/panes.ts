import { useCallback, useMemo, useRef, useState } from 'react'
import type { LocalEntry } from '@shared/types'
import { ApiError, call, errorText } from '../api'
import { useApp } from '../store'

export type Side = 'left' | 'right'
/** Where a pane's files are: on the server of the tab, or on this device. */
export type PaneKind = 'server' | 'local'

/** A row of either pane. Only a server tells permissions. */
export type Entry = LocalEntry & { mode?: number }

/** Remote paths always use `/`, whatever this device uses. */
export const remoteParent = (path: string): string => {
  const trimmed = path.replace(/\/+$/, '')
  const cut = trimmed.lastIndexOf('/')
  return cut <= 0 ? '/' : trimmed.slice(0, cut)
}

export const remoteJoin = (dir: string, name: string): string =>
  dir.endsWith('/') ? dir + name : `${dir}/${name}`

export const validName = (name: string): boolean =>
  name.length > 0 && name !== '.' && name !== '..' && !name.includes('/')

/**
 * One pane of the file manager: the folder it shows, what is selected in it,
 * and the name being typed. The tab owns two or three of these.
 */
export function usePane(
  kind: PaneKind,
  session: { readonly current: string },
  showHidden: boolean,
  onLost: () => void
) {
  const toast = useApp((s) => s.toast)
  // Empty until a folder has been listed.
  const [cwd, setCwd] = useState('')
  const [parent, setParent] = useState<string | null>(null)
  const [pathText, setPathText] = useState('')
  const [entries, setEntries] = useState<Entry[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [anchor, setAnchor] = useState<string | null>(null)
  const [cursor, setCursor] = useState<string | null>(null)
  const [renaming, setRenaming] = useState<string | null>(null)
  const [creating, setCreating] = useState(false)
  const [nameText, setNameText] = useState('')
  // Only the answer to the latest request is shown.
  const request = useRef(0)
  const shown = useRef('')
  shown.current = cwd
  const naming = useRef<{ target: string | null; creating: boolean } | null>(null)

  const load = useCallback(
    async (path: string): Promise<void> => {
      const ticket = ++request.current
      setLoading(true)
      try {
        const listing: { path: string; parent: string | null; entries: Entry[] } =
          kind === 'local'
            ? await call('local:list', path)
            : {
                path,
                parent: path === '/' ? null : remoteParent(path),
                entries: await call('sftp:list', session.current, path)
              }
        if (ticket !== request.current) return
        const still = new Set(listing.entries.map((e) => e.path))
        setEntries(listing.entries)
        setCwd(listing.path)
        setParent(listing.parent)
        setPathText(listing.path)
        setError(null)
        setSelected((previous) => new Set([...previous].filter((p) => still.has(p))))
      } catch (err) {
        if (ticket !== request.current) return
        if (err instanceof ApiError && err.code === 'SFTP_CLOSED') onLost()
        // Nothing on screen yet: the pane itself says what went wrong.
        else if (!shown.current) setError(errorText(err))
        else {
          toast('error', errorText(err))
          setPathText(shown.current)
        }
      } finally {
        if (ticket === request.current) setLoading(false)
      }
    },
    [kind, session, toast, onLost]
  )

  /** Back to showing nothing, for a new connection. */
  const reset = useCallback((): void => {
    request.current++
    naming.current = null
    setCwd('')
    setParent(null)
    setPathText('')
    setEntries([])
    setSelected(new Set())
    setError(null)
    setLoading(false)
    setRenaming(null)
    setCreating(false)
  }, [])

  const visible = useMemo(
    () => (showHidden ? entries : entries.filter((e) => !e.name.startsWith('.'))),
    [entries, showHidden]
  )
  const chosen = useMemo(() => visible.filter((e) => selected.has(e.path)), [visible, selected])

  const pick = (entry: Entry, how: 'one' | 'toggle' | 'range'): void => {
    setCursor(entry.path)
    if (how === 'range' && anchor) {
      const from = visible.findIndex((e) => e.path === anchor)
      const to = visible.findIndex((e) => e.path === entry.path)
      if (from !== -1 && to !== -1) {
        const [lo, hi] = from < to ? [from, to] : [to, from]
        setSelected(new Set(visible.slice(lo, hi + 1).map((e) => e.path)))
        return
      }
    }
    if (how === 'toggle') {
      const next = new Set(selected)
      if (next.has(entry.path)) next.delete(entry.path)
      else next.add(entry.path)
      setSelected(next)
    } else {
      setSelected(new Set([entry.path]))
    }
    setAnchor(entry.path)
  }

  /** Moves the keyboard's place in the list; returns the row it landed on. */
  const step = (delta: number, extend: boolean): string | null => {
    if (visible.length === 0) return null
    const at = visible.findIndex((e) => e.path === cursor)
    const from = at === -1 ? (delta > 0 ? -1 : visible.length) : at
    const entry = visible[Math.min(visible.length - 1, Math.max(0, from + delta))]
    pick(entry, extend ? 'range' : 'one')
    return entry.path
  }

  const stopNaming = (): void => {
    naming.current = null
    setRenaming(null)
    setCreating(false)
  }

  return {
    kind,
    cwd,
    parent,
    pathText,
    setPathText,
    entries,
    visible,
    chosen,
    selected,
    loading,
    error,
    renaming,
    creating,
    nameText,
    setNameText,
    load,
    reset,
    pick,
    step,
    stopNaming,
    /** Opens a folder; a name being typed is dropped. */
    go(path: string): void {
      stopNaming()
      void load(path)
    },
    selectAll: (): void => setSelected(new Set(visible.map((e) => e.path))),
    clear: (): void => setSelected(new Set()),
    startRename(entry: Entry): void {
      naming.current = { target: entry.path, creating: false }
      setCreating(false)
      setRenaming(entry.path)
      setNameText(entry.name)
    },
    startCreate(): void {
      naming.current = { target: null, creating: true }
      setRenaming(null)
      setCreating(true)
      setNameText('')
    },
    /** What was being named, handed out once: Enter and the blur that follows it must not both apply the name. */
    takeNaming(): { target: string | null; creating: boolean } | null {
      const taken = naming.current
      stopNaming()
      return taken
    }
  }
}

export type Pane = ReturnType<typeof usePane>
