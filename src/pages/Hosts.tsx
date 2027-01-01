import {
  Copy,
  CopyPlus,
  FolderInput,
  FolderOpen,
  Pencil,
  Plus,
  Search,
  Server,
  SquareTerminal,
  Terminal,
  Trash2,
  X
} from 'lucide-react'
import { useMemo, useState, type CSSProperties, type ReactNode } from 'react'
import type { AuthMethod, EnvVar, Group, HostInput, HostView } from '@shared/types'
import { copyText, importSshConfig } from '../actions'
import { call, errorText } from '../api'
import { MoreButton, showMenu, type MenuItems } from '../components/ContextMenu'
import { OsIcon, osBrand } from '../components/OsIcon'
import { useBack, usePhone } from '../phone'
import { attempt, succeeds, useApp } from '../store'
import { Field, Modal, SecretInput, Segmented } from '../ui'

const COLORS = ['#4fd1a5', '#6aa9f7', '#b592f5', '#f08fb7', '#f0616d', '#e8b04b']
const NEW_GROUP = '__new__'

/**
 * The colour of a host's tile: the one chosen for it, else the colour of the
 * system it runs once that is known, else a stable one of its own, so the grid
 * reads as a set of distinct servers instead of a wall of identical tiles.
 */
function hostAccent(host: HostView): string {
  if (host.color) return host.color
  const system = osBrand(host.os)
  if (system) return system.color
  let hash = 0
  const seed = host.id || host.address || host.label
  for (let i = 0; i < seed.length; i++) hash = (hash * 31 + seed.charCodeAt(i)) >>> 0
  return COLORS[hash % COLORS.length]
}

interface Draft {
  label: string
  address: string
  port: string
  username: string
  auth: AuthMethod
  password: string
  clearPassword: boolean
  keyId: string
  groupId: string
  newGroup: string
  tags: string
  color: string | null
  jumpHostId: string
  startupCommand: string
  keepAliveSeconds: string
  connectTimeoutSeconds: string
  agentForwarding: boolean
  env: EnvVar[]
  terminalFontSize: string
  notes: string
}

function draftOf(host: HostView | null, groupId: string | null): Draft {
  return {
    label: host?.label ?? '',
    address: host?.address ?? '',
    port: String(host?.port ?? 22),
    username: host?.username ?? '',
    auth: host?.auth ?? 'password',
    password: '',
    clearPassword: false,
    keyId: host?.keyId ?? '',
    groupId: host?.groupId ?? groupId ?? '',
    newGroup: '',
    tags: host?.tags.join(', ') ?? '',
    color: host?.color ?? null,
    jumpHostId: host?.jumpHostId ?? '',
    startupCommand: host?.startupCommand ?? '',
    keepAliveSeconds: String(host?.keepAliveSeconds ?? 30),
    connectTimeoutSeconds: String(host?.connectTimeoutSeconds ?? 20),
    agentForwarding: host?.agentForwarding ?? false,
    env: host?.env ?? [],
    terminalFontSize: host?.terminalFontSize ? String(host.terminalFontSize) : '',
    notes: host?.notes ?? ''
  }
}

