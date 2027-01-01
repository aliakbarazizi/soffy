import {
  ArrowDown,
  ArrowRightLeft,
  ArrowUp,
  CircleAlert,
  CircleCheck,
  Copy,
  Download,
  Eye,
  EyeOff,
  FolderInput,
  FolderOpen,
  FolderPlus,
  FolderUp,
  Pencil,
  RefreshCw,
  RotateCw,
  Server,
  Trash2,
  Upload
} from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import type { RemoteRef, Transfer } from '@shared/types'
import { ApiError, call, errorText, isCancelled, on } from '../api'
import type { MenuItems } from '../components/ContextMenu'
import { attempt, useApp, type SessionTab } from '../store'
import { Segmented, formatBytes } from '../ui'
import { FilePane } from './FilePane'
import {
  remoteJoin,
  usePane,
  validName,
  type Entry,
  type Pane,
  type PaneKind,
  type Side
} from './panes'

type Phase = 'connecting' | 'open' | 'closed'

/** Where a drag would land: a pane, the folder in it, and what to light up. */
interface DropTarget {
  to: Side
  dir: string
  element: Element | null
}

const toRef = (entry: Entry): RemoteRef => ({ path: entry.path, name: entry.name, isDir: entry.isDir })

/** The last part of a path of either kind, for naming a folder in a menu. */
const lastPart = (path: string): string => path.split(/[\\/]/).filter(Boolean).pop() ?? path

/** The click that ends a drag belongs to the drag, not to the row under it. */
function swallowClick(): void {
  const swallow = (event: MouseEvent): void => {
    event.stopPropagation()
    event.preventDefault()
  }
  window.addEventListener('click', swallow, { capture: true, once: true })
  setTimeout(() => window.removeEventListener('click', swallow, true), 0)
}

/** Whether the window is too narrow for two panes: the width the styles switch at. */
function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => window.matchMedia('(max-width: 720px)').matches)
  useEffect(() => {
    const query = window.matchMedia('(max-width: 720px)')
    const changed = (): void => setNarrow(query.matches)
    query.addEventListener('change', changed)
    return () => query.removeEventListener('change', changed)
  }, [])
  return narrow
}

function Transfers(props: { sessionId: string }): ReactNode {
  const all = useApp((s) => s.transfers)
  const transfers = useMemo(() => {
    const order = { active: 0, queued: 1, error: 2, done: 3 }
    return Object.values(all)
      .filter((t) => t.sessionId === props.sessionId)
      .sort((a, b) => order[a.state] - order[b.state])
  }, [all, props.sessionId])

  if (transfers.length === 0) return null
  const running = transfers.filter((t) => t.state === 'active' || t.state === 'queued').length
  const failed = transfers.filter((t) => t.state === 'error').length

  const detail = (t: Transfer): string =>
    t.state === 'done'
      ? formatBytes(t.size)
      : t.state === 'queued'
        ? 'Waiting'
        : t.state === 'error'
          ? 'Failed'
          : `${formatBytes(t.transferred)} / ${formatBytes(t.size)}`

  return (
    <div className="transfers">
      <div className="transfers-head">
        <span className="grow">
          {running > 0 ? `${running} transfer${running > 1 ? 's' : ''} in progress` : 'Transfers finished'}
          {failed > 0 && <span className="error-text"> · {failed} failed</span>}
        </span>
        <button className="btn ghost small" onClick={() => void call('sftp:clearTransfers')}>
          Clear finished
        </button>
      </div>
      <div className="transfers-list">
        {transfers.map((t) => (
          <div className="transfer" key={t.id} title={t.error ?? t.remotePath}>
            {t.state === 'error' ? (
              <CircleAlert size={14} color="var(--danger)" />
            ) : t.state === 'done' ? (
              <CircleCheck size={14} color="var(--accent)" />
            ) : t.direction === 'upload' ? (
              <ArrowUp size={14} />
            ) : (
              <ArrowDown size={14} />
            )}
            <span className="truncate">
              {t.name}
              {t.error && <span className="error-text"> — {t.error}</span>}
            </span>
            <div className={`progress ${t.state === 'error' ? 'error' : ''}`}>
              <div
                style={{
                  width: `${t.state === 'done' ? 100 : t.size ? Math.min(100, (t.transferred / t.size) * 100) : 0}%`
                }}
              />
            </div>
            <span className="num">{detail(t)}</span>
          </div>
        ))}
      </div>
    </div>
  )
}

