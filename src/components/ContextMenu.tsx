import { Check, ChevronLeft, ChevronRight, EllipsisVertical } from 'lucide-react'
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode
} from 'react'
import { createPortal } from 'react-dom'
import { create } from 'zustand'
import { useBack, usePhone } from '../phone'

export interface MenuEntry {
  label: string
  /** A second, quieter line: shown where the menu is a sheet. */
  detail?: string
  icon?: ReactNode
  /** The key that does the same on the focused item, shown at the right. */
  hint?: string
  danger?: boolean
  disabled?: boolean
  /** Marks the current choice among the entries of a submenu. */
  checked?: boolean
  onSelect?(): void
  /** A second menu that opens beside this entry. */
  items?: MenuItems
}

/** `'-'` draws a line; falsy entries are left out, so a menu can be written with `&&`. */
export type MenuItems = (MenuEntry | '-' | false | null | undefined)[]

interface Opened {
  x: number
  y: number
  items: MenuItems
  /** What had the keyboard before the menu took it. */
  from: HTMLElement | null
}

const useMenu = create<{ opened: Opened | null }>(() => ({ opened: null }))

const close = (): void => {
  const { opened } = useMenu.getState()
  if (!opened) return
  useMenu.setState({ opened: null })
  if (opened.from?.isConnected) opened.from.focus({ preventScroll: true })
}

/** Opens a menu at the pointer, in place of the one the web view would show. */
export function showMenu(
  event: { preventDefault(): void; stopPropagation(): void; clientX: number; clientY: number },
  items: MenuItems
): void {
  event.preventDefault()
  event.stopPropagation()
  const from = document.activeElement instanceof HTMLElement ? document.activeElement : null
  useMenu.setState({ opened: { x: event.clientX, y: event.clientY, items, from } })
}

const MARGIN = 8

