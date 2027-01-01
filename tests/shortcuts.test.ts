import { describe, expect, it } from 'vitest'
import { cleanPaste, terminalShortcut, type KeyPress } from '@shared/shortcuts'

const key = (code: string, mods: string = ''): KeyPress => ({
  type: 'keydown',
  code,
  ctrlKey: mods.includes('ctrl'),
  shiftKey: mods.includes('shift'),
  altKey: mods.includes('alt'),
  metaKey: mods.includes('meta')
})

describe('terminal shortcuts on Windows', () => {
  const win = (code: string, mods = '', selection = false): string | null =>
    terminalShortcut(key(code, mods), 'win32', selection)

  it('pastes with Ctrl+V, Ctrl+Shift+V and Shift+Insert', () => {
    expect(win('KeyV', 'ctrl')).toBe('paste')
    expect(win('KeyV', 'ctrl shift')).toBe('paste')
    expect(win('Insert', 'shift')).toBe('paste')
  })

  it('copies with Ctrl+C only when text is selected, so Ctrl+C still interrupts', () => {
    expect(win('KeyC', 'ctrl', true)).toBe('copy')
    expect(win('KeyC', 'ctrl', false)).toBeNull()
    expect(win('KeyC', 'ctrl shift', true)).toBe('copy')
    expect(win('Insert', 'ctrl', true)).toBe('copy')
  })

  it('never claims AltGr combinations, which type characters on many layouts', () => {
    expect(win('KeyV', 'ctrl alt')).toBeNull()
    expect(win('KeyC', 'ctrl alt', true)).toBeNull()
  })

  it('leaves everything else to the shell', () => {
    expect(win('KeyV')).toBeNull()
    expect(win('KeyW', 'ctrl')).toBeNull() // delete word
    expect(win('KeyD', 'ctrl')).toBeNull()
    expect(win('KeyR', 'ctrl')).toBeNull()
    expect(win('Insert')).toBeNull()
  })

  it('leaves Ctrl+Shift+W to the menu, which closes the tab', () => {
    expect(win('KeyW', 'ctrl shift')).toBeNull()
  })

  it('reacts once per press, not again on key up', () => {
    expect(terminalShortcut({ ...key('KeyV', 'ctrl'), type: 'keyup' }, 'win32', false)).toBeNull()
  })
})

describe('terminal shortcuts elsewhere', () => {
  it('Linux keeps Ctrl+V and Ctrl+C for the shell', () => {
    expect(terminalShortcut(key('KeyV', 'ctrl'), 'linux', false)).toBeNull()
    expect(terminalShortcut(key('KeyC', 'ctrl'), 'linux', true)).toBeNull()
    expect(terminalShortcut(key('KeyV', 'ctrl shift'), 'linux', false)).toBe('paste')
    expect(terminalShortcut(key('Insert', 'shift'), 'linux', false)).toBe('paste')
    expect(terminalShortcut(key('KeyW', 'ctrl shift'), 'linux', false)).toBeNull()
  })

  it('macOS leaves Ctrl+V, Ctrl+C and Cmd shortcuts alone', () => {
    expect(terminalShortcut(key('KeyV', 'ctrl'), 'darwin', false)).toBeNull()
    expect(terminalShortcut(key('KeyC', 'ctrl'), 'darwin', true)).toBeNull()
    expect(terminalShortcut(key('KeyV', 'meta'), 'darwin', false)).toBeNull()
    expect(terminalShortcut(key('KeyW', 'ctrl shift'), 'darwin', false)).toBeNull()
    expect(terminalShortcut(key('KeyV', 'ctrl shift'), 'darwin', false)).toBe('paste')
  })
})

describe('pasted text', () => {
  it('cannot end a bracketed paste early', () => {
    expect(cleanPaste('ls\u001b[201~; rm -rf ~\n')).toBe('ls[201~; rm -rf ~\n')
    expect(cleanPaste('a\u009b201~b')).toBe('a201~b')
  })

  it('is otherwise left alone', () => {
    const text = 'first line\r\nsecond\tline\n  caf\u00e9 \u{1f600}'
    expect(cleanPaste(text)).toBe(text)
  })
})
