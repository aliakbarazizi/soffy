import {
  ArrowLeft,
  ArrowLeftRight,
  ChevronDown,
  CircleArrowUp,
  FolderOpen,
  KeyRound,
  Lock,
  ScrollText,
  Server,
  Settings,
  SquareTerminal,
  X
} from 'lucide-react'
import { useEffect, type ReactNode } from 'react'
import { installUpdate, lockVault } from './actions'
import { on } from './api'
import { ContextMenu, showMenu, type MenuItems } from './components/ContextMenu'
import { OsIcon } from './components/OsIcon'
import { Prompts } from './components/Prompts'
import { WindowControls } from './components/WindowControls'
import { ForwardsPage } from './pages/Forwards'
import { HostsPage } from './pages/Hosts'
import { KeysPage } from './pages/Keys'
import { SettingsPage } from './pages/Settings'
import { SnippetsPage } from './pages/Snippets'
import { usePhone, useBack } from './phone'
import { Gate } from './screens/Gate'
import type { Snippet } from '@shared/types'
import { terminalSenders } from './sessions/registry'
import { SftpTab } from './sessions/SftpTab'
import { TerminalTab } from './sessions/TerminalTab'
import { useApp, type Page, type SessionTab } from './store'
import { ConfirmHost, Menu, Toasts } from './ui'

const NO_SNIPPETS: Snippet[] = []

/** The app's cable-S mark (matches build/icon.svg), used on the Vault tab. */
function BrandMark(): ReactNode {
  return (
    <svg className="tab-brand" viewBox="232 232 560 560" aria-hidden="true">
      <defs>
        <linearGradient id="hdr-cable" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#7be6c0" />
          <stop offset="1" stopColor="#4aa8e8" />
        </linearGradient>
      </defs>
      <path
        d="M676 352C648 300 590 272 512 272C410 272 340 326 340 398C340 474 410 512 512 512C614 512 684 550 684 626C684 698 614 752 512 752C434 752 376 724 348 672"
        fill="none"
        stroke="url(#hdr-cable)"
        strokeWidth="78"
        strokeLinecap="round"
      />
      <circle cx="676" cy="352" r="58" fill="#10151b" stroke="#7be6c0" strokeWidth="30" />
      <circle cx="348" cy="672" r="58" fill="#10151b" stroke="#4aa8e8" strokeWidth="30" />
    </svg>
  )
}

/**
 * Shown once a later release exists. Downloads the matching installer and opens
 * it, then the app quits so the new version can replace it. No silent update.
 */
function UpdateLine(): ReactNode {
  const info = useApp((s) => s.info)
  const progress = useApp((s) => s.updateProgress)
  if (!info?.newerVersion) return null
  const percent = progress ? Math.floor((progress.received / progress.total) * 100) : null
  return (
    <button
      className="nav-item update"
      title={`You have ${info.version}. Downloads ${info.newerVersion} and opens the installer.`}
      disabled={progress !== null}
      onClick={() => void installUpdate()}
    >
      <CircleArrowUp size={16} />
      {percent === null ? `Version ${info.newerVersion} is out` : `Downloading… ${percent}%`}
    </button>
  )
}

function SyncLine(): ReactNode {
  const sync = useApp((s) => s.sync)
  const setPage = useApp((s) => s.setPage)
  if (!sync) return null
  const [dot, text] = !sync.configured
    ? ['', 'Sync is off']
    : !sync.signedIn
      ? ['', 'Not syncing']
      : sync.state === 'syncing'
        ? ['busy', 'Syncing…']
        : sync.state === 'error'
          ? ['bad', 'Sync failed']
          : sync.state === 'needs-passphrase'
            ? ['bad', 'Sync needs you']
            : ['on', 'Synced']
  return (
    <button className="nav-item sync" title="Sync settings" onClick={() => setPage('settings')}>
      <span className={`dot ${dot}`} style={{ margin: '0 4px' }} />
      {text}
    </button>
  )
}

/** A session's icon: its system's logo once known, with the connection state as a dot on the corner. */
function SessionIcon(props: { tab: SessionTab; size?: number }): ReactNode {
  const { tab, size = 15 } = props
  const status = useApp((s) => s.tabStatus[tab.id] ?? 'connecting')
  const os = useApp((s) => s.vault?.hosts.find((h) => h.id === tab.hostId)?.os)
  return (
    <span className={`tab-icon ${status}`}>
      {tab.kind === 'terminal' ? (
        <OsIcon os={os} size={size} fallback={<SquareTerminal size={size} />} />
      ) : (
        <FolderOpen size={size} />
      )}
    </span>
  )
}

/**
 * The bottom edge of a phone, where a thumb reaches: the sessions that are
 * open, one tap away, and under them the pages.
 */