function HostEditor(props: {
  host: HostView | null
  defaultGroupId: string | null
  onClose(): void
}): ReactNode {
  const { host } = props
  const vault = useApp((s) => s.vault)!
  const setPage = useApp((s) => s.setPage)
  const toast = useApp((s) => s.toast)
  const [draft, setDraft] = useState(() => draftOf(host, props.defaultGroupId))
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  useBack(props.onClose, usePhone())

  const set = <K extends keyof Draft>(key: K, value: Draft[K]): void =>
    setDraft((d) => ({ ...d, [key]: value }))

  const jumpChoices = vault.hosts.filter((h) => h.id !== host?.id)

  const save = async (): Promise<void> => {
    if (busy) return
    setError('')
    if (!draft.address.trim()) return setError('Enter the address of the server.')
    const port = Number(draft.port)
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      return setError('Port must be between 1 and 65535.')
    }
    if (draft.auth === 'key' && !draft.keyId) return setError('Pick the key to sign in with.')
    if (draft.groupId === NEW_GROUP && !draft.newGroup.trim()) {
      return setError('Name the new group.')
    }

    setBusy(true)
    try {
      let groupId: string | null = draft.groupId || null
      if (groupId === NEW_GROUP) {
        groupId = (await call('vault:saveGroup', { name: draft.newGroup })).id
      }
      const input: HostInput = {
        id: host?.id,
        label: draft.label,
        address: draft.address,
        port,
        username: draft.username,
        auth: draft.auth,
        password: draft.password ? draft.password : draft.clearPassword ? null : undefined,
        keyId: draft.keyId || null,
        groupId,
        tags: draft.tags.split(','),
        color: draft.color,
        jumpHostId: draft.jumpHostId || null,
        startupCommand: draft.startupCommand,
        keepAliveSeconds: Number(draft.keepAliveSeconds) || 0,
        connectTimeoutSeconds: Number(draft.connectTimeoutSeconds) || 20,
        agentForwarding: draft.agentForwarding,
        env: draft.env,
        terminalFontSize: Number(draft.terminalFontSize) || null,
        notes: draft.notes
      }
      await call('vault:saveHost', input)
      props.onClose()
    } catch (err) {
      setError(errorText(err))
      setBusy(false)
    }
  }

  const remove = async (): Promise<void> => {
    if (host && (await removeHost(host))) props.onClose()
  }

  const copyPassword = async (): Promise<void> => {
    if (!host) return
    const password = await attempt(() => call('vault:revealPassword', host.id))
    if (!password) return
    await call('app:clipboardWrite', password)
    toast('success', 'Password copied.')
  }

  const passwordPlaceholder = draft.clearPassword
    ? 'Will be removed'
    : host?.hasPassword
      ? 'Saved — type to replace'
      : 'Empty: ask on every connect'

  return (
    <form
      className="drawer"
      onSubmit={(e) => {
        e.preventDefault()
        void save()
      }}
    >
      <div className="drawer-head">
        <span className="grow truncate">{host ? `Edit ${host.label}` : 'New host'}</span>
        <button type="button" className="icon-btn" aria-label="Close" onClick={props.onClose}>
          <X size={16} />
        </button>
      </div>

      <div className="drawer-body">
        <div className="field-row">
          <Field label="Address">
            <input
              className="input"
              value={draft.address}
              placeholder="example.com or 10.0.0.5"
              autoFocus={!host}
              spellCheck={false}
              onChange={(e) => set('address', e.target.value)}
            />
          </Field>
          <Field label="Port" className="narrow">
            <input
              className="input"
              inputMode="numeric"
              value={draft.port}
              onChange={(e) => set('port', e.target.value)}
            />
          </Field>
        </div>
        <Field label="Name">
          <input
            className="input"
            value={draft.label}
            placeholder={draft.address || 'Shown in the list'}
            onChange={(e) => set('label', e.target.value)}
          />
        </Field>
        <div className="field-row">
          <Field label="Group">
            <select className="select" value={draft.groupId} onChange={(e) => set('groupId', e.target.value)}>
              <option value="">No group</option>
              {vault.groups.map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
              <option value={NEW_GROUP}>New group…</option>
            </select>
          </Field>
          <Field label="Colour">
            <div className="swatches">
              <button
                type="button"
                className={`swatch none ${draft.color === null ? 'on' : ''}`}
                aria-label="No colour"
                onClick={() => set('color', null)}
              />
              {COLORS.map((color) => (
                <button
                  key={color}
                  type="button"
                  className={`swatch ${draft.color === color ? 'on' : ''}`}
                  style={{ background: color }}
                  aria-label={`Colour ${color}`}
                  onClick={() => set('color', color)}
                />
              ))}
            </div>
          </Field>
        </div>
        {draft.groupId === NEW_GROUP && (
          <Field label="New group name">
            <input
              className="input"
              value={draft.newGroup}
              autoFocus
              onChange={(e) => set('newGroup', e.target.value)}
            />
          </Field>
        )}
        <Field label="Tags" hint="Separate with commas.">
          <input
            className="input"
            value={draft.tags}
            placeholder="prod, database"
            onChange={(e) => set('tags', e.target.value)}
          />
        </Field>

        <div className="form-section">Sign-in</div>
        <Field label="User name" hint={draft.username ? undefined : 'Empty: ask on every connect.'}>
          <input
            className="input"
            value={draft.username}
            placeholder="root"
            spellCheck={false}
            autoCapitalize="off"
            onChange={(e) => set('username', e.target.value)}
          />
        </Field>
        <div className="field">
          <span className="field-label">Sign in with</span>
          <Segmented<AuthMethod>
            value={draft.auth}
            onChange={(v) => set('auth', v)}
            options={[
              { value: 'password', label: 'Password' },
              { value: 'key', label: 'SSH key' },
              { value: 'agent', label: 'SSH agent' }
            ]}
          />
        </div>
        {draft.auth === 'password' && (
          <Field label="Password">
            <SecretInput
              value={draft.password}
              placeholder={passwordPlaceholder}
              onChange={(v) => setDraft((d) => ({ ...d, password: v, clearPassword: false }))}
            />
            {host?.hasPassword && !draft.password && !draft.clearPassword && (
              <span className="field-hint">
                <button type="button" className="link" onClick={() => void copyPassword()}>
                  Copy saved password
                </button>
                {' · '}
                <button type="button" className="link" onClick={() => set('clearPassword', true)}>
                  Remove it
                </button>
              </span>
            )}
          </Field>
        )}
        {draft.auth === 'key' && (
          <Field
            label="Key"
            hint={
              vault.keys.length === 0 ? (
                <>
                  No keys in the vault yet.{' '}
                  <button type="button" className="link" onClick={() => setPage('keys')}>
                    Add one
                  </button>
                </>
              ) : undefined
            }
          >
            <select className="select" value={draft.keyId} onChange={(e) => set('keyId', e.target.value)}>
              <option value="">Choose a key…</option>
              {vault.keys.map((k) => (
                <option key={k.id} value={k.id}>
                  {k.label} ({k.keyType})
                </option>
              ))}
            </select>
          </Field>
        )}
        {draft.auth === 'agent' && (
          <span className="field-hint">
            Uses the keys loaded in the SSH agent of whichever device you connect from. Nothing is
            stored in the vault.
          </span>
        )}

        <div className="form-section">Connection</div>
        <Field label="Connect through (jump host)">
          <select className="select" value={draft.jumpHostId} onChange={(e) => set('jumpHostId', e.target.value)}>
            <option value="">Directly</option>
            {jumpChoices.map((h) => (
              <option key={h.id} value={h.id}>
                {h.label}
              </option>
            ))}
          </select>
        </Field>
        <div className="field-row">
          <Field label="Keep-alive (seconds)" hint="0 turns it off.">
            <input
              className="input"
              inputMode="numeric"
              value={draft.keepAliveSeconds}
              onChange={(e) => set('keepAliveSeconds', e.target.value)}
            />
          </Field>
          <Field label="Connect timeout (seconds)">
            <input
              className="input"
              inputMode="numeric"
              value={draft.connectTimeoutSeconds}
              onChange={(e) => set('connectTimeoutSeconds', e.target.value)}
            />
          </Field>
        </div>
        <label className="check">
          <input
            type="checkbox"
            checked={draft.agentForwarding}
            onChange={(e) => set('agentForwarding', e.target.checked)}
          />
          <span>
            Forward my SSH agent
            <div className="field-hint">Only for servers you fully trust.</div>
          </span>
        </label>

        <div className="form-section">Terminal</div>
        <Field label="Run after connecting">
          <input
            className="input mono"
            value={draft.startupCommand}
            placeholder="cd /srv/app && git status"
            spellCheck={false}
            onChange={(e) => set('startupCommand', e.target.value)}
          />
        </Field>
        <Field label="Font size" className="narrow">
          <input
            className="input"
            inputMode="numeric"
            value={draft.terminalFontSize}
            placeholder="13"
            onChange={(e) => set('terminalFontSize', e.target.value)}
          />
        </Field>
        <div className="field">
          <span className="field-label">Environment variables</span>
          {draft.env.map((variable, index) => (
            <div className="env-row" key={index}>
              <input
                className="input mono"
                value={variable.name}
                placeholder="NAME"
                spellCheck={false}
                aria-label="Variable name"
                onChange={(e) =>
                  set(
                    'env',
                    draft.env.map((v, i) => (i === index ? { ...v, name: e.target.value } : v))
                  )
                }
              />
              <input
                className="input mono"
                value={variable.value}
                placeholder="value"
                spellCheck={false}
                aria-label="Variable value"
                onChange={(e) =>
                  set(
                    'env',
                    draft.env.map((v, i) => (i === index ? { ...v, value: e.target.value } : v))
                  )
                }
              />
              <button
                type="button"
                className="icon-btn"
                aria-label="Remove variable"
                onClick={() =>
                  set(
                    'env',
                    draft.env.filter((_, i) => i !== index)
                  )
                }
              >
                <X size={14} />
              </button>
            </div>
          ))}
          <div>
            <button
              type="button"
              className="btn small"
              onClick={() => set('env', [...draft.env, { name: '', value: '' }])}
            >
              <Plus size={13} /> Add variable
            </button>
          </div>
          <span className="field-hint">The server must allow them (AcceptEnv).</span>
        </div>

        <div className="form-section">Notes</div>
        <textarea
          className="textarea"
          value={draft.notes}
          aria-label="Notes"
          onChange={(e) => set('notes', e.target.value)}
        />
      </div>

      {error && (
        <div className="error-text" style={{ padding: '8px 16px 0' }}>
          {error}
        </div>
      )}
      <div className="drawer-foot">
        <button className="btn primary" disabled={busy}>
          {host ? 'Save' : 'Add host'}
        </button>
        <button type="button" className="btn" onClick={props.onClose}>
          Cancel
        </button>
        <div className="grow" />
        {host && (
          <button type="button" className="btn danger" onClick={() => void remove()}>
            <Trash2 size={14} /> Delete
          </button>
        )}
      </div>
    </form>
  )
}

