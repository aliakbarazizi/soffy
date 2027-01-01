/**
 * Which copy or paste shortcut, if any, a key press in the terminal means.
 * Everything not claimed here is passed on untouched to the remote shell.
 * (Close Tab never gets here: the menu takes Cmd+W on macOS, and the app
 * takes Ctrl+Shift+W before the terminal elsewhere.)
 *
 * - Shift+Insert pastes and Ctrl+Insert copies on every platform.
 * - Ctrl+Shift+C / Ctrl+Shift+V copy and paste on every platform.
 * - Windows only: Ctrl+V pastes, and Ctrl+C copies when text is selected
 *   (with nothing selected it still interrupts the running program).
 * - macOS uses Cmd+C / Cmd+V through the application menu.
 *
 * A claimed key must have its default action prevented by the caller. Chromium
 * on Windows and Linux binds most of these to its own paste, so a key that is
 * handled here and also left to the browser pastes the text twice.
 */

export type TerminalAction = 'copy' | 'paste'

export interface KeyPress {
  type: string
  code: string
  ctrlKey: boolean
  shiftKey: boolean
  altKey: boolean
  metaKey: boolean
}

/**
 * Text about to be pasted into a terminal, without escape characters. A
 * shell that asked for bracketed paste treats what is between the markers as
 * text, not commands. Pasted text that carried the closing marker itself
 * would end that early and have the rest run as typed input.
 */
export function cleanPaste(text: string): string {
  return text.replace(/[\u001b\u009b]/g, '')
}

export function terminalShortcut(
  event: KeyPress,
  platform: string,
  hasSelection: boolean
): TerminalAction | null {
  if (event.type !== 'keydown') return null
  // AltGr arrives as Ctrl+Alt on Windows and types characters: never claim it.
  if (event.altKey || event.metaKey) return null

  const { code, ctrlKey: ctrl, shiftKey: shift } = event

  if (code === 'Insert') {
    if (shift && !ctrl) return 'paste'
    if (ctrl && !shift) return hasSelection ? 'copy' : null
    return null
  }

  if (ctrl && shift) {
    if (code === 'KeyV') return 'paste'
    if (code === 'KeyC') return hasSelection ? 'copy' : null
    return null
  }

  if (ctrl && platform === 'win32') {
    if (code === 'KeyV') return 'paste'
    if (code === 'KeyC' && hasSelection) return 'copy'
  }

  return null
}
