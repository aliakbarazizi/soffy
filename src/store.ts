import { create } from 'zustand'
import type {
  AppInfo,
  ForwardStatus,
  ID,
  PromptRequest,
  SyncStatus,
  Transfer,
  VaultView
} from '@shared/types'
import { call, errorText, isCancelled, on } from './api'

export type Page = 'hosts' | 'forwards' | 'keys' | 'snippets' | 'settings'

export interface SessionTab {
  id: string
  kind: 'terminal' | 'sftp'
  hostId: ID
  title: string
}

export type TabStatus = 'connecting' | 'open' | 'closed'

export interface Toast {
  id: number
  kind: 'info' | 'error' | 'success'
  text: string
}

export interface ConfirmOptions {
  title: string
  message: string
  confirmLabel: string
  danger?: boolean
}

interface State {
  phase: 'loading' | 'welcome' | 'locked' | 'ready'
  canRemember: boolean
  info: AppInfo | null
  vault: VaultView | null
  page: Page
  tabs: SessionTab[]
  /** `vault` or the id of a session tab. */
  activeTab: string
  /** How each session's connection is doing, reported by the session itself. */
  tabStatus: Record<string, TabStatus>
  prompts: PromptRequest[]
  transfers: Record<string, Transfer>
  forwards: Record<ID, ForwardStatus>
  sync: SyncStatus | null
  toasts: Toast[]
  confirm: (ConfirmOptions & { resolve: (ok: boolean) => void }) | null
  /** Set while an update's installer is downloading; the app quits once it opens. */
  updateProgress: { received: number; total: number } | null
  /** The window fills the screen: its maximize button then puts it back. */
  maximized: boolean

  boot(): Promise<void>
  setPage(page: Page): void
  openSession(kind: SessionTab['kind'], hostId: ID): void
  closeTab(id: string): void
  activate(id: string): void
  setTabStatus(id: string, status: TabStatus): void
  toast(kind: Toast['kind'], text: string): void
  dismissToast(id: number): void
  answerPrompt(requestId: string, values: string[] | null): void
  ask(options: ConfirmOptions): Promise<boolean>
  settleConfirm(ok: boolean): void
}

let nextToast = 1
let booted = false

export const useApp = create<State>((set, get) => ({
  phase: 'loading',
  canRemember: false,
  info: null,
  vault: null,
  page: 'hosts',
  tabs: [],
  activeTab: 'vault',
  tabStatus: {},
  prompts: [],
  transfers: {},
  forwards: {},
  sync: null,
  toasts: [],
  confirm: null,
  updateProgress: null,
  maximized: false,

  async boot() {
    if (booted) return
    booted = true

    on('vault:changed', (vault) => {
      if (vault) set({ vault, phase: 'ready' })
      else {
        get().confirm?.resolve(false)
        set({
          vault: null,
          phase: 'locked',
          tabs: [],
          activeTab: 'vault',
          tabStatus: {},
          prompts: [],
          forwards: {},
          transfers: {},
          confirm: null
        })
      }
    })
    on('prompt:request', (request) => set((s) => ({ prompts: [...s.prompts, request] })))
    on('prompt:cancel', ({ requestId }) =>
      set((s) => ({ prompts: s.prompts.filter((p) => p.requestId !== requestId) }))
    )
    on('sftp:transfer', (transfer) =>
      set((s) => ({ transfers: { ...s.transfers, [transfer.id]: transfer } }))
    )
    on('sftp:transfersCleared', () =>
      set((s) => ({
        transfers: Object.fromEntries(
          Object.entries(s.transfers).filter(([, t]) => t.state === 'queued' || t.state === 'active')
        )
      }))
    )
    on('forward:status', (status) =>
      set((s) => ({ forwards: { ...s.forwards, [status.id]: status } }))
    )
    on('sync:status', (sync) => set({ sync }))
    on('app:newerVersion', (newerVersion) =>
      set((s) => ({ info: s.info && { ...s.info, newerVersion } }))
    )
    on('app:updateProgress', (updateProgress) => set({ updateProgress }))
    on('window:maximized', (maximized) => set({ maximized }))

    try {
      const [status, info, sync] = await Promise.all([
        call('vault:status'),
        call('app:info'),
        call('sync:status')
      ])
      set({ canRemember: status.canRemember, info, sync })
      if (!status.exists) set({ phase: 'welcome' })
      else if (!status.unlocked) set({ phase: 'locked' })
      else {
        const [vault, forwards] = await Promise.all([
          call('vault:snapshot'),
          call('forward:statuses')
        ])
        set({
          vault,
          phase: 'ready',
          forwards: Object.fromEntries(forwards.map((f) => [f.id, f]))
        })
      }
    } catch (err) {
      get().toast('error', errorText(err))
    }
  },

  setPage: (page) => set({ page, activeTab: 'vault' }),

  openSession(kind, hostId) {
    const host = get().vault?.hosts.find((h) => h.id === hostId)
    if (!host) return
    const base = kind === 'sftp' ? `${host.label} · files` : host.label
    const taken = new Set(get().tabs.map((t) => t.title))
    let title = base
    for (let n = 2; taken.has(title); n++) title = `${base} (${n})`
    const tab: SessionTab = { id: crypto.randomUUID(), kind, hostId, title }
    set((s) => ({ tabs: [...s.tabs, tab], activeTab: tab.id }))
  },

  closeTab(id) {
    set((s) => {
      const index = s.tabs.findIndex((t) => t.id === id)
      const tabs = s.tabs.filter((t) => t.id !== id)
      const activeTab =
        s.activeTab !== id ? s.activeTab : (tabs[index] ?? tabs[index - 1])?.id ?? 'vault'
      const { [id]: _closed, ...tabStatus } = s.tabStatus
      return { tabs, activeTab, tabStatus }
    })
  },

  activate: (id) => set({ activeTab: id }),

  setTabStatus(id, status) {
    // A session reports once more while it unmounts; its tab is gone by then.
    if (get().tabStatus[id] === status || !get().tabs.some((t) => t.id === id)) return
    set((s) => ({ tabStatus: { ...s.tabStatus, [id]: status } }))
  },

  toast(kind, text) {
    const id = nextToast++
    set((s) => ({ toasts: [...s.toasts.slice(-3), { id, kind, text }] }))
    setTimeout(() => get().dismissToast(id), kind === 'error' ? 9000 : 4000)
  },

  dismissToast: (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),

  answerPrompt(requestId, values) {
    set((s) => ({ prompts: s.prompts.filter((p) => p.requestId !== requestId) }))
    void call('prompt:answer', requestId, values)
  },

  ask(options) {
    get().confirm?.resolve(false)
    return new Promise((resolve) => set({ confirm: { ...options, resolve } }))
  },

  settleConfirm(ok) {
    get().confirm?.resolve(ok)
    set({ confirm: null })
  }
}))

/** Runs an action and reports a failure as a toast. Resolves undefined on failure. */
export async function attempt<T>(action: () => Promise<T>, success?: string): Promise<T | undefined> {
  try {
    const result = await action()
    if (success) useApp.getState().toast('success', success)
    return result
  } catch (err) {
    if (!isCancelled(err)) useApp.getState().toast('error', errorText(err))
    return undefined
  }
}

/** Like `attempt`, for actions with no result: resolves whether it worked. */
export async function succeeds(action: () => Promise<unknown>, success?: string): Promise<boolean> {
  return (
    (await attempt(async () => {
      await action()
      return true
    }, success)) === true
  )
}