function GroupDialog(props: { group: Group; onClose(): void }): ReactNode {
  const ask = useApp((s) => s.ask)
  const [name, setName] = useState(props.group.name)

  const save = async (): Promise<void> => {
    const saved = await attempt(() => call('vault:saveGroup', { id: props.group.id, name }))
    if (saved) props.onClose()
  }
  const remove = async (): Promise<void> => {
    const ok = await ask({
      title: `Delete group ${props.group.name}?`,
      message: 'Its hosts are kept and move to "No group".',
      confirmLabel: 'Delete group',
      danger: true
    })
    if (!ok) return
    await attempt(() => call('vault:deleteGroup', props.group.id))
    props.onClose()
  }

  return (
    <Modal
      title="Group"
      onClose={props.onClose}
      onSubmit={() => void save()}
      footer={
        <>
          <button type="button" className="btn danger" onClick={() => void remove()}>
            Delete group
          </button>
          <div className="grow" />
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!name.trim()}>
            Save
          </button>
        </>
      }
    >
      <Field label="Name">
        <input className="input" value={name} autoFocus onChange={(e) => setName(e.target.value)} />
      </Field>
    </Modal>
  )
}

/** What saving a host takes, from what the page has of it. No password: leaving it out keeps the stored one. */
function inputOf(host: HostView): HostInput {
  const { id: _id, createdAt: _created, updatedAt: _updated, hasPassword: _has, os: _os, ...input } = host
  return input
}