export function SftpTab(props: { tab: SessionTab; active: boolean }): ReactNode {
  const { tab } = props
  const host = useApp((s) => s.vault?.hosts.find((h) => h.id === tab.hostId))
  const ask = useApp((s) => s.ask)
  const toast = useApp((s) => s.toast)
  const closeTab = useApp((s) => s.closeTab)
  const setTabStatus = useApp((s) => s.setTabStatus)
  const touch = useApp((s) => s.info?.platform === 'android' || s.info?.platform === 'ios')
  const mac = useApp((s) => s.info?.platform === 'darwin')
  // A second pane needs the room, and a pointer to drag between the two.
  const twoPanes = !useNarrow() && !touch

  const [phase, setPhase] = useState<Phase>('connecting')
  const [reason, setReason] = useState<string | null>(null)
  const [round, setRound] = useState(0)
  const [sessionId, setSessionId] = useState('')
  const [home, setHome] = useState('')
  const [showHidden, setShowHidden] = useState(false)
  const [rightKind, setRightKind] = useState<PaneKind>('local')
  const [front, setFront] = useState<Side>('left')
  // Files from outside the window are being dragged over it.
  const [dragging, setDragging] = useState(false)
  const session = useRef('')

  const lost = useCallback((): void => {
    setPhase('closed')
    setReason('The connection was lost.')
  }, [])
  // The right pane keeps its place on this device and on the server
  // separately, so switching between the two does not lose either.
  const left = usePane('server', session, showHidden, lost)
  const rightServer = usePane('server', session, showHidden, lost)
  const rightLocal = usePane('local', session, showHidden, lost)
  const right = rightKind === 'local' ? rightLocal : rightServer
  const side: Side = twoPanes ? front : 'left'
  const active = side === 'left' ? left : right
  // What the handlers of a drag read: they outlive the render they began in.
  const panes = useRef({ left, right })
  panes.current = { left, right }
  const serverPanes = (): Pane[] =>
    [panes.current.left, ...(twoPanes ? [panes.current.right] : [])].filter(
      (pane) => pane.kind === 'server' && pane.cwd !== ''
    )
  const reloadServer = (): void => serverPanes().forEach((pane) => void pane.load(pane.cwd))

  const { load: loadLeft, reset: resetLeft } = left
  const { reset: resetRight } = rightServer
  useEffect(() => {
    const id = crypto.randomUUID()
    let stale = false
    setSessionId(id)
    session.current = id
    setPhase('connecting')
    setReason(null)
    setHome('')
    resetLeft()
    resetRight()

    call('sftp:open', id, tab.hostId).then(
      ({ home }) => {
        if (stale) return
        setPhase('open')
        setHome(home)
        void loadLeft(home)
      },
      (err) => {
        if (stale) return
        setPhase('closed')
        setReason(isCancelled(err) ? 'Cancelled.' : errorText(err))
      }
    )
    return () => {
      stale = true
      void call('sftp:close', id)
    }
  }, [round, tab.hostId, loadLeft, resetLeft, resetRight])

  const open = phase === 'open'

  // The second pane fills in when it is first shown: this device's home
  // folder, or the folder the first pane is in.
  const rightEmpty = right.cwd === '' && !right.loading && right.error === null
  useEffect(() => {
    if (!twoPanes || !rightEmpty) return
    const pane = panes.current.right
    if (pane.kind === 'local') void pane.load('~')
    else if (open && home) void pane.load(panes.current.left.cwd || home)
  }, [twoPanes, rightEmpty, rightKind, open, home])

  // Refresh the listings when a transfer into a folder on screen finishes.
  const done = (direction: Transfer['direction']) => (s: { transfers: Record<string, Transfer> }) =>
    Object.values(s.transfers).filter(
      (t) => t.sessionId === sessionId && t.direction === direction && t.state === 'done'
    ).length
  const uploadsDone = useApp(done('upload'))
  const downloadsDone = useApp(done('download'))
  useEffect(() => {
    if (uploadsDone === 0 || !sessionId) return
    const timer = setTimeout(reloadServer, 300)
    return () => clearTimeout(timer)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [uploadsDone, sessionId])
  useEffect(() => {
    if (downloadsDone === 0 || !twoPanes) return
    const timer = setTimeout(() => {
      const pane = panes.current.right
      if (pane.kind === 'local' && pane.cwd) void pane.load(pane.cwd)
    }, 300)
    return () => clearTimeout(timer)
  }, [downloadsDone, twoPanes])

  // The tab shows this session's state.
  useEffect(() => setTabStatus(tab.id, phase), [tab.id, phase, setTabStatus])

  const refs = active.kind === 'server' ? active.chosen.map(toRef) : []
  // Where files from outside the panes go: the server pane in front, else the first.
  const uploadInto = active.kind === 'server' ? active : left

  /** Asks where to save. */
  const download = async (items: RemoteRef[]): Promise<void> => {
    if (items.length === 0) return
    await attempt(() => call('sftp:download', session.current, items))
  }

  /** Saves into a folder the pane of this device shows. */
  const downloadInto = async (items: RemoteRef[], dir: string): Promise<void> => {
    if (items.length === 0 || !dir) return
    await attempt(() => call('sftp:downloadTo', session.current, items, dir))
  }

  const upload = async (paths: string[], dir: string): Promise<void> => {
    if (paths.length === 0 || !dir) return
    // A pane already showing that folder knows what is in it; otherwise ask the server.
    const showing = serverPanes().find((pane) => pane.cwd === dir)
    const listing = showing
      ? showing.entries
      : await attempt(() => call('sftp:list', session.current, dir))
    if (!listing) return
    const names = new Set(listing.map((e) => e.name))
    const clashes = paths.map((p) => p.split(/[\\/]/).pop() ?? '').filter((n) => names.has(n))
    if (clashes.length > 0) {
      const ok = await ask({
        title: clashes.length === 1 ? `Replace ${clashes[0]}?` : `Replace ${clashes.length} items?`,
        message:
          `${clashes.slice(0, 6).join(', ')}${clashes.length > 6 ? '…' : ''} already ` +
          `exist${clashes.length === 1 ? 's' : ''} in ${showing ? 'this folder' : dir} on the server. ` +
          'Files with the same name are overwritten.',
        confirmLabel: 'Replace',
        danger: true
      })
      if (!ok) return
    }
    await attempt(() => call('sftp:upload', session.current, paths, dir))
  }

  // Files dropped on the window go to the folder shown in the tab in front.
  // The window reports drags itself; the page never sees a file's path otherwise.
  const dropped = useRef((_paths: string[]): void => {})
  dropped.current = (paths) => void upload(paths, uploadInto.cwd)
  const droppable = props.active && open
  useEffect(() => {
    if (!droppable) return setDragging(false)
    const offDrag = on('sftp:drag', setDragging)
    const offDrop = on('sftp:drop', (paths) => dropped.current(paths))
    return () => {
      offDrag()
      offDrop()
    }
  }, [droppable])

  const pickAndUpload = async (folders: boolean, dir: string): Promise<void> => {
    const paths = await attempt(() => call('sftp:pickUpload', folders))
    if (paths) await upload(paths, dir)
  }

  // With this device's pane in front, Upload sends what is selected there.
  const sendsSelection = active.kind === 'local' && active.chosen.length > 0
  const uploadClicked = (): Promise<void> =>
    sendsSelection
      ? upload(
          active.chosen.map((e) => e.path),
          left.cwd
        )
      : pickAndUpload(false, uploadInto.cwd)

  const remove = async (items: RemoteRef[]): Promise<void> => {
    if (items.length === 0) return
    const what = items.length === 1 ? items[0].name : `${items.length} items`
    const ok = await ask({
      title: `Delete ${what}?`,
      message:
        `This deletes ${items.length === 1 ? 'it' : 'them'} on ${host?.label ?? 'the server'}.` +
        (items.some((r) => r.isDir) ? '\nFolders are deleted with everything inside.' : '') +
        '\nThere is no undo.',
      confirmLabel: 'Delete',
      danger: true
    })
    if (!ok) return
    await attempt(() => call('sftp:remove', session.current, items))
    reloadServer()
  }

  const commitName = async (pane: Pane): Promise<void> => {
    const naming = pane.takeNaming()
    if (!naming) return
    const name = pane.nameText.trim()
    if (!validName(name)) {
      if (name) toast('error', 'A name cannot contain "/".')
      return
    }
    const path = remoteJoin(pane.cwd, name)
    const { target } = naming
    if (naming.creating) {
      await attempt(() => call('sftp:mkdir', session.current, path))
    } else if (target && path !== target) {
      await attempt(() => call('sftp:rename', session.current, target, path))
    } else {
      return
    }
    reloadServer()
  }

  const moveInto = async (items: Entry[], dir: string): Promise<void> => {
    let moved = 0
    let problem = ''
    for (const item of items) {
      try {
        await call('sftp:rename', session.current, item.path, remoteJoin(dir, item.name))
        moved++
      } catch (err) {
        problem ||= errorText(err)
        if (err instanceof ApiError && err.code === 'SFTP_CLOSED') break
      }
    }
    // There is no undo on a server: say what went where.
    if (moved > 0) toast('success', `Moved ${moved === 1 ? items[0].name : `${moved} items`} to ${dir}`)
    if (problem) {
      const stayed = items.length - moved
      toast('error', stayed === 1 ? problem : `${stayed} items were not moved. ${problem}`)
    }
    reloadServer()
  }

  /** Whether these rows of a server pane can be moved into that folder of the server. */
  const movable = (items: Entry[], from: string, dir: string): boolean =>
    // Not where they already are, and not a folder into itself.
    dir !== from &&
    !items.some((item) => item.isDir && (dir === item.path || dir.startsWith(`${item.path}/`)))

  // ---------- dragging rows between folders and panes ----------

  const root = useRef<HTMLDivElement>(null)
  const ghost = useRef<HTMLDivElement>(null)
  const endDrag = useRef<(() => void) | null>(null)
  useEffect(() => () => endDrag.current?.(), [])

  const dropTargetAt = (x: number, y: number, from: Side, items: Entry[]): DropTarget | null => {
    const hit = document.elementFromPoint(x, y)
    const paneElement = hit?.closest<HTMLElement>('.file-pane')
    if (!hit || !paneElement || !root.current?.contains(paneElement)) return null
    const to = paneElement.dataset.side as Side
    const source = panes.current[from]
    const target = panes.current[to]
    // This device's pane only hands files over and takes them in.
    if (!target.cwd || (source.kind === 'local' && target.kind === 'local')) return null
    const moving = source.kind === 'server' && target.kind === 'server'
    let dir = target.cwd
    let element: Element | null = paneElement.querySelector('.files')
    const row = hit.closest<HTMLElement>('.file-row[data-dir]')
    const folder = row?.dataset.path
    // A folder being dragged is not somewhere to drop it.
    if (row && folder && !(moving && items.some((item) => item.path === folder))) {
      dir = folder
      element = row
    }
    if (moving && !movable(items, source.cwd, dir)) return null
    return { to, dir, element }
  }

  const drop = async (from: Side, items: Entry[], target: DropTarget): Promise<void> => {
    const source = panes.current[from]
    if (source.kind === 'local') {
      await upload(
        items.map((item) => item.path),
        target.dir
      )
    } else if (panes.current[target.to].kind === 'local') {
      await downloadInto(items.map(toRef), target.dir)
    } else {
      await moveInto(items, target.dir)
    }
  }

  // Pointer events, not the browser's drag and drop: the window takes that
  // for files coming from outside, and the page never sees it.
  const armDrag = (from: Side, entry: Entry, event: React.PointerEvent): void => {
    endDrag.current?.()
    const origin = { x: event.clientX, y: event.clientY }
    const pointer = event.pointerId
    const list = event.currentTarget.closest<HTMLElement>('.files')
    // Set once the pointer has moved far enough to mean it.
    let items: Entry[] | null = null
    let target: DropTarget | null = null
    let lit: Element | null = null

    // The target is lit on the element itself: re-rendering two long
    // listings for every row the pointer passes would drag the drag.
    const light = (element: Element | null): void => {
      if (lit === element) return
      lit?.classList.remove('drop-target')
      element?.classList.add('drop-target')
      lit = element
    }
    const stop = (): void => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
      window.removeEventListener('pointercancel', stop)
      window.removeEventListener('blur', stop)
      window.removeEventListener('keydown', key, true)
      light(null)
      if (items) {
        document.body.classList.remove('dragging-files')
        if (ghost.current) ghost.current.hidden = true
        if (list?.hasPointerCapture(pointer)) list.releasePointerCapture(pointer)
      }
      endDrag.current = null
    }
    const move = (moved: PointerEvent): void => {
      // Released where the window could not see it.
      if (moved.buttons === 0) return stop()
      if (!items) {
        if (Math.hypot(moved.clientX - origin.x, moved.clientY - origin.y) < 5) return
        // A selected row takes the whole selection along; any other goes alone.
        const pane = panes.current[from]
        items = pane.selected.has(entry.path) ? pane.chosen : [entry]
        document.body.classList.add('dragging-files')
        if (ghost.current) {
          ghost.current.textContent = items.length === 1 ? items[0].name : `${items.length} items`
          ghost.current.hidden = false
        }
        // Keeps the drag alive while the pointer is outside the window.
        try {
          list?.setPointerCapture(pointer)
        } catch {
          // The press is already over; the next move ends the drag.
        }
      }
      if (ghost.current) {
        ghost.current.style.transform = `translate(${moved.clientX + 14}px, ${moved.clientY + 12}px)`
      }
      target = dropTargetAt(moved.clientX, moved.clientY, from, items)
      light(target?.element ?? null)
    }
    const up = (): void => {
      const dragged = items
      const landed = target
      stop()
      if (!dragged) return
      swallowClick()
      if (landed) void drop(from, dragged, landed)
    }
    const key = (pressed: KeyboardEvent): void => {
      if (pressed.key !== 'Escape' || !items) return
      pressed.preventDefault()
      pressed.stopPropagation()
      stop()
      swallowClick()
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
    window.addEventListener('pointercancel', stop)
    window.addEventListener('blur', stop)
    window.addEventListener('keydown', key, true)
    endDrag.current = stop
  }

  // ---------- what a right click offers ----------

  const where = (pane: Pane): string =>
    pane.kind === 'local' ? 'This device' : (host?.label ?? 'Server')

  const copyPath = (text: string): void =>
    void attempt(() => call('app:clipboardWrite', text), 'Path copied')

  const menuFor = (which: Side, pane: Pane, entries: Entry[] | null): MenuItems => {
    const onServer = pane.kind === 'server'
    const usable = pane.cwd !== '' && (!onServer || open)
    const other = twoPanes ? panes.current[which === 'left' ? 'right' : 'left'] : null
    const beside = other && other.cwd !== '' ? other : null
    const newFolder = onServer && {
      label: 'New folder',
      icon: <FolderPlus size={15} />,
      disabled: !usable,
      onSelect: () => pane.startCreate()
    }
    const refresh = {
      label: 'Refresh',
      icon: <RefreshCw size={15} />,
      disabled: !usable,
      onSelect: () => pane.go(pane.cwd)
    }
    // A click beside the rows is about the folder itself.
    if (!entries || entries.length === 0) {
      return [
        newFolder,
        onServer &&
          !touch && {
            label: 'Upload files…',
            icon: <Upload size={15} />,
            disabled: !usable,
            onSelect: () => void pickAndUpload(false, pane.cwd)
          },
        onServer &&
          !touch && {
            label: 'Upload a folder…',
            icon: <FolderUp size={15} />,
            disabled: !usable,
            onSelect: () => void pickAndUpload(true, pane.cwd)
          },
        refresh,
        '-',
        {
          label: 'Copy folder path',
          icon: <Copy size={15} />,
          disabled: pane.cwd === '',
          onSelect: () => copyPath(pane.cwd)
        },
        {
          label: 'Show dot-files',
          icon: <Eye size={15} />,
          checked: showHidden,
          onSelect: () => setShowHidden(!showHidden)
        }
      ]
    }

    const one = entries.length === 1 ? entries[0] : null
    const selection = entries.map(toRef)
    const count = one ? '' : ` ${entries.length} items`
    return [
      one?.isDir && {
        label: 'Open',
        icon: <FolderOpen size={15} />,
        hint: '↵',
        onSelect: () => pane.go(one.path)
      },
      // To the folder the other pane shows, without asking where.
      onServer &&
        beside?.kind === 'local' && {
          label: `Download${count} to ${lastPart(beside.cwd)}`,
          icon: <Download size={15} />,
          disabled: !usable,
          onSelect: () => void downloadInto(selection, beside.cwd)
        },
      onServer &&
        !touch && {
          label: `Download${count}…`,
          icon: <Download size={15} />,
          disabled: !usable,
          hint: one && !one.isDir ? '↵' : undefined,
          onSelect: () => void download(selection)
        },
      onServer &&
        beside?.kind === 'server' &&
        movable(entries, pane.cwd, beside.cwd) && {
          label: `Move${count} to ${lastPart(beside.cwd)}`,
          icon: <FolderInput size={15} />,
          disabled: !usable,
          onSelect: () => void moveInto(entries, beside.cwd)
        },
      !onServer &&
        beside?.kind === 'server' && {
          label: `Upload${count} to ${lastPart(beside.cwd)}`,
          icon: <Upload size={15} />,
          disabled: !open,
          onSelect: () =>
            void upload(
              entries.map((entry) => entry.path),
              beside.cwd
            )
        },
      onServer &&
        one && {
          label: 'Rename',
          icon: <Pencil size={15} />,
          hint: 'F2',
          disabled: !usable,
          onSelect: () => pane.startRename(one)
        },
      {
        label: one ? 'Copy path' : 'Copy paths',
        icon: <Copy size={15} />,
        onSelect: () => copyPath(entries.map((entry) => entry.path).join('\n'))
      },
      onServer && '-',
      onServer && {
        label: `Delete${count}`,
        icon: <Trash2 size={15} />,
        hint: mac ? '⌘⌫' : 'Del',
        danger: true,
        disabled: !usable,
        onSelect: () => void remove(selection)
      },
      '-',
      newFolder,
      refresh
    ]
  }

  const hint = (pane: Pane): string | null =>
    dragging && pane === uploadInto && pane.cwd ? `Drop to upload to ${pane.cwd}` : null

  const paneProps = (which: Side, pane: Pane) => ({
    side: which,
    pane,
    active: side === which,
    touch,
    dropHint: hint(pane),
    onActivate: () => setFront(which),
    onOpenFile: (entry: Entry) => {
      // A file on the server is downloaded; one on this device is already here.
      if (pane.kind === 'server') void download([toRef(entry)])
    },
    onCommitName: () => void commitName(pane),
    onRemove: () => void remove(pane.kind === 'server' ? pane.chosen.map(toRef) : []),
    onArmDrag: (entry: Entry, event: React.PointerEvent) => armDrag(which, entry, event),
    menu: (entries: Entry[] | null) => menuFor(which, pane, entries)
  })

  return (
    <div className="session">
      <div className="session-bar">
        <button
          className="btn small desktop-only"
          disabled={!open}
          title={sendsSelection ? `Upload the selection to ${left.cwd}` : undefined}
          onClick={() => void uploadClicked()}
        >
          <Upload size={13} /> Upload
        </button>
        <button
          className="icon-btn desktop-only"
          title="Upload a folder"
          aria-label="Upload a folder"
          disabled={!open}
          onClick={() => void pickAndUpload(true, uploadInto.cwd)}
        >
          <FolderUp size={16} />
        </button>
        <button
          className="icon-btn"
          title="New folder"
          aria-label="New folder"
          disabled={!open || active.kind !== 'server' || !active.cwd}
          onClick={() => active.startCreate()}
        >
          <FolderPlus size={16} />
        </button>
        <div className="sep desktop-only" />
        <button
          className="btn small desktop-only"
          disabled={!open || refs.length === 0}
          onClick={() => void download(refs)}
        >
          <Download size={13} /> Download
        </button>
        <button
          className="icon-btn"
          title="Rename (F2)"
          aria-label="Rename"
          disabled={!open || refs.length !== 1}
          onClick={() => active.chosen[0] && active.startRename(active.chosen[0])}
        >
          <Pencil size={15} />
        </button>
        <button
          className="icon-btn danger"
          title="Delete"
          aria-label="Delete"
          disabled={!open || refs.length === 0}
          onClick={() => void remove(refs)}
        >
          <Trash2 size={15} />
        </button>
        <div className="grow" />
        {twoPanes && (
          <span className="session-hint">
            <ArrowRightLeft size={13} />
            <span className="truncate">
              {rightKind === 'local'
                ? 'Drag files across to upload or download'
                : 'Drag files onto a folder or the other pane to move them'}
            </span>
          </span>
        )}
        <button
          className="icon-btn"
          title={showHidden ? 'Hide dot-files' : 'Show dot-files'}
          aria-label={showHidden ? 'Hide dot-files' : 'Show dot-files'}
          aria-pressed={showHidden}
          onClick={() => setShowHidden(!showHidden)}
        >
          {showHidden ? <Eye size={15} /> : <EyeOff size={15} />}
        </button>
      </div>

      <div className={`panes ${twoPanes ? 'two' : ''}`} ref={root}>
        <FilePane
          {...paneProps('left', left)}
          ready={open}
          pathLabel="Folder path"
          lead={
            twoPanes && (
              <span className="pane-where" title={host?.label}>
                <Server size={14} />
                <span className="truncate">{where(left)}</span>
              </span>
            )
          }
        />
        {twoPanes && (
          <FilePane
            key={rightKind}
            {...paneProps('right', right)}
            ready={right.kind === 'local' || open}
            pathLabel="Folder path of the second pane"
            lead={
              <Segmented<PaneKind>
                value={rightKind}
                onChange={setRightKind}
                options={[
                  { value: 'local', label: 'This device' },
                  { value: 'server', label: 'Server' }
                ]}
              />
            }
          />
        )}

        {phase !== 'open' && (
          <div className="term-overlay" style={{ background: 'var(--bg)' }}>
            {phase === 'connecting' ? (
              <div className="term-overlay-card">
                <div className="spinner" />
                <div>Connecting to {host?.label ?? 'host'}…</div>
              </div>
            ) : (
              <div className="term-overlay-card">
                <strong>Disconnected</strong>
                {reason && <div className="muted selectable">{reason}</div>}
                <div style={{ display: 'flex', gap: 8 }}>
                  {host && (
                    <button className="btn primary" onClick={() => setRound(round + 1)}>
                      <RotateCw size={14} /> Reconnect
                    </button>
                  )}
                  <button className="btn" onClick={() => closeTab(tab.id)}>
                    Close tab
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </div>

      {/* What is being dragged, next to the pointer. Filled and moved by the drag itself. */}
      <div className="drag-ghost" ref={ghost} hidden />

      <Transfers sessionId={sessionId} />

      <div className="status-line">
        {active.loading ? (
          <span>Loading…</span>
        ) : (
          <span>
            {twoPanes && `${where(active)} · `}
            {active.visible.length} item{active.visible.length === 1 ? '' : 's'}
            {active.chosen.length > 0 && ` · ${active.chosen.length} selected`}
            {!showHidden &&
              active.entries.length > active.visible.length &&
              ` · ${active.entries.length - active.visible.length} hidden`}
          </span>
        )}
        <span className="phone-only">Uploads and downloads are not on phones yet.</span>
      </div>
    </div>
  )
}