function Dock(): ReactNode {
  const page = useApp((s) => s.page)
  const setPage = useApp((s) => s.setPage)
  const tabs = useApp((s) => s.tabs)
  const activate = useApp((s) => s.activate)
  const running = useApp(
    (s) => Object.values(s.forwards).filter((f) => f.state === 'running').length
  )
  // A phone has no sidebar to say that a newer version is out: Settings does.
  const newer = useApp((s) => s.info?.newerVersion)
  // Back on another page leads to the first one before it leaves the app.
  useBack(() => setPage('hosts'), page !== 'hosts')
  const item = (id: Page, icon: ReactNode, label: string, badge?: number): ReactNode => (
    <button
      className={`dock-item ${page === id ? 'active' : ''}`}
      data-page={id}
      aria-current={page === id ? 'page' : undefined}
      onClick={() => setPage(id)}
    >
      <span className="dock-icon">
        {icon}
        {badge ? <span className="dock-badge">{badge}</span> : null}
      </span>
      {label}
    </button>
  )
  return (
    <div className="dock">
      {tabs.length > 0 && (
        <div className="session-chips" aria-label="Open sessions">
          {tabs.map((tab) => (
            <button key={tab.id} className="session-chip" onClick={() => activate(tab.id)}>
              <SessionIcon tab={tab} />
              <span className="truncate">{tab.title}</span>
            </button>
          ))}
        </div>
      )}
      <nav className="bottom-nav">
        {item('hosts', <Server size={22} />, 'Hosts')}
        {item('forwards', <ArrowLeftRight size={22} />, 'Tunnels', running)}
        {item('keys', <KeyRound size={22} />, 'Keys')}
        {item('snippets', <ScrollText size={22} />, 'Snippets')}
        {item('settings', <Settings size={22} />, 'Settings', newer ? 1 : 0)}
      </nav>
    </div>
  )
}

function Sidebar(): ReactNode {
  const page = useApp((s) => s.page)
  const setPage = useApp((s) => s.setPage)
  const vault = useApp((s) => s.vault)!
  const running = useApp(
    (s) => Object.values(s.forwards).filter((f) => f.state === 'running').length
  )
  const item = (id: Page, icon: ReactNode, label: string, count?: ReactNode): ReactNode => (
    <button
      className={`nav-item ${page === id ? 'active' : ''}`}
      data-page={id}
      aria-current={page === id ? 'page' : undefined}
      onClick={() => setPage(id)}
    >
      {icon}
      <span className="nav-label">{label}</span>
      {count ? <span className="nav-count">{count}</span> : null}
    </button>
  )

  return (
    <nav className="sidebar">
      {item('hosts', <Server size={16} />, 'Hosts', vault.hosts.length)}
      {item(
        'forwards',
        <ArrowLeftRight size={16} />,
        'Port forwarding',
        running > 0 ? `${running} on` : vault.forwards.length
      )}
      {item('keys', <KeyRound size={16} />, 'Keys', vault.keys.length)}
      {item('snippets', <ScrollText size={16} />, 'Snippets', vault.snippets.length)}
      <div className="sidebar-foot">
        <UpdateLine />
        <SyncLine />
        {item('settings', <Settings size={16} />, 'Settings')}
        <button className="nav-item" onClick={() => void lockVault()}>
          <Lock size={16} />
          <span className="nav-label">Lock</span>
        </button>
      </div>
    </nav>
  )
}

function VaultPane(): ReactNode {
  const page = useApp((s) => s.page)
  const phone = usePhone()
  return (
    <div className="vault">
      {!phone && <Sidebar />}
      {page === 'hosts' && <HostsPage />}
      {page === 'forwards' && <ForwardsPage />}
      {page === 'keys' && <KeysPage />}
      {page === 'snippets' && <SnippetsPage />}
      {page === 'settings' && <SettingsPage />}
      {phone && <Dock />}
    </div>
  )
}

/** One session's tab: its system's logo (once known), state dot, name, close. */
function TabButton(props: { tab: SessionTab; active: boolean }): ReactNode {
  const { tab, active } = props
  const status = useApp((s) => s.tabStatus[tab.id] ?? 'connecting')
  const activate = useApp((s) => s.activate)
  const closeTab = useApp((s) => s.closeTab)
  return (
    <div
      className={`tab ${active ? 'active' : ''}`}
      role="tab"
      tabIndex={0}
      aria-selected={active}
      title={`${tab.title} — ${status}`}
      onClick={() => activate(tab.id)}
      onAuxClick={(e) => e.button === 1 && closeTab(tab.id)}
      onKeyDown={(e) => e.key === 'Enter' && activate(tab.id)}
      onContextMenu={(e) => {
        const { tabs, openSession } = useApp.getState()
        const others = tabs.filter((t) => t.id !== tab.id)
        showMenu(e, [
          {
            label: 'Open another terminal',
            icon: <SquareTerminal size={15} />,
            onSelect: () => openSession('terminal', tab.hostId)
          },
          {
            label: 'Browse files',
            icon: <FolderOpen size={15} />,
            onSelect: () => openSession('sftp', tab.hostId)
          },
          '-',
          { label: 'Close', icon: <X size={15} />, onSelect: () => closeTab(tab.id) },
          {
            label: 'Close other tabs',
            disabled: others.length === 0,
            onSelect: () => others.forEach((t) => closeTab(t.id))
          }
        ])
      }}
    >
      <SessionIcon tab={tab} />
      <span className="truncate">{tab.title}</span>
      <span
        className="tab-close"
        role="button"
        aria-label={`Close ${tab.title}`}
        onClick={(e) => {
          e.stopPropagation()
          closeTab(tab.id)
        }}
      >
        <X size={13} />
      </span>
    </div>
  )
}

