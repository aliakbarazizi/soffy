export type ID = string

/** Every synced record carries these so two copies of the vault can be merged. */
export interface Stamped {
  id: ID
  createdAt: number
  updatedAt: number
}

// ---------- hosts ----------

/** `password` with nothing stored means "ask on every connect". */
export type AuthMethod = 'password' | 'key' | 'agent'

export interface EnvVar {
  name: string
  value: string
}

export interface Host extends Stamped {
  label: string
  address: string
  port: number
  username: string
  auth: AuthMethod
  password?: string
  keyId: ID | null
  groupId: ID | null
  tags: string[]
  color: string | null
  jumpHostId: ID | null
  startupCommand: string
  keepAliveSeconds: number
  connectTimeoutSeconds: number
  agentForwarding: boolean
  env: EnvVar[]
  terminalFontSize: number | null
  notes: string
  /**
   * The server's system, looked up once after connecting (`ubuntu`, `debian`,
   * `macos`, ...; `unknown` when it would not say). Missing: not looked up yet.
   * Set by the app, never by the person, so the host can show its logo.
   */
  os?: string
}

/** What the UI gets: same record, secret replaced by a flag. */
export type HostView = Omit<Host, 'password'> & { hasPassword: boolean }

/** `password`: undefined keeps the stored one, null clears it. */
export type HostInput = Omit<Host, 'id' | 'createdAt' | 'updatedAt' | 'password' | 'os'> & {
  id?: ID
  password?: string | null
}

export interface Group extends Stamped {
  name: string
}

// ---------- keys ----------

export type KeyAlgorithm = 'ed25519' | 'rsa' | 'ecdsa'

export interface SshKey extends Stamped {
  label: string
  keyType: string
  privateKey: string
  publicKey: string
  passphrase?: string
  fingerprint: string
}

export type KeyView = Omit<SshKey, 'privateKey' | 'passphrase'> & { hasPassphrase: boolean }

// ---------- port forwarding ----------

export type ForwardKind = 'local' | 'remote' | 'dynamic'

export interface PortForward extends Stamped {
  label: string
  hostId: ID
  kind: ForwardKind
  /** local/dynamic: listens on this device. remote: listens on the server. */
  bindAddress: string
  bindPort: number
  /** Unused for dynamic (SOCKS) forwards. */
  destAddress: string
  destPort: number
  autoStart: boolean
}

export type ForwardInput = Omit<PortForward, 'id' | 'createdAt' | 'updatedAt'> & { id?: ID }

export interface ForwardStatus {
  id: ID
  state: 'stopped' | 'starting' | 'running' | 'error'
  error: string | null
  connections: number
}

// ---------- snippets / known hosts ----------

export interface Snippet extends Stamped {
  label: string
  command: string
}

export type SnippetInput = { id?: ID; label: string; command: string }

/** id is `host:port`. */
export interface KnownHost extends Stamped {
  keyType: string
  fingerprint: string
}

// ---------- vault ----------

export const COLLECTIONS = ['hosts', 'groups', 'keys', 'forwards', 'snippets', 'knownHosts'] as const
export type Collection = (typeof COLLECTIONS)[number]

export interface VaultData {
  schema: 1
  hosts: Host[]
  groups: Group[]
  keys: SshKey[]
  forwards: PortForward[]
  snippets: Snippet[]
  knownHosts: KnownHost[]
  /** `<collection>:<id>` -> time of deletion, so deletes survive a merge. */
  tombstones: Record<string, number>
}

export interface VaultView {
  hosts: HostView[]
  groups: Group[]
  keys: KeyView[]
  forwards: PortForward[]
  snippets: Snippet[]
  knownHosts: KnownHost[]
}

export interface VaultStatus {
  exists: boolean
  unlocked: boolean
  /** The OS keychain is usable, so "stay unlocked on this device" can be offered. */
  canRemember: boolean
}

// ---------- prompts raised while connecting ----------

export type PromptRequest =
  | {
      kind: 'input'
      requestId: string
      title: string
      message: string
      fields: { label: string; secret: boolean }[]
      /** Set when the question and its labels were written by the server. */
      fromServer?: { address: string; text: string }
    }
  | {
      kind: 'hostkey'
      requestId: string
      host: string
      port: number
      keyType: string
      fingerprint: string
      /** Set when the server presents a different key than the one saved. */
      previousFingerprint: string | null
    }

// ---------- terminal ----------

/**
 * How far a connection has got, so the UI can show the steps rather than a bare
 * spinner: reaching the jump host, reaching the target, then authenticating.
 */
export type ConnectStage = 'jump' | 'reaching' | 'authenticating'

export interface TerminalPhase {
  sessionId: string
  stage: ConnectStage
}

export interface TerminalExit {
  sessionId: string
  reason: string | null
}

// ---------- sftp ----------

export interface RemoteEntry {
  name: string
  path: string
  isDir: boolean
  isLink: boolean
  size: number
  /** ms since epoch */
  mtime: number
  mode: number
}

export interface RemoteRef {
  path: string
  name: string
  isDir: boolean
}

/** A file or folder of this device, as the file manager lists it next to the server's. */
export interface LocalEntry {
  name: string
  path: string
  isDir: boolean
  isLink: boolean
  size: number
  /** ms since epoch */
  mtime: number
}

export interface LocalListing {
  /** The folder that was listed, as this device writes it. */
  path: string
  /** null at the top: there is nothing to go up to. */
  parent: string | null
  entries: LocalEntry[]
}

export interface Transfer {
  id: string
  sessionId: string
  direction: 'upload' | 'download'
  name: string
  localPath: string
  remotePath: string
  size: number
  transferred: number
  state: 'queued' | 'active' | 'done' | 'error'
  error: string | null
}

// ---------- sync ----------

/**
 * Where the Google client ID comes from: the build, the person using it, the
 * system (a phone names the app to Google itself, so there is none to enter),
 * or nowhere yet.
 */
export type GoogleClientSource = 'none' | 'builtin' | 'custom' | 'system'

export interface SyncStatus {
  /** There is a way to sign in: a Google client ID, or the system's own sign-in. */
  configured: boolean
  client: GoogleClientSource
  /** The client ID in use. Not a secret; shown so people can tell which one it is. */
  clientId: string | null
  signedIn: boolean
  account: string | null
  state: 'idle' | 'syncing' | 'error' | 'needs-passphrase'
  lastSyncAt: number | null
  error: string | null
}

export interface AppInfo {
  version: string
  platform: string
  /** A later release than this one, if a check has found it. */
  newerVersion: string | null
}
