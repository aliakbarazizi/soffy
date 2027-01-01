/**
 * Typing on an on-screen keyboard. Such a keyboard presses no keys: it edits
 * the text of the focused field, composing a word, correcting it, deleting
 * around the cursor. The terminal widget waits for the finished word, which is
 * no use to a shell that must see every letter, and it never learns of a
 * Backspace in an empty field. So on touch devices this takes the widget's
 * hidden field over: every edit is passed on as it happens, what went away as
 * backspaces and what came as typed text.
 */
export interface SoftKeyboard {
  /** Forgets what the field holds: the shell's line has moved on without it. */
  reset(): void
  detach(): void
}

// A keyboard asked to delete in an empty field does nothing one could notice,
// so the field always holds this. A space, because a keyboard takes anything
// else as the start of the word being typed.
const REST = ' '
const DEL = '\u007f'
// What a keyboard reports instead of a key while it edits the field.
const EDITING = 229

const isHighSurrogate = (unit: number): boolean => unit >= 0xd800 && unit <= 0xdbff

export function attachSoftKeyboard(
  area: HTMLElement,
  field: HTMLTextAreaElement,
  type: (text: string) => void
): SoftKeyboard {
  let known = field.value
  let composing = false
  let forget = false
  let settling: number | undefined

  const settle = (): void => {
    settling = undefined
    // Mid-word the field is the keyboard's; the end of the word comes here again.
    if (composing && !forget) return
    forget = false
    known = REST
    if (field.value !== REST) field.value = REST
    if (document.activeElement === field) field.setSelectionRange(REST.length, REST.length)
  }
  // Back to the resting state, but never from inside an edit: once its edit
  // is done the keyboard puts the cursor where it had it, which by then is in
  // front of the resting space.
  const rest = (): void => {
    settling ??= window.setTimeout(settle)
  }
  const reset = (): void => {
    forget = true
    rest()
  }

  const pass = (): void => {
    const now = field.value
    // The widget empties the field at times (on Enter from a real keyboard,
    // when the focus leaves). Text without the resting space is text typed
    // into such an emptied field.
    const before = now === '' || now.startsWith(REST) ? known : ''
    let same = 0
    while (same < before.length && same < now.length && before[same] === now[same]) same++
    // Never cut a character in two.
    if (same > 0 && isHighSurrogate(before.charCodeAt(same - 1))) same--
    const gone = [...before.slice(same)].length
    const come = now.slice(same).replace(/\r?\n/g, '\r')
    known = now
    if (gone > 0 || come) type(DEL.repeat(gone) + come)
  }

  // These run before the widget's own listeners, which sit on the field.
  const onInput = (event: Event): void => {
    event.stopPropagation()
    pass()
    // A finished edit starts the next one from the resting state. With a
    // line of text left before the cursor a keyboard gets clever: it takes
    // the last word up again, turns two spaces into a full stop.
    if (!composing) rest()
  }
  const onComposition = (event: Event): void => {
    event.stopPropagation()
    composing = event.type !== 'compositionend'
    if (composing) return
    pass()
    rest()
  }
  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.keyCode === EDITING) event.stopPropagation()
    // A real key: the widget handles it, and the shell's line is no longer
    // what the field holds.
    else if (field.value !== REST) reset()
  }

  const listeners: [string, (event: never) => void][] = [
    ['input', onInput],
    ['compositionstart', onComposition],
    ['compositionupdate', onComposition],
    ['compositionend', onComposition],
    ['keydown', onKeyDown],
    ['focusin', reset]
  ]
  for (const [name, listener] of listeners) {
    area.addEventListener(name, listener as EventListener, true)
  }
  if (document.activeElement === field) reset()

  return {
    reset,
    detach() {
      window.clearTimeout(settling)
      for (const [name, listener] of listeners) {
        area.removeEventListener(name, listener as EventListener, true)
      }
    }
  }
}