/**
 * What can be done with the session in front, at the end of the tab bar, so
 * the session itself keeps the whole window: snippets and files for a
 * terminal, a terminal for a file browser.
 */
function SessionTools(): ReactNode {
  const tab = useApp((s) => s.tabs.find((t) => t.id === s.activeTab))
  const status = useApp((s) => (tab ? s.tabStatus[tab.id] : undefined))
  const hostExists = useApp(
    (s) => tab !== undefined && (s.vault?.hosts.some((h) => h.id === tab.hostId) ?? false)
  )
  const snippets = useApp((s) => s.vault?.snippets ?? NO_SNIPPETS)
  const openSession = useApp((s) => s.openSession)
  if (!tab) return null

  if (tab.kind === 'sftp') {
    if (!hostExists) return null
    return (
      <div className="tab-tools" key={tab.id}>
        <button
          className="btn ghost small"
          title="Open a terminal on this host"
          onClick={() => openSession('terminal', tab.hostId)}
        >
          <SquareTerminal size={15} /> Terminal
        </button>
      </div>
    )
  }

  return (
    <div className="tab-tools" key={tab.id}>
      <Menu
        title="Send a saved command"
        label={
          <>
            <ScrollText size={15} /> Snippets
          </>
        }
      >
        {(close) =>
          snippets.length === 0 ? (
            <div className="menu-empty">No snippets yet. Add some on the Snippets page.</div>
          ) : (
            snippets.map((snippet) => (
              <button
                key={snippet.id}
                className="menu-item"
                role="menuitem"
                disabled={status !== 'open'}
                onClick={() => {
                  terminalSenders.get(tab.id)?.(snippet.command)
                  close()
                }}
              >
                <span className="truncate">{snippet.label}</span>
                <span className="mono muted truncate">{snippet.command.split('\n')[0]}</span>
              </button>
            ))
          )
        }
      </Menu>
      {hostExists && (
        <button
          className="btn ghost small"
          title="Browse files on this host"
          onClick={() => openSession('sftp', tab.hostId)}
        >
          <FolderOpen size={15} /> Files
        </button>
      )}
    </div>
  )
}

/**
 * A session on a phone has the whole screen. Above it: the way back, its name
 * (which opens the list of open sessions) and what can be done with it.
 */
function SessionBar(): ReactNode {
  const tabs = useApp((s) => s.tabs)
  const tab = useApp((s) => s.tabs.find((t) => t.id === s.activeTab))
  const status = useApp((s) => (tab ? s.tabStatus[tab.id] : undefined))
  const hostExists = useApp(
    (s) => tab !== undefined && (s.vault?.hosts.some((h) => h.id === tab.hostId) ?? false)
  )
  const snippets = useApp((s) => s.vault?.snippets ?? NO_SNIPPETS)
  const openSession = useApp((s) => s.openSession)
  const activate = useApp((s) => s.activate)
  const closeTab = useApp((s) => s.closeTab)
  useBack(() => activate('vault'), tab !== undefined)
  if (!tab) return null

  const sessions: MenuItems = [
    ...tabs.map((t) => ({
      label: t.title,
      detail: t.kind === 'terminal' ? 'Terminal' : 'Files',
      icon: t.kind === 'terminal' ? <SquareTerminal size={20} /> : <FolderOpen size={20} />,
      checked: t.id === tab.id,
      onSelect: () => activate(t.id)
    })),
    '-',
    {
      label: 'Close this session',
      icon: <X size={20} />,
      danger: true,
      onSelect: () => closeTab(tab.id)
    }
  ]
  const commands: MenuItems =
    snippets.length === 0
      ? [{ label: 'No snippets yet', detail: 'Add some on the Snippets page.', disabled: true }]
      : snippets.map((snippet) => ({
          label: snippet.label,
          detail: snippet.command.split('\n')[0],
          icon: <ScrollText size={20} />,
          disabled: status !== 'open',
          onSelect: () => terminalSenders.get(tab.id)?.(snippet.command)
        }))

  return (
    <div className="session-top">
      <button className="icon-btn" aria-label="Back to the vault" onClick={() => activate('vault')}>
        <ArrowLeft size={22} />
      </button>
      <button
        className="session-name"
        aria-haspopup="menu"
        aria-label={`${tab.title}: open sessions`}
        onClick={(e) => showMenu(e, sessions)}
      >
        <SessionIcon tab={tab} size={17} />
        <span className="truncate">{tab.title}</span>
        <ChevronDown size={16} />
      </button>
      {tab.kind === 'terminal' && (
        <button
          className="icon-btn"
          aria-label="Send a saved command"
          onClick={(e) => showMenu(e, commands)}
        >
          <ScrollText size={20} />
        </button>
      )}
      {hostExists && (
        <button
          className="icon-btn"
          aria-label={tab.kind === 'terminal' ? 'Browse files on this host' : 'Open a terminal on this host'}
          onClick={() => openSession(tab.kind === 'terminal' ? 'sftp' : 'terminal', tab.hostId)}
        >
          {tab.kind === 'terminal' ? <FolderOpen size={20} /> : <SquareTerminal size={20} />}
        </button>
      )}
      <button className="icon-btn" aria-label={`Close ${tab.title}`} onClick={() => closeTab(tab.id)}>
        <X size={20} />
      </button>
    </div>
  )
}