/** Asks, then deletes the host. Resolves true once it is gone. */
async function removeHost(host: HostView): Promise<boolean> {
  const { vault, ask } = useApp.getState()
  const tunnels = vault?.forwards.filter((f) => f.hostId === host.id).length ?? 0
  const ok = await ask({
    title: `Delete ${host.label}?`,
    message:
      'The host is removed from the vault on every device.' +
      (tunnels ? `\n${tunnels} port forward${tunnels > 1 ? 's' : ''} using it will be deleted too.` : ''),
    confirmLabel: 'Delete host',
    danger: true
  })
  return ok && succeeds(() => call('vault:deleteHost', host.id))
}

/** The menu of a host: everything its tile and its editor can do, one right-click away. */
function hostMenu(host: HostView, onEdit: () => void): MenuItems {
  const { vault, openSession } = useApp.getState()
  const groups = [...(vault?.groups ?? [])].sort((a, b) => a.name.localeCompare(b.name))
  const moveTo = (groupId: string | null) => (): void =>
    void attempt(() => call('vault:saveHost', { ...inputOf(host), id: host.id, groupId }))
  const duplicate = (): void =>
    void attempt(
      () => call('vault:saveHost', { ...inputOf(host), label: `${host.label} copy` }),
      // The page never holds a stored password, so a copy cannot carry it.
      host.hasPassword ? 'Duplicated. The copy asks for the password.' : 'Duplicated.'
    )
  const login = host.username ? `${host.username}@` : ''
  return [
    {
      label: 'Connect',
      icon: <SquareTerminal size={15} />,
      hint: '↵',
      onSelect: () => openSession('terminal', host.id)
    },
    {
      label: 'Browse files',
      icon: <FolderOpen size={15} />,
      onSelect: () => openSession('sftp', host.id)
    },
    '-',
    { label: 'Edit', icon: <Pencil size={15} />, hint: 'E', onSelect: onEdit },
    { label: 'Duplicate', icon: <CopyPlus size={15} />, onSelect: duplicate },
    groups.length > 0 && {
      label: 'Move to group',
      icon: <FolderInput size={15} />,
      items: [
        ...groups.map((group) => ({
          label: group.name,
          checked: host.groupId === group.id,
          onSelect: moveTo(group.id)
        })),
        '-',
        { label: 'No group', checked: !groups.some((g) => g.id === host.groupId), onSelect: moveTo(null) }
      ]
    },
    '-',
    {
      label: 'Copy address',
      icon: <Copy size={15} />,
      onSelect: () => void copyText(host.address, 'Address copied.')
    },
    {
      label: 'Copy SSH command',
      icon: <Terminal size={15} />,
      onSelect: () =>
        void copyText(
          `ssh ${login}${host.address}${host.port !== 22 ? ` -p ${host.port}` : ''}`,
          'SSH command copied.'
        )
    },
    '-',
    { label: 'Delete', icon: <Trash2 size={15} />, danger: true, onSelect: () => void removeHost(host) }
  ]
}