function MenuList(props: {
  items: MenuItems
  /** Where the top left corner goes when there is room. */
  x: number
  y: number
  /** For a submenu: the entry it belongs to, to open on its other side when the right is full. */
  beside?: DOMRect
  onBack?(): void
}): ReactNode {
  const entries = props.items.filter((item): item is MenuEntry | '-' => Boolean(item))
  const list = useRef<HTMLDivElement>(null)
  const [at, setAt] = useState<{ left: number; top: number } | null>(null)
  const [active, setActive] = useState(-1)
  const [sub, setSub] = useState<{ index: number; rect: DOMRect } | null>(null)

  useLayoutEffect(() => {
    const box = list.current!.getBoundingClientRect()
    let left = props.x
    if (left + box.width > window.innerWidth - MARGIN) {
      left = props.beside
        ? props.beside.left - box.width + 3
        : window.innerWidth - MARGIN - box.width
    }
    const top = Math.min(props.y, window.innerHeight - MARGIN - box.height)
    setAt({ left: Math.max(MARGIN, left), top: Math.max(MARGIN, top) })
    list.current!.focus({ preventScroll: true })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const usable = (index: number): boolean => {
    const entry = entries[index]
    return entry !== undefined && entry !== '-' && !entry.disabled
  }
  const step = (from: number, by: 1 | -1): number => {
    for (let i = 1; i <= entries.length; i++) {
      const index = (from + by * i + entries.length * i) % entries.length
      if (usable(index)) return index
    }
    return -1
  }
  const openSub = (index: number): void => {
    const entry = entries[index]
    const row = list.current?.children[index]
    if (entry === '-' || !entry?.items || !row) return
    setSub({ index, rect: row.getBoundingClientRect() })
  }
  const choose = (index: number): void => {
    const entry = entries[index]
    if (!usable(index) || entry === '-') return
    if (entry.items) return openSub(index)
    close()
    entry.onSelect?.()
  }

  const onKeyDown = (event: KeyboardEvent): void => {
    // The submenu has the keyboard while it is open.
    if (event.target !== event.currentTarget) return
    const handled = ((): boolean => {
      switch (event.key) {
        case 'ArrowDown':
          setActive(step(active, 1))
          return true
        case 'ArrowUp':
          setActive(step(active < 0 ? 0 : active, -1))
          return true
        case 'Home':
          setActive(step(-1, 1))
          return true
        case 'End':
          setActive(step(0, -1))
          return true
        case 'ArrowRight':
          openSub(active)
          return true
        case 'ArrowLeft':
          props.onBack?.()
          return true
        case 'Enter':
        case ' ':
          choose(active)
          return true
        case 'Escape':
        case 'Tab':
          close()
          return true
        default:
          return false
      }
    })()
    if (handled) {
      event.preventDefault()
      event.stopPropagation()
    }
  }

  const child = sub && entries[sub.index]
  return createPortal(
    <>
      <div
        ref={list}
        className="ctx-menu"
        role="menu"
        tabIndex={-1}
        style={at ? { left: at.left, top: at.top } : { left: 0, top: 0, visibility: 'hidden' }}
        onKeyDown={onKeyDown}
        onContextMenu={(e) => e.preventDefault()}
      >
        {entries.map((entry, index) =>
          entry === '-' ? (
            <div key={index} className="ctx-sep" role="separator" />
          ) : (
            <button
              key={index}
              type="button"
              role="menuitem"
              tabIndex={-1}
              disabled={entry.disabled}
              aria-haspopup={entry.items ? 'menu' : undefined}
              className={`ctx-item ${entry.danger ? 'danger' : ''} ${
                active === index || sub?.index === index ? 'active' : ''
              }`}
              onMouseEnter={() => {
                setActive(index)
                if (entry.items && !entry.disabled) openSub(index)
                else setSub(null)
              }}
              onClick={() => choose(index)}
            >
              <span className="ctx-icon">
                {entry.checked ? <Check size={15} /> : entry.icon}
              </span>
              <span className="ctx-label truncate">{entry.label}</span>
              {entry.hint && <kbd className="ctx-hint">{entry.hint}</kbd>}
              {entry.items && <ChevronRight size={15} className="ctx-more" />}
            </button>
          )
        )}
      </div>
      {child && child !== '-' && child.items && (
        <MenuList
          key={sub.index}
          items={child.items}
          x={sub.rect.right - 3}
          y={sub.rect.top - 6}
          beside={sub.rect}
          onBack={() => {
            setSub(null)
            list.current?.focus({ preventScroll: true })
          }}
        />
      )}
    </>,
    document.body
  )
}

/**
 * The same menu on a phone: a sheet that comes up from the bottom edge, where
 * a thumb reaches it. A submenu takes the sheet's place instead of opening beside it.
 */
function Sheet(props: { items: MenuItems }): ReactNode {
  const [path, setPath] = useState<MenuEntry[]>([])
  const parent = path[path.length - 1]
  const entries = (parent?.items ?? props.items).filter((item): item is MenuEntry | '-' =>
    Boolean(item)
  )
  useBack(() => (parent ? setPath(path.slice(0, -1)) : close()))

  return createPortal(
    <div className="sheet-backdrop" onClick={close}>
      <div
        className="sheet"
        role="menu"
        onClick={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.preventDefault()}
      >
        <div className="sheet-handle" />
        {parent && (
          <button type="button" className="sheet-back" onClick={() => setPath(path.slice(0, -1))}>
            <ChevronLeft size={20} />
            {parent.label}
          </button>
        )}
        {entries.map((entry, index) =>
          entry === '-' ? (
            <div key={index} className="sheet-sep" role="separator" />
          ) : (
            <button
              key={index}
              type="button"
              role="menuitem"
              disabled={entry.disabled}
              className={`sheet-item ${entry.danger ? 'danger' : ''}`}
              onClick={() => {
                if (entry.items) return setPath([...path, entry])
                close()
                entry.onSelect?.()
              }}
            >
              <span className="sheet-icon">{entry.checked ? <Check size={20} /> : entry.icon}</span>
              <span className="grow">
                <span className="sheet-label truncate">{entry.label}</span>
                {entry.detail && <span className="sheet-detail truncate">{entry.detail}</span>}
              </span>
              {entry.items && <ChevronRight size={18} className="ctx-more" />}
            </button>
          )
        )}
      </div>
    </div>,
    document.body
  )
}

/** A row's "⋮": under a finger nothing hovers and nothing right-clicks, so the row's menu opens from here. */
export function MoreButton(props: { label: string; menu(): MenuItems }): ReactNode {
  return (
    <button
      type="button"
      className="icon-btn more-btn"
      title="More"
      aria-label={props.label}
      onClick={(e) => showMenu(e, props.menu())}
    >
      <EllipsisVertical size={20} />
    </button>
  )
}

/** The one place menus are drawn. Also keeps the web view's own menu away. */
export function ContextMenu(): ReactNode {
  const opened = useMenu((s) => s.opened)
  const phone = usePhone()

  useEffect(() => {
    // Reload and Inspect have no place in an app. Text fields keep the
    // system's menu: it is where cut, copy and paste live.
    const onContextMenu = (event: MouseEvent): void => {
      const target = event.target instanceof Element ? event.target : null
      if (!target?.closest('input, textarea, [contenteditable="true"]')) event.preventDefault()
    }
    window.addEventListener('contextmenu', onContextMenu)
    return () => window.removeEventListener('contextmenu', onContextMenu)
  }, [])

  useEffect(() => {
    if (!opened) return
    const outside = (event: Event): void => {
      const target = event.target instanceof Element ? event.target : null
      if (!target?.closest('.ctx-menu, .sheet-backdrop')) close()
    }
    window.addEventListener('mousedown', outside, true)
    window.addEventListener('wheel', outside, true)
    window.addEventListener('blur', close)
    window.addEventListener('resize', close)
    return () => {
      window.removeEventListener('mousedown', outside, true)
      window.removeEventListener('wheel', outside, true)
      window.removeEventListener('blur', close)
      window.removeEventListener('resize', close)
    }
  }, [opened])

  if (!opened) return null
  if (phone) return <Sheet key={`${opened.x}:${opened.y}`} items={opened.items} />
  return <MenuList key={`${opened.x}:${opened.y}`} items={opened.items} x={opened.x} y={opened.y} />
}
