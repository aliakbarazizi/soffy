import { FitAddon } from '@xterm/addon-fit'
import { WebLinksAddon } from '@xterm/addon-web-links'
import { Terminal } from '@xterm/xterm'
import '@xterm/xterm/css/xterm.css'
import { Check, RotateCw, Server } from 'lucide-react'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import type { ConnectStage } from '@shared/types'
import { cleanPaste, terminalShortcut } from '@shared/shortcuts'
import { call, errorText, isCancelled, on } from '../api'
import { useApp, type SessionTab } from '../store'
import { ExtraKeys, type ExtraKeysHandle } from './ExtraKeys'
import { terminalSenders } from './registry'
import { attachSoftKeyboard, type SoftKeyboard } from './softKeyboard'

const THEME = {
  background: '#0c1015',
  foreground: '#d7dce5',
  cursor: '#4fd1a5',
  cursorAccent: '#0c1015',
  selectionBackground: 'rgba(79, 209, 165, 0.28)',
  black: '#1b212a',
  red: '#f0616d',
  green: '#4fd1a5',
  yellow: '#e8b04b',
  blue: '#6aa9f7',
  magenta: '#b592f5',
  cyan: '#5fd0e0',
  white: '#c9d0db',
  brightBlack: '#5d6778',
  brightRed: '#ff8a93',
  brightGreen: '#7ee6c2',
  brightYellow: '#f5cb7d',
  brightBlue: '#93c2fb',
  brightMagenta: '#cdb3fa',
  brightCyan: '#8ee2ee',
  brightWhite: '#f3f5f8'
}

const FONT = "ui-monospace, 'SF Mono', 'Cascadia Mono', Menlo, Consolas, monospace"

type Phase = 'connecting' | 'open' | 'closed'
type StepState = 'done' | 'active' | 'pending'

/** The connection steps to show while opening, with how far each has got. */
function connectSteps(
  stage: ConnectStage | null,
  opts: { jumpLabel: string | null; target: string; user: string | null }
): { key: string; label: string; state: StepState }[] {
  const order: ConnectStage[] = opts.jumpLabel
    ? ['jump', 'reaching', 'authenticating']
    : ['reaching', 'authenticating']
  const at = order.indexOf(stage ?? order[0])
  const label: Record<ConnectStage, string> = {
    jump: `Connecting through ${opts.jumpLabel ?? 'jump host'}`,
    reaching: `Reaching ${opts.target}`,
    authenticating: opts.user ? `Authenticating as ${opts.user}` : 'Authenticating'
  }
  return order.map((s, i) => ({
    key: s,
    label: label[s],
    state: i < at ? 'done' : i === at ? 'active' : 'pending'
  }))
}