function HostCard(props: { host: HostView; editing: boolean; onEdit(): void }): ReactNode {
  const { host } = props
  const openSession = useApp((s) => s.openSession)
  // A finger has no double-click: on a phone one tap connects.
  const touch = useApp((s) => s.info?.platform === 'android' || s.info?.platform === 'ios')
  const target = `${host.username ? host.username + '@' : ''}${host.address}${host.port !== 22 ? ':' + host.port : ''}`
  return (
    <div
      className={`host-card ${props.editing ? 'editing' : ''}`}
      style={{ '--host-accent': hostAccent(host) } as CSSProperties}
      tabIndex={0}
      title={touch ? undefined : 'Double-click to connect'}
      onClick={() => touch && openSession('terminal', host.id)}
      onDoubleClick={() => !touch && openSession('terminal', host.id)}
      onContextMenu={(e) => showMenu(e, hostMenu(host, props.onEdit))}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey) return
        if (e.key === 'Enter') openSession('terminal', host.id)
        if (e.key === 'e' || e.key === 'E') props.onEdit()
      }}
    >
      <div className="host-icon" title={osBrand(host.os)?.name}>
        <OsIcon os={host.os} size={20} fallback={<Server size={18} />} />
      </div>
      <div className="grow">
        <div className="host-name truncate">{host.label}</div>
        <div className="host-target truncate">{target}</div>
        {host.tags.length > 0 && (
          <div className="host-tags">
            {host.tags.map((tag) => (
              <span key={tag} className="chip">
                {tag}
              </span>
            ))}
          </div>
        )}
      </div>
      <div
        className="host-actions"
        onClick={(e) => e.stopPropagation()}
        onDoubleClick={(e) => e.stopPropagation()}
      >
        <button
          className="icon-btn"
          title="Open terminal"
          aria-label={`Open terminal on ${host.label}`}
          onClick={() => openSession('terminal', host.id)}
        >
          <SquareTerminal size={16} />
        </button>
        <button
          className="icon-btn"
          title="Browse files (SFTP)"
          aria-label={`Browse files on ${host.label}`}
          onClick={() => openSession('sftp', host.id)}
        >
          <FolderOpen size={16} />
        </button>
        <button
          className="icon-btn"
          title="Edit"
          aria-label={`Edit ${host.label}`}
          onClick={props.onEdit}
        >
          <Pencil size={15} />
        </button>
        <MoreButton
          label={`More for ${host.label}`}
          menu={() => hostMenu(host, props.onEdit)}
        />
      </div>
    </div>
  )
}

