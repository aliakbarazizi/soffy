import {
  CircleAlert,
  CornerLeftUp,
  File as FileIcon,
  Folder,
  Link as LinkIcon,
  RefreshCw
} from 'lucide-react'
import { useRef, type ReactNode } from 'react'
import { showMenu, type MenuItems } from '../components/ContextMenu'
import { useApp } from '../store'
import { formatBytes, formatDate } from '../ui'
import type { Entry, Pane, Side } from './panes'

function permissions(mode: number): string {
  const bits = 'rwxrwxrwx'
  return [...bits].map((char, i) => (mode & (1 << (8 - i)) ? char : '-')).join('')
}

/** One side of the file manager: where it is, and what is there. */
export function FilePane(props: {
  side: Side
  pane: Pane
  /** The pane the toolbar and the keyboard act on. */
  active: boolean
  /** A server pane can only be used while connected. */
  ready: boolean
  touch: boolean
  /** What leads the pane's bar: whose files these are. */
  lead: ReactNode
  pathLabel: string
  /** Shown while files from outside the window hover over it. */
  dropHint: string | null
  onActivate(): void
  onOpenFile(entry: Entry): void
  onCommitName(): void
  onRemove(): void
  /** A press on a row, which becomes a drag once the pointer moves. */
  onArmDrag(entry: Entry, event: React.PointerEvent): void
  /** The right-click menu for these rows, or for the folder itself when there are none. */
  menu(entries: Entry[] | null): MenuItems
}): ReactNode {
  const { pane, touch } = props
  const server = pane.kind === 'server'
  // On a Mac, Ctrl+click is the right button: it opens the menu, and Cmd adds to the selection.
  const mac = useApp((s) => s.info?.platform === 'darwin')
  const secondary = (event: React.MouseEvent): boolean =>
    event.button !== 0 || (mac && event.ctrlKey)
  const list = useRef<HTMLDivElement>(null)
  // A finger has no double-click: a second tap on the selected folder opens it.
  const tapped = useRef('')
  // A press on one of several selected rows keeps them all until it is
  // released: it may be the start of dragging the lot.
  const narrow = useRef('')

  const go = (path: string): void => pane.go(path || (server ? '/' : '~'))

  const reveal = (path: string | null): void => {
    if (!path) return
    list.current
      ?.querySelector(`[data-path="${CSS.escape(path)}"]`)
      ?.scrollIntoView({ block: 'nearest' })
  }

  const onKeyDown = (event: React.KeyboardEvent): void => {
    if (pane.renaming || pane.creating || event.target !== list.current) return
    const mod = event.metaKey || event.ctrlKey
    const one = pane.chosen.length === 1 ? pane.chosen[0] : null
    if (mod && event.key.toLowerCase() === 'a') {
      event.preventDefault()
      pane.selectAll()
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const down = event.key === 'ArrowDown'
      // With Cmd or Ctrl the arrows go through folders instead of rows.
      if (!mod) reveal(pane.step(down ? 1 : -1, event.shiftKey))
      else if (down && one?.isDir) go(one.path)
      else if (!down && pane.parent) go(pane.parent)
    } else if (event.key === 'Home' || event.key === 'End') {
      event.preventDefault()
      reveal(pane.step(event.key === 'End' ? Infinity : -Infinity, event.shiftKey))
    } else if (event.key === 'Enter' && one) {
      if (one.isDir) go(one.path)
      else props.onOpenFile(one)
    } else if (event.key === 'F2' && one && server) {
      pane.startRename(one)
    } else if (event.key === 'Delete' || (event.key === 'Backspace' && event.metaKey)) {
      props.onRemove()
    } else if (event.key === 'Escape') {
      pane.clear()
    }
  }

  // A press selects; it must never start a text range, shift-click and drag
  // included. That also keeps the focus from moving, so the list takes it.
  const own = (event: React.MouseEvent): void => {
    event.preventDefault()
    list.current?.focus()
  }

  const nameInput = (
    <input
      className="input"
      value={pane.nameText}
      autoFocus
      spellCheck={false}
      aria-label="Name"
      onFocus={(e) => e.target.select()}
      onChange={(e) => pane.setNameText(e.target.value)}
      onBlur={props.onCommitName}
      onKeyDown={(e) => {
        if (e.key === 'Enter') props.onCommitName()
        if (e.key === 'Escape') pane.stopNaming()
      }}
    />
  )

  return (
    <div
      className={`file-pane ${pane.kind} ${props.active ? 'active' : ''}`}
      data-side={props.side}
      onFocusCapture={props.onActivate}
      onMouseDownCapture={props.onActivate}
    >
      <div className="pane-bar">
        {props.lead}
        <button
          className="icon-btn"
          title="Up one folder"
          aria-label="Up one folder"
          disabled={!props.ready || !pane.parent}
          onClick={() => pane.parent && go(pane.parent)}
        >
          <CornerLeftUp size={16} />
        </button>
        <button
          className="icon-btn"
          title="Refresh"
          aria-label="Refresh"
          disabled={!props.ready || !pane.cwd}
          onClick={() => go(pane.cwd)}
        >
          <RefreshCw size={15} />
        </button>
        <form
          className="pathbar"
          onSubmit={(e) => {
            e.preventDefault()
            go(pane.pathText.trim())
          }}
        >
          <input
            className="input"
            value={pane.pathText}
            disabled={!props.ready}
            spellCheck={false}
            aria-label={props.pathLabel}
            onChange={(e) => pane.setPathText(e.target.value)}
          />
        </form>
      </div>

      <div
        className="files"
        ref={list}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onMouseDown={(e) => {
          if (e.target !== e.currentTarget) return
          own(e)
          if (!secondary(e)) pane.clear()
        }}
        onContextMenu={(e) => {
          // A name being typed keeps the menu of a text field.
          if (e.target instanceof HTMLInputElement) return
          list.current?.focus()
          showMenu(e, props.menu(null))
        }}
      >
        <div className="file-head">
          <span>Name</span>
          <span style={{ textAlign: 'right' }}>Size</span>
          <span>Modified</span>
          {server && <span>Permissions</span>}
        </div>

        {pane.creating && (
          <div className="file-row dir">
            <div className="file-name">
              <Folder size={15} />
              {nameInput}
            </div>
          </div>
        )}

        {pane.visible.map((entry) => (
          <div
            key={entry.path}
            className={`file-row ${entry.isDir ? 'dir' : ''} ${pane.selected.has(entry.path) ? 'selected' : ''}`}
            data-path={entry.path}
            data-dir={entry.isDir ? '' : undefined}
            onPointerDown={(e) => {
              // A finger scrolls the list; only a mouse or a pen drags.
              if (!secondary(e) && e.pointerType !== 'touch' && pane.renaming !== entry.path) {
                props.onArmDrag(entry, e)
              }
            }}
            onMouseDown={(e) => {
              if (pane.renaming === entry.path) return
              own(e)
              if (secondary(e)) return
              tapped.current =
                pane.selected.size === 1 && pane.selected.has(entry.path) ? entry.path : ''
              const how = e.shiftKey ? 'range' : e.metaKey || e.ctrlKey ? 'toggle' : 'one'
              narrow.current =
                how === 'one' && pane.selected.size > 1 && pane.selected.has(entry.path)
                  ? entry.path
                  : ''
              if (!narrow.current) pane.pick(entry, how)
            }}
            onClick={() => {
              if (narrow.current === entry.path) {
                narrow.current = ''
                pane.pick(entry, 'one')
              }
              if (touch && !pane.renaming && entry.isDir && tapped.current === entry.path) {
                go(entry.path)
              }
            }}
            onDoubleClick={() => {
              if (pane.renaming || touch) return
              if (entry.isDir) go(entry.path)
              else props.onOpenFile(entry)
            }}
            onContextMenu={(e) => {
              if (e.target instanceof HTMLInputElement) return
              // The menu is about the selection when the row is part of it, else about the row.
              const among = pane.selected.has(entry.path)
              if (!among) pane.pick(entry, 'one')
              list.current?.focus()
              showMenu(e, props.menu(among ? pane.chosen : [entry]))
            }}
          >
            <div className="file-name">
              {entry.isLink ? (
                <LinkIcon size={15} />
              ) : entry.isDir ? (
                <Folder size={15} />
              ) : (
                <FileIcon size={15} />
              )}
              {pane.renaming === entry.path ? (
                nameInput
              ) : (
                <span className="truncate">{entry.name}</span>
              )}
            </div>
            <span className="num">{entry.isDir ? '' : formatBytes(entry.size)}</span>
            <span className="muted truncate" style={{ fontSize: 12 }}>
              {formatDate(entry.mtime)}
            </span>
            {server && <span className="mono muted">{permissions(entry.mode ?? 0)}</span>}
          </div>
        ))}

        {props.ready &&
          !pane.loading &&
          !pane.error &&
          pane.cwd !== '' &&
          pane.visible.length === 0 &&
          !pane.creating && (
            <div className="empty" style={{ marginTop: '8vh' }}>
              <Folder size={30} />
              <h3>{pane.entries.length === 0 ? 'This folder is empty' : 'Only hidden files here'}</h3>
              {server && <p className="desktop-only">Drop files here to upload them.</p>}
            </div>
          )}

        {pane.error && (
          <div className="empty" style={{ marginTop: '8vh' }}>
            <CircleAlert size={30} />
            <h3>These files cannot be shown</h3>
            <p>{pane.error}</p>
            <div className="empty-actions">
              <button className="btn small" onClick={() => go(pane.pathText.trim())}>
                Try again
              </button>
            </div>
          </div>
        )}

        {props.dropHint && <div className="drop-hint">{props.dropHint}</div>}
      </div>
    </div>
  )
}