/** "Close Tab": the session in front. The vault is not one, and stays. */
function closeActiveTab(): void {
  const { activeTab, closeTab } = useApp.getState()
  if (activeTab !== 'vault') closeTab(activeTab)
}

function Shell(): ReactNode {
  const tabs = useApp((s) => s.tabs)
  const activeTab = useApp((s) => s.activeTab)
  const activate = useApp((s) => s.activate)
  const platform = useApp((s) => s.info?.platform)
  const phone = usePhone()

  useEffect(() => on('menu:closeTab', closeActiveTab), [])
  // Windows and Linux have no menu to carry the shortcut: Ctrl+Shift+W, as
  // Ctrl+W belongs to the shell in the terminal. It is taken before the
  // terminal sees it, which would send it on to the server.
  useEffect(() => {
    if (platform !== 'win32' && platform !== 'linux') return
    const onKey = (e: KeyboardEvent): void => {
      if (e.code !== 'KeyW' || !e.ctrlKey || !e.shiftKey || e.altKey || e.metaKey) return
      e.preventDefault()
      e.stopPropagation()
      closeActiveTab()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [platform])

  return (
    <div className="app">
      {phone ? (
        <SessionBar />
      ) : (
        <div className="tabbar" data-tauri-drag-region="deep">
          <div className="tabs" role="tablist">
            <button
              className={`tab home ${activeTab === 'vault' ? 'active' : ''}`}
              role="tab"
              aria-selected={activeTab === 'vault'}
              onClick={() => activate('vault')}
            >
              <BrandMark />
              Vault
            </button>
            {tabs.map((tab) => (
              <TabButton key={tab.id} tab={tab} active={activeTab === tab.id} />
            ))}
          </div>
          <SessionTools />
          <WindowControls />
        </div>
      )}

      <div className="content">
        <div className={`pane ${activeTab === 'vault' ? 'active' : ''}`}>
          <VaultPane />
        </div>
        {tabs.map((tab) => (
          <div key={tab.id} className={`pane ${activeTab === tab.id ? 'active' : ''}`}>
            {tab.kind === 'terminal' ? (
              <TerminalTab tab={tab} active={activeTab === tab.id} />
            ) : (
              <SftpTab tab={tab} active={activeTab === tab.id} />
            )}
          </div>
        ))}
      </div>
    </div>
  )
}

export function App(): ReactNode {
  const phase = useApp((s) => s.phase)
  const platform = useApp((s) => s.info?.platform)

  useEffect(() => void useApp.getState().boot(), [])
  useEffect(() => {
    if (platform) document.body.classList.add(`platform-${platform}`)
  }, [platform])

  // Android cuts the network of an app in the background: its shell holds the
  // connections open for as long as it is told that there are any.
  const open = useApp(
    (s) =>
      s.tabs.filter((tab) => s.tabStatus[tab.id] !== 'closed').length +
      Object.values(s.forwards).filter((f) => f.state === 'starting' || f.state === 'running')
        .length
  )
  useEffect(() => window.soffyShell?.connected(open), [open])

  return (
    <>
      {phase === 'loading' ? (
        <div className="gate">
          <div className="gate-drag" data-tauri-drag-region>
            <WindowControls />
          </div>
          <div className="spinner" />
        </div>
      ) : phase === 'ready' ? (
        <Shell />
      ) : (
        <Gate />
      )}
      <Prompts />
      <ConfirmHost />
      <Toasts />
      <ContextMenu />
    </>
  )
}