export function HostsPage(): ReactNode {
  const vault = useApp((s) => s.vault)!
  const [query, setQuery] = useState('')
  const [filter, setFilter] = useState<string | null>(null)
  const [editing, setEditing] = useState<string | 'new' | null>(null)
  const [groupDialog, setGroupDialog] = useState<Group | null>(null)

  const activeFilter = filter && vault.groups.some((g) => g.id === filter) ? filter : null
  const editingHost = editing && editing !== 'new' ? vault.hosts.find((h) => h.id === editing) : null

  const sections = useMemo(() => {
    const needle = query.trim().toLowerCase()
    const matches = vault.hosts
      .filter((h) => !activeFilter || h.groupId === activeFilter)
      .filter(
        (h) =>
          !needle ||
          [h.label, h.address, h.username, ...h.tags].some((v) => v.toLowerCase().includes(needle))
      )
      .sort((a, b) => a.label.localeCompare(b.label, undefined, { sensitivity: 'base' }))

    const groups = [...vault.groups].sort((a, b) => a.name.localeCompare(b.name))
    const result: { group: Group | null; hosts: HostView[] }[] = groups
      .map((group) => ({ group, hosts: matches.filter((h) => h.groupId === group.id) }))
      .filter((section) => section.hosts.length > 0 || (!needle && activeFilter === section.group.id))
    const loose = matches.filter((h) => !groups.some((g) => g.id === h.groupId))
    if (loose.length > 0) result.push({ group: null, hosts: loose })
    return result
  }, [vault.hosts, vault.groups, query, activeFilter])

  return (
    <div className="with-drawer">
      <div className="page">
        <div className="page-head">
          <div className="page-title">Hosts</div>
          <div className="grow" />
          <div className="search">
            <Search size={14} />
            <input
              className="input"
              value={query}
              placeholder="Search hosts"
              aria-label="Search hosts"
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>
          <button className="btn primary fab" onClick={() => setEditing('new')}>
            <Plus size={15} /> New host
          </button>
        </div>

        {vault.groups.length > 0 && (
          <div className="filters">
            <button className={`filter ${activeFilter ? '' : 'on'}`} onClick={() => setFilter(null)}>
              All
            </button>
            {[...vault.groups]
              .sort((a, b) => a.name.localeCompare(b.name))
              .map((group) => (
                <button
                  key={group.id}
                  className={`filter ${activeFilter === group.id ? 'on' : ''}`}
                  onClick={() => setFilter(group.id)}
                >
                  {group.name}
                </button>
              ))}
          </div>
        )}

        <div
          className="page-body"
          onContextMenu={(e) => {
            const platform = useApp.getState().info?.platform
            showMenu(e, [
              { label: 'New host', icon: <Plus size={15} />, onSelect: () => setEditing('new') },
              platform !== 'android' &&
                platform !== 'ios' && {
                  label: 'Import from ~/.ssh/config',
                  icon: <FolderInput size={15} />,
                  onSelect: () => void importSshConfig()
                }
            ])
          }}
        >
          {vault.hosts.length === 0 ? (
            <div className="empty">
              <Server size={34} />
              <h3>No hosts yet</h3>
              <p>Add a server to open a terminal, move files or forward ports.</p>
              <div className="empty-actions">
                <button className="btn primary" onClick={() => setEditing('new')}>
                  <Plus size={15} /> New host
                </button>
                <button className="btn desktop-only" onClick={() => void importSshConfig()}>
                  Import from ~/.ssh/config
                </button>
              </div>
            </div>
          ) : sections.length === 0 ? (
            <div className="empty">
              <Search size={30} />
              <h3>No host matches</h3>
            </div>
          ) : (
            sections.map(({ group, hosts }) => (
              <div key={group?.id ?? 'none'} className="host-section">
                {(vault.groups.length > 0 || group) && (
                  <div
                    className="section-title"
                    onContextMenu={
                      group
                        ? (e) =>
                            showMenu(e, [
                              {
                                label: 'Rename or delete group',
                                icon: <Pencil size={15} />,
                                onSelect: () => setGroupDialog(group)
                              }
                            ])
                        : undefined
                    }
                  >
                    <span>{group ? group.name : 'No group'}</span>
                    <span className="section-count">{hosts.length}</span>
                    {group && (
                      <button
                        className="icon-btn"
                        title="Rename or delete group"
                        aria-label={`Edit group ${group.name}`}
                        onClick={() => setGroupDialog(group)}
                      >
                        <Pencil size={12} />
                      </button>
                    )}
                  </div>
                )}
                <div className="host-grid">
                  {hosts.map((host) => (
                    <HostCard
                      key={host.id}
                      host={host}
                      editing={editing === host.id}
                      onEdit={() => setEditing(host.id)}
                    />
                  ))}
                </div>
              </div>
            ))
          )}
        </div>
      </div>

      {(editing === 'new' || editingHost) && (
        <HostEditor
          key={editing}
          host={editingHost ?? null}
          defaultGroupId={activeFilter}
          onClose={() => setEditing(null)}
        />
      )}
      {groupDialog && <GroupDialog group={groupDialog} onClose={() => setGroupDialog(null)} />}
    </div>
  )
}