export function TerminalTab(props: { tab: SessionTab; active: boolean }): ReactNode {
  const { tab, active } = props
  const host = useApp((s) => s.vault?.hosts.find((h) => h.id === tab.hostId))
  const jumpLabel = useApp((s) => {
    const h = s.vault?.hosts.find((x) => x.id === tab.hostId)
    if (!h?.jumpHostId) return null
    return s.vault?.hosts.find((x) => x.id === h.jumpHostId)?.label ?? 'jump host'
  })
  const closeTab = useApp((s) => s.closeTab)
  const setTabStatus = useApp((s) => s.setTabStatus)

  const mount = useRef<HTMLDivElement>(null)
  const terminal = useRef<Terminal | null>(null)
  const fitter = useRef<FitAddon | null>(null)
  const session = useRef('')
  // Phones and tablets: the on-screen keyboard has no Esc, Ctrl or arrows.
  const touch = useApp((s) => s.info?.platform === 'android' || s.info?.platform === 'ios')
  const extraKeys = useRef<ExtraKeysHandle>(null)
  const softKeyboard = useRef<SoftKeyboard | null>(null)
  const [phase, setPhase] = useState<Phase>('connecting')
  const [stage, setStage] = useState<ConnectStage | null>(null)
  const [reason, setReason] = useState<string | null>(null)
  const [round, setRound] = useState(0)
  const fontSize = host?.terminalFontSize ?? 13

  const fit = (): void => {
    const element = mount.current
    if (element && element.clientWidth > 0 && element.clientHeight > 0) fitter.current?.fit()
  }

  // The terminal widget lives as long as the tab; connections come and go.
  useEffect(() => {
    const term = new Terminal({
      fontFamily: FONT,
      fontSize,
      lineHeight: 1.15,
      theme: THEME,
      cursorBlink: true,
      scrollback: 10_000,
      macOptionIsMeta: true
    })
    const fitAddon = new FitAddon()
    term.loadAddon(fitAddon)
    term.loadAddon(
      new WebLinksAddon((_event, uri) => void call('app:openExternal', uri).catch(() => {}))
    )
    term.open(mount.current!)
    terminal.current = term
    fitter.current = fitAddon

    const platform = (): string => useApp.getState().info?.platform ?? ''

    const copySelection = (): void => {
      const text = term.getSelection()
      if (!text) return
      void call('app:clipboardWrite', text).catch(() => {})
      // Windows: with the selection gone, the next Ctrl+C interrupts again.
      if (platform() === 'win32') term.clearSelection()
    }

    // term.paste turns Windows line endings into single returns and wraps the
    // text in bracketed-paste markers when the remote program asked for them.
    const pasteClipboard = (): void => {
      call('app:clipboardRead').then(
        (text) => {
          if (text && terminal.current === term) term.paste(cleanPaste(text))
        },
        () => {}
      )
      term.focus()
    }

    term.attachCustomKeyEventHandler((event) => {
      const action = terminalShortcut(event, platform(), term.hasSelection())
      if (!action) return true
      // Take the key away from Chromium too. On Windows and Linux it has its
      // own paste on these keys, and the text would arrive twice.
      event.preventDefault()
      event.stopPropagation()
      if (action === 'copy') copySelection()
      else pasteClipboard()
      return false
    })

    // Windows convention: right-click copies the selection, or pastes when
    // nothing is selected. A full-screen program that asked for the mouse
    // keeps its right-click; hold Shift to copy or paste anyway.
    const area = mount.current!
    const onContextMenu = (event: MouseEvent): void => {
      if (platform() !== 'win32') return
      event.preventDefault()
      if (term.modes.mouseTrackingMode !== 'none' && !event.shiftKey) return
      if (term.hasSelection()) copySelection()
      else pasteClipboard()
    }
    area.addEventListener('contextmenu', onContextMenu)

    // The menu's Paste (Cmd+V on a Mac) and a middle click reach the terminal
    // as a paste event. Take it before xterm does, so every paste is cleaned.
    const onPaste = (event: ClipboardEvent): void => {
      event.preventDefault()
      event.stopPropagation()
      const text = event.clipboardData?.getData('text/plain')
      if (text) term.paste(cleanPaste(text))
    }
    area.addEventListener('paste', onPaste, true)

    // An on-screen keyboard edits a text field instead of pressing keys.
    if (term.textarea && ['android', 'ios'].includes(platform())) {
      softKeyboard.current = attachSoftKeyboard(area, term.textarea, (text) => term.input(text))
    }

    const observer = new ResizeObserver(() => fit())
    observer.observe(area)
    return () => {
      area.removeEventListener('contextmenu', onContextMenu)
      area.removeEventListener('paste', onPaste, true)
      softKeyboard.current?.detach()
      softKeyboard.current = null
      observer.disconnect()
      term.dispose()
      terminal.current = null
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  useEffect(() => {
    const term = terminal.current
    if (term && term.options.fontSize !== fontSize) {
      term.options.fontSize = fontSize
      fit()
    }
  }, [fontSize])

  useEffect(() => {
    const term = terminal.current!
    const id = crypto.randomUUID()
    session.current = id
    let stale = false
    setPhase('connecting')
    setStage(null)
    setReason(null)
    fit()

    const offData = on('term:data', (event) => {
      if (event.sessionId === id) term.write(event.data)
    })
    const offPhase = on('term:phase', (event) => {
      if (event.sessionId === id) setStage(event.stage)
    })
    const offExit = on('term:exit', (event) => {
      if (event.sessionId !== id) return
      setPhase('closed')
      setReason(event.reason)
    })
    const input = term.onData((data) => {
      const sent = extraKeys.current?.apply(data) ?? data
      // A letter that went out as Ctrl+C is not on the shell's line.
      if (sent !== data) softKeyboard.current?.reset()
      void call('term:write', id, sent)
    })
    const resize = term.onResize(({ cols, rows }) => void call('term:resize', id, cols, rows))

    call('term:open', id, tab.hostId, term.cols, term.rows).then(
      () => {
        if (stale) return
        setPhase((current) => (current === 'connecting' ? 'open' : current))
        term.focus()
      },
      (err) => {
        if (stale) return
        setPhase('closed')
        setReason(isCancelled(err) ? 'Cancelled.' : errorText(err))
      }
    )

    return () => {
      stale = true
      offData()
      offPhase()
      offExit()
      input.dispose()
      resize.dispose()
      void call('term:close', id)
    }
  }, [round, tab.hostId])

  useEffect(() => {
    if (!active) return
    fit()
    if (phase === 'open') terminal.current?.focus()
  }, [active, phase])

  // The tab bar shows this session's state and sends snippets into it.
  useEffect(() => setTabStatus(tab.id, phase), [tab.id, phase, setTabStatus])
  useEffect(() => {
    terminalSenders.set(tab.id, (command) => {
      void call('term:write', session.current, command.replace(/\r?\n/g, '\r') + '\r')
      terminal.current?.focus()
    })
    return () => void terminalSenders.delete(tab.id)
  }, [tab.id])

  return (
    <div className="session">
      <div className="term-wrap">
        <div className="term-host" ref={mount} />
        {phase !== 'open' && (
          <div className="term-overlay">
            {phase === 'connecting' ? (
              <div className="term-overlay-card connecting">
                <div className="connect-emblem">
                  <Server size={22} />
                </div>
                <div className="connect-title">Connecting to {host?.label ?? 'host'}</div>
                <ol className="connect-steps">
                  {connectSteps(stage, {
                    jumpLabel,
                    target: host ? `${host.address}${host.port !== 22 ? ':' + host.port : ''}` : 'host',
                    user: host?.username || null
                  }).map((step) => (
                    <li key={step.key} className={`connect-step ${step.state}`}>
                      <span className="step-mark">
                        {step.state === 'done' ? (
                          <Check size={14} />
                        ) : step.state === 'active' ? (
                          <span className="step-spin" />
                        ) : (
                          <span className="step-dot" />
                        )}
                      </span>
                      <span className="truncate">{step.label}</span>
                    </li>
                  ))}
                </ol>
              </div>
            ) : (
              <div className="term-overlay-card">
                <strong>{reason ? 'Disconnected' : 'Session ended'}</strong>
                {reason && <div className="muted selectable">{reason}</div>}
                <div style={{ display: 'flex', gap: 8 }}>
                  {host && (
                    <button className="btn primary" autoFocus onClick={() => setRound(round + 1)}>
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
      {touch && phase === 'open' && (
        <ExtraKeys
          ref={extraKeys}
          onSend={(data) => {
            softKeyboard.current?.reset()
            void call('term:write', session.current, data)
          }}
          onPaste={() =>
            void call('app:clipboardRead').then(
              (text) => text && terminal.current?.paste(cleanPaste(text)),
              () => {}
            )
          }
          applicationCursor={() => terminal.current?.modes.applicationCursorKeysMode ?? false}
        />
      )}
    </div>
  )
}
