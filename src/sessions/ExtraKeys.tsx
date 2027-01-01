import { ClipboardPaste } from 'lucide-react'
import {
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
  type PointerEvent,
  type ReactNode,
  type Ref
} from 'react'

/**
 * The keys a shell needs that an on-screen keyboard leaves out: Esc, Tab,
 * Ctrl, Alt, the arrows and their neighbours, and a way to paste. Shown under
 * the terminal on touch devices.
 */
export interface ExtraKeysHandle {
  /** What the keyboard just typed, with a held Ctrl or Alt applied to it. */
  apply(data: string): string
}

interface Held {
  ctrl: boolean
  alt: boolean
}

type Key =
  | { label: string; title: string; text: string }
  | { label: string; title: string; hold: keyof Held }
  | { label: string; title: string; cursor: string; repeats?: boolean }
  | { label: string; title: string; page: number }
  | { label: string; title: string; paste: true }

const ESC = '\u001b'
const NONE: Held = { ctrl: false, alt: false }

// Two rows of nine: everything stays in reach of a thumb, nothing scrolls.
// The symbols are the ones a phone keyboard buries deepest.
const ROWS: Key[][] = [
  [
    { label: 'Esc', title: 'Escape', text: ESC },
    { label: '/', title: 'Slash', text: '/' },
    { label: '-', title: 'Dash', text: '-' },
    { label: '|', title: 'Pipe', text: '|' },
    { label: '~', title: 'Tilde', text: '~' },
    { label: 'Home', title: 'Home', cursor: 'H' },
    { label: '↑', title: 'Up', cursor: 'A', repeats: true },
    { label: 'End', title: 'End', cursor: 'F' },
    { label: 'PgUp', title: 'Page up', page: 5 }
  ],
  [
    { label: 'Tab', title: 'Tab', text: '\t' },
    { label: 'Ctrl', title: 'Control, for the next key', hold: 'ctrl' },
    { label: 'Alt', title: 'Alt, for the next key', hold: 'alt' },
    { label: 'Paste', title: 'Paste', paste: true },
    { label: '>', title: 'Redirect', text: '>' },
    { label: '←', title: 'Left', cursor: 'D', repeats: true },
    { label: '↓', title: 'Down', cursor: 'B', repeats: true },
    { label: '→', title: 'Right', cursor: 'C', repeats: true },
    { label: 'PgDn', title: 'Page down', page: 6 }
  ]
]

/** The character Ctrl turns a key into: Ctrl+C is 0x03, Ctrl+[ is Escape. */
function withCtrl(char: string): string {
  if (char === ' ') return '\u0000'
  if (char === '?') return '\u007f'
  if (char === '/' || char === '-') return '\u001f'
  const code = char.toUpperCase().charCodeAt(0)
  return code >= 0x40 && code <= 0x5f ? String.fromCharCode(code & 0x1f) : char
}

function typed(text: string, held: Held): string {
  // Only a single key takes a modifier; a word the keyboard completed does not.
  if ([...text].length !== 1) return text
  return (held.alt ? ESC : '') + (held.ctrl ? withCtrl(text) : text)
}

/** xterm's numbering: 1, plus 2 for Alt, plus 4 for Ctrl. */
const modifier = (held: Held): number => 1 + (held.alt ? 2 : 0) + (held.ctrl ? 4 : 0)

function sequence(key: Key, held: Held, applicationCursor: boolean): string {
  if ('text' in key) return typed(key.text, held)
  const modified = modifier(held)
  if ('page' in key) return `${ESC}[${key.page}${modified > 1 ? `;${modified}` : ''}~`
  if ('cursor' in key) {
    if (modified > 1) return `${ESC}[1;${modified}${key.cursor}`
    // Full-screen programs ask for the other spelling of the cursor keys.
    return `${ESC}${applicationCursor ? 'O' : '['}${key.cursor}`
  }
  return ''
}

const REPEAT_AFTER_MS = 380
const REPEAT_EVERY_MS = 70

export function ExtraKeys(props: {
  ref: Ref<ExtraKeysHandle>
  /** Sends what a key stands for to the shell. */
  onSend(data: string): void
  /** Types the clipboard into the terminal. */
  onPaste(): void
  /** Whether the program on the other side asked for application cursor keys. */
  applicationCursor(): boolean
}): ReactNode {
  const [held, setHeld] = useState(NONE)
  const current = useRef(held)
  const repeat = useRef<number | undefined>(undefined)

  const hold = (next: Held): void => {
    current.current = next
    setHeld(next)
  }
  // Ctrl and Alt last for one key, like a key held down and let go.
  const release = (): void => {
    if (current.current.ctrl || current.current.alt) hold(NONE)
  }

  useImperativeHandle(props.ref, () => ({
    apply(data) {
      const result = typed(data, current.current)
      // A longer burst is a paste or the terminal answering a query, not a key.
      if ([...data].length === 1) release()
      return result
    }
  }))

  const stop = (): void => {
    window.clearTimeout(repeat.current)
    window.clearInterval(repeat.current)
    repeat.current = undefined
  }
  useEffect(() => stop, [])

  const press = (key: Key): void => {
    if ('hold' in key) return hold({ ...current.current, [key.hold]: !current.current[key.hold] })
    if ('paste' in key) return props.onPaste()
    const send = (): void => props.onSend(sequence(key, current.current, props.applicationCursor()))
    send()
    release()
    if ('repeats' in key && key.repeats) {
      stop()
      repeat.current = window.setTimeout(() => {
        repeat.current = window.setInterval(send, REPEAT_EVERY_MS)
      }, REPEAT_AFTER_MS)
    }
  }

  // Acting on the press, and cancelling it, keeps the focus in the terminal:
  // a tap that moved the focus here would put the keyboard away.
  const down = (event: PointerEvent, key: Key): void => {
    event.preventDefault()
    press(key)
  }

  return (
    <div className="extra-keys" role="toolbar" aria-label="Extra keys">
      {ROWS.flat().map((key) => (
        <button
          key={key.label}
          type="button"
          tabIndex={-1}
          className={`extra-key ${'hold' in key && held[key.hold] ? 'on' : ''}`}
          title={key.title}
          aria-label={key.title}
          aria-pressed={'hold' in key ? held[key.hold] : undefined}
          onPointerDown={(event) => down(event, key)}
          onPointerUp={stop}
          onPointerCancel={stop}
          onPointerLeave={stop}
          onMouseDown={(event) => event.preventDefault()}
          onContextMenu={(event) => event.preventDefault()}
        >
          {'paste' in key ? <ClipboardPaste size={15} /> : key.label}
        </button>
      ))}
    </div>
  )
}
