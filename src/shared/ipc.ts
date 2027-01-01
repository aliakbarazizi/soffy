import type {
  AppInfo,
  ForwardInput,
  ForwardStatus,
  Group,
  HostInput,
  HostView,
  ID,
  KeyAlgorithm,
  KeyView,
  LocalListing,
  PortForward,
  PromptRequest,
  RemoteEntry,
  RemoteRef,
  Snippet,
  SnippetInput,
  SyncStatus,
  TerminalExit,
  TerminalPhase,
  Transfer,
  VaultStatus,
  VaultView
} from './types'

/** Requests from the page to the core. One entry per channel: arguments and result. */
export interface InvokeMap {
  'vault:status': () => VaultStatus
  'vault:create': (passphrase: string, remember: boolean) => void
  'vault:unlock': (passphrase: string, remember: boolean) => void
  'vault:lock': () => void
  'vault:changePassphrase': (current: string, next: string) => void
  'vault:snapshot': () => VaultView
  'vault:saveHost': (input: HostInput) => HostView
  'vault:deleteHost': (id: ID) => void
  'vault:revealPassword': (hostId: ID) => string | null
  'vault:saveGroup': (input: { id?: ID; name: string }) => Group
  'vault:deleteGroup': (id: ID) => void
  'vault:generateKey': (input: { label: string; algorithm: KeyAlgorithm }) => KeyView
  'vault:importKey': (input: { label: string; privateKey: string; passphrase?: string }) => KeyView
  'vault:pickKeyFile': () => { name: string; content: string } | null
  'vault:renameKey': (id: ID, label: string) => KeyView
  'vault:deleteKey': (id: ID) => void
  'vault:revealPrivateKey': (id: ID) => string
  'vault:saveForward': (input: ForwardInput) => PortForward
  'vault:deleteForward': (id: ID) => void
  'vault:saveSnippet': (input: SnippetInput) => Snippet
  'vault:deleteSnippet': (id: ID) => void
  'vault:deleteKnownHost': (id: string) => void
  'vault:importSshConfig': () => { hosts: number; keys: number }

  'term:open': (sessionId: string, hostId: ID, cols: number, rows: number) => void
  'term:write': (sessionId: string, data: string) => void
  'term:resize': (sessionId: string, cols: number, rows: number) => void
  'term:close': (sessionId: string) => void

  'prompt:answer': (requestId: string, values: string[] | null) => void

  'sftp:open': (sessionId: string, hostId: ID) => { home: string }
  'sftp:list': (sessionId: string, path: string) => RemoteEntry[]
  'sftp:mkdir': (sessionId: string, path: string) => void
  'sftp:rename': (sessionId: string, from: string, to: string) => void
  'sftp:remove': (sessionId: string, entries: RemoteRef[]) => void
  'sftp:pickUpload': (directories: boolean) => string[]
  'sftp:upload': (sessionId: string, localPaths: string[], remoteDir: string) => void
  /** Asks where to save; resolves false when the dialog is cancelled. */
  'sftp:download': (sessionId: string, entries: RemoteRef[]) => boolean
  /** Saves into a folder of this device that `local:list` has shown, or one listed in it. */
  'sftp:downloadTo': (sessionId: string, entries: RemoteRef[], localDir: string) => void
  'sftp:close': (sessionId: string) => void
  'sftp:clearTransfers': () => void

  /** A folder of this device; `~` is the home folder. What it lists may be uploaded. */
  'local:list': (path: string) => LocalListing

  'forward:start': (id: ID) => void
  'forward:stop': (id: ID) => void
  'forward:statuses': () => ForwardStatus[]

  'keys:deploy': (keyId: ID, hostId: ID) => void

  'sync:status': () => SyncStatus
  'sync:signIn': () => SyncStatus
  'sync:signOut': () => SyncStatus
  'sync:now': (remotePassphrase?: string) => SyncStatus
  /** First run on a new device: fetch the vault from Drive and open it. */
  'sync:restore': (passphrase: string, remember: boolean) => void
  /** Delete the copy in Google Drive and sign out. The vault on this device stays. */
  'sync:deleteRemote': () => SyncStatus
  /**
   * Use a Google client entered in the app. Signs this device out of Google.
   * Refused where the system signs in (`client: 'system'`): there is none to enter.
   */
  'sync:setClient': (clientId: string, clientSecret: string) => SyncStatus
  /**
   * Forget the entered client and sign this device out of Google. The client of
   * the build is used again; without one, sync is off until a new one is entered.
   */
  'sync:clearClient': () => SyncStatus

  'app:info': () => AppInfo
  'app:openExternal': (url: string) => void
  /**
   * Download the newer release's installer and open it. A computer then quits,
   * to let it replace this copy; a phone's installer does the replacing itself.
   */
  'app:downloadUpdate': () => void
  'app:clipboardRead': () => string
  'app:clipboardWrite': (text: string) => void

  // The page's own window buttons, where it draws the title bar (Windows).
  'window:minimize': () => void
  /** Fill the screen, or go back to the size before. */
  'window:toggleMaximize': () => void
  /** As the system's close button: ends the app. */
  'window:close': () => void
}

/** What the core announces to the page. */
export interface EventMap {
  /** null when the vault was locked. */
  'vault:changed': VaultView | null
  'term:data': { sessionId: string; data: Uint8Array }
  /** How far the connection for a terminal has got, while it is opening. */
  'term:phase': TerminalPhase
  'term:exit': TerminalExit
  'prompt:request': PromptRequest
  'prompt:cancel': { requestId: string }
  'sftp:transfer': Transfer
  'sftp:transfersCleared': null
  /** Files are being dragged over the window, or no longer are. */
  'sftp:drag': boolean
  /** Files dropped on the window: their paths, which may now be uploaded. */
  'sftp:drop': string[]
  'forward:status': ForwardStatus
  'sync:status': SyncStatus
  /** The "Close Tab" menu item or its shortcut was used. */
  'menu:closeTab': null
  /** A later release than the running one exists. */
  'app:newerVersion': string
  /** Bytes fetched while downloading an update's installer. */
  'app:updateProgress': { received: number; total: number }
  /** The window fills the screen, or no longer does. */
  'window:maximized': boolean
}

export type InvokeChannel = keyof InvokeMap
export type EventChannel = keyof EventMap

/** Shape every request resolves to; errors travel as data so their codes survive the trip. */
export type IpcResult<T> = { ok: true; value: T } | { ok: false; code: string; message: string }
