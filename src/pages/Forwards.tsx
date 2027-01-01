import {
  ArrowLeftRight,
  ChevronRight,
  Copy,
  CopyPlus,
  Database,
  Globe,
  MonitorSmartphone,
  Pencil,
  Play,
  Plus,
  Server,
  Share2,
  Square,
  Trash2,
  TriangleAlert
} from 'lucide-react'
import { useState, type ReactNode } from 'react'
import type { ForwardInput, ForwardKind, ForwardStatus, PortForward } from '@shared/types'
import { call, errorText } from '../api'
import { MoreButton, showMenu, type MenuItems } from '../components/ContextMenu'
import { attempt, useApp } from '../store'
import { Field, Modal, Segmented } from '../ui'

type State = ForwardStatus['state']

const KIND_LABEL: Record<ForwardKind, string> = {
  local: 'Local',
  remote: 'Remote',
  dynamic: 'SOCKS proxy'
}

const KIND_HELP: Record<ForwardKind, string> = {
  local: 'Open a port on this device that leads to something the server can reach (ssh -L).',
  remote: 'Open a port on the server that leads to something this device can reach (ssh -R).',
  dynamic: 'Open a SOCKS5 proxy on this device that sends traffic out through the server (ssh -D).'
}

const DOT: Record<State, string> = { stopped: '', starting: 'busy', running: 'on', error: 'bad' }

/** What a first tunnel is usually for; each opens the dialog on its kind. */
const RECIPES: { kind: ForwardKind; icon: ReactNode; title: string; text: string; flow: string }[] =
  [
    {
      kind: 'local',
      icon: <Database size={18} />,
      title: 'Reach something behind a server',
      text: 'A database or admin page that only the server can see appears on a port of this device.',
      flow: 'this device → server → service'
    },
    {
      kind: 'remote',
      icon: <Share2 size={18} />,
      title: 'Show a local site to a server',
      text: 'A port on the server leads back to something running on this device.',
      flow: 'server → this device → site'
    },
    {
      kind: 'dynamic',
      icon: <Globe size={18} />,
      title: 'Browse through a server',
      text: 'A SOCKS proxy on this device sends your traffic out from the server.',
      flow: 'this device → server → anywhere'
    }
  ]

const isLoopback = (address: string): boolean =>
  ['127.0.0.1', 'localhost', '::1', ''].includes(address.trim())

/** `address:port`; an IPv6 address goes in brackets so the port stays readable. */
function endpoint(address: string, port: string | number): string {
  const host = address.trim()
  return `${host.includes(':') ? `[${host}]` : host}:${port}`
}

/** The address to paste elsewhere: a listener on every address is reached on this one. */
function reachable(forward: PortForward): string {
  const everywhere = ['0.0.0.0', '::', ''].includes(forward.bindAddress.trim())
  return endpoint(everywhere ? '127.0.0.1' : forward.bindAddress, forward.bindPort)
}

function stateText(status: ForwardStatus | undefined): string {
  const state = status?.state ?? 'stopped'
  if (state === 'running') {
    const open = status?.connections ?? 0
    return `Running · ${open} open connection${open === 1 ? '' : 's'}`
  }
  if (state === 'starting') return 'Starting…'
  return state === 'error' ? 'Failed' : 'Stopped'
}

/** A tunnel drawn from where traffic enters to where it comes out. */
function Route(props: {
  kind: ForwardKind
  listen: string
  target: string
  host: string
  className?: string
  onCopy?(): void
}): ReactNode {
  const device = { icon: <MonitorSmartphone size={13} />, name: 'This device' }
  const server = {
    icon: props.kind === 'dynamic' ? <Globe size={13} /> : <Server size={13} />,
    name: props.host
  }
  const [from, to] = props.kind === 'remote' ? [server, device] : [device, server]

  return (
    <div className={`route ${props.className ?? ''}`}>
      <div className="route-end">
        <div className="route-where">
          {from.icon}
          <span className="truncate">{from.name}</span>
        </div>
        {props.onCopy ? (
          <button
            type="button"
            className="route-address"
            title="Copy the address"
            aria-label={`Copy ${props.listen}`}
            onClick={props.onCopy}
          >
            <span className="truncate">{props.listen}</span>
            <Copy size={12} />
          </button>
        ) : (
          <div className="route-address">
            <span className="truncate">{props.listen}</span>
          </div>
        )}
      </div>
      <div className="route-link" aria-hidden>
        <span className="route-line" />
        <ChevronRight size={15} />
      </div>
      <div className="route-end">
        <div className="route-where">
          {to.icon}
          <span className="truncate">{to.name}</span>
        </div>
        <div className="route-address">
          <span className="truncate">{props.kind === 'dynamic' ? 'anywhere' : props.target}</span>
        </div>
      </div>
    </div>
  )
}

function ForwardDialog(props: {
  forward: PortForward | null
  kind?: ForwardKind
  onClose(): void
}): ReactNode {
  const { forward } = props
  const hosts = useApp((s) => s.vault!.hosts)
  const [label, setLabel] = useState(forward?.label ?? '')
  const [hostId, setHostId] = useState(forward?.hostId ?? hosts[0]?.id ?? '')
  const [kind, setKind] = useState<ForwardKind>(forward?.kind ?? props.kind ?? 'local')
  const [bindAddress, setBindAddress] = useState(forward?.bindAddress ?? '127.0.0.1')
  const [bindPort, setBindPort] = useState(forward ? String(forward.bindPort) : '')
  const [destAddress, setDestAddress] = useState(forward?.destAddress || '127.0.0.1')
  const [destPort, setDestPort] = useState(forward?.destPort ? String(forward.destPort) : '')
  const [autoStart, setAutoStart] = useState(forward?.autoStart ?? false)
  const [error, setError] = useState('')

  const listenSide = kind === 'remote' ? 'the server' : 'this device'
  const targetSide = kind === 'remote' ? 'this device' : 'the server'

  const submit = async (): Promise<void> => {
    setError('')
    const input: ForwardInput = {
      id: forward?.id,
      // An auto-generated label is regenerated so it keeps matching the ports.
      label: forward && label === forward.label && isGenerated(forward) ? '' : label,
      hostId,
      kind,
      bindAddress,
      bindPort: Number(bindPort),
      destAddress,
      destPort: Number(destPort),
      autoStart
    }
    try {
      await call('vault:saveForward', input)
      props.onClose()
    } catch (err) {
      setError(errorText(err))
    }
  }

  return (
    <Modal
      wide
      title={forward ? 'Edit port forward' : 'New port forward'}
      onClose={props.onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!hostId}>
            {forward ? 'Save' : 'Add'}
          </button>
        </>
      }
    >
      <div className="field">
        <Segmented<ForwardKind>
          value={kind}
          onChange={setKind}
          options={[
            { value: 'local', label: 'Local' },
            { value: 'remote', label: 'Remote' },
            { value: 'dynamic', label: 'SOCKS proxy' }
          ]}
        />
        <span className="field-hint">{KIND_HELP[kind]}</span>
        <Route
          className="preview"
          kind={kind}
          listen={endpoint(bindAddress, bindPort.trim() || '…')}
          target={endpoint(destAddress, destPort.trim() || '…')}
          host={hosts.find((h) => h.id === hostId)?.label ?? 'The server'}
        />
      </div>
      <Field label="Through host">
        <select className="select" value={hostId} onChange={(e) => setHostId(e.target.value)}>
          {hosts.length === 0 && <option value="">Add a host first</option>}
          {hosts.map((h) => (
            <option key={h.id} value={h.id}>
              {h.label}
            </option>
          ))}
        </select>
      </Field>
      <div className="field-row">
        <Field label={`Listen on ${listenSide}`}>
          <input
            className="input mono"
            value={bindAddress}
            spellCheck={false}
            onChange={(e) => setBindAddress(e.target.value)}
          />
        </Field>
        <Field label="Port" className="narrow">
          <input
            className="input mono"
            inputMode="numeric"
            value={bindPort}
            placeholder="8080"
            autoFocus={!forward}
            onChange={(e) => setBindPort(e.target.value)}
          />
        </Field>
      </div>
      {!isLoopback(bindAddress) && (
        <div className="notice warn">
          <TriangleAlert size={16} color="var(--warn)" />
          <span>
            With this address, other machines that can reach {listenSide} can use the tunnel too.
            Use 127.0.0.1 to keep it private.
          </span>
        </div>
      )}
      {kind !== 'dynamic' && (
        <div className="field-row">
          <Field label={`Send to (as seen from ${targetSide})`}>
            <input
              className="input mono"
              value={destAddress}
              spellCheck={false}
              onChange={(e) => setDestAddress(e.target.value)}
            />
          </Field>
          <Field label="Port" className="narrow">
            <input
              className="input mono"
              inputMode="numeric"
              value={destPort}
              placeholder="5432"
              onChange={(e) => setDestPort(e.target.value)}
            />
          </Field>
        </div>
      )}
      <Field label="Name" hint="Optional.">
        <input className="input" value={label} onChange={(e) => setLabel(e.target.value)} />
      </Field>
      <label className="check">
        <input type="checkbox" checked={autoStart} onChange={(e) => setAutoStart(e.target.checked)} />
        <span>Start automatically when the vault is unlocked</span>
      </label>
      {error && <div className="error-text">{error}</div>}
    </Modal>
  )
}

function isGenerated(forward: PortForward): boolean {
  return (
    forward.label === `SOCKS on ${forward.bindPort}` ||
    forward.label === `${forward.bindPort} → ${forward.destAddress}:${forward.destPort}`
  )
}

function Tunnel(props: {
  forward: PortForward
  status: ForwardStatus | undefined
  onEdit(): void
}): ReactNode {
  const { forward, status } = props
  const host = useApp((s) => s.vault!.hosts.find((h) => h.id === forward.hostId))
  const ask = useApp((s) => s.ask)
  const state = status?.state ?? 'stopped'
  const active = state === 'running' || state === 'starting'

  const remove = async (): Promise<void> => {
    const ok = await ask({
      title: `Delete "${forward.label}"?`,
      message: active
        ? 'The tunnel is running and will be stopped.'
        : 'This port forward is removed on every device.',
      confirmLabel: 'Delete',
      danger: true
    })
    if (ok) await attempt(() => call('vault:deleteForward', forward.id))
  }

  // Only a listener on this device has an address worth pasting elsewhere.
  const copy =
    forward.kind === 'remote'
      ? undefined
      : () => void attempt(() => call('app:clipboardWrite', reachable(forward)), 'Address copied')

  const toggle = (): void =>
    void (active
      ? call('forward:stop', forward.id)
      : call('forward:start', forward.id).catch(() => {}))

  const duplicate = (): void =>
    void attempt(
      () =>
        call('vault:saveForward', {
          label: `${forward.label} copy`,
          hostId: forward.hostId,
          kind: forward.kind,
          bindAddress: forward.bindAddress,
          bindPort: forward.bindPort,
          destAddress: forward.destAddress,
          destPort: forward.destPort,
          // Two tunnels on one port cannot both come up by themselves.
          autoStart: false
        }),
      'Duplicated.'
    )

  const menu: MenuItems = [
    {
      label: state === 'starting' ? 'Cancel' : active ? 'Stop' : 'Start',
      icon: active ? <Square size={14} /> : <Play size={14} />,
      hint: '↵',
      onSelect: toggle
    },
    '-',
    { label: 'Edit', icon: <Pencil size={15} />, hint: 'E', onSelect: props.onEdit },
    { label: 'Duplicate', icon: <CopyPlus size={15} />, onSelect: duplicate },
    copy && { label: 'Copy address', icon: <Copy size={15} />, onSelect: copy },
    '-',
    { label: 'Delete', icon: <Trash2 size={15} />, danger: true, onSelect: () => void remove() }
  ]

  // The buttons inside the card answer for themselves.
  const onCard = (target: EventTarget): boolean => !(target as Element).closest('button')

  return (
    <div
      className={`tunnel ${state}`}
      tabIndex={0}
      title={active ? undefined : 'Double-click to start'}
      onDoubleClick={(e) => !active && onCard(e.target) && toggle()}
      onContextMenu={(e) => showMenu(e, menu)}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey) return
        if (e.key === 'Enter') toggle()
        if (e.key === 'e' || e.key === 'E') props.onEdit()
      }}
    >
      <div className="tunnel-head">
        <div className="tunnel-name truncate" title={forward.label}>
          {forward.label}
        </div>
        <span className="chip">{KIND_LABEL[forward.kind]}</span>
        {forward.autoStart && (
          <span className="chip accent" title="Starts when the vault is unlocked">
            Auto
          </span>
        )}
      </div>
      <Route
        kind={forward.kind}
        listen={endpoint(forward.bindAddress, forward.bindPort)}
        target={endpoint(forward.destAddress, forward.destPort)}
        host={host?.label ?? 'Deleted host'}
        onCopy={copy}
      />
      {state === 'error' && status?.error && <div className="tunnel-error">{status.error}</div>}
      <div className="tunnel-foot">
        <span className={`dot ${DOT[state]}`} />
        <span className="tunnel-state truncate">{stateText(status)}</span>
        <div className="tunnel-actions">
          {active ? (
            <button className="btn small" onClick={() => void call('forward:stop', forward.id)}>
              <Square size={12} /> {state === 'starting' ? 'Cancel' : 'Stop'}
            </button>
          ) : (
            <button
              className="btn small primary"
              onClick={() => void call('forward:start', forward.id).catch(() => {})}
            >
              <Play size={12} /> Start
            </button>
          )}
          <button
            className="icon-btn"
            title="Edit"
            aria-label={`Edit ${forward.label}`}
            onClick={props.onEdit}
          >
            <Pencil size={15} />
          </button>
          <button
            className="icon-btn danger"
            title="Delete"
            aria-label={`Delete ${forward.label}`}
            onClick={() => void remove()}
          >
            <Trash2 size={15} />
          </button>
          <MoreButton label={`More for ${forward.label}`} menu={() => menu} />
        </div>
      </div>
    </div>
  )
}

export function ForwardsPage(): ReactNode {
  const vault = useApp((s) => s.vault)!
  const statuses = useApp((s) => s.forwards)
  const [editing, setEditing] = useState<{
    forward: PortForward | null
    kind?: ForwardKind
  } | null>(null)
  const forwards = [...vault.forwards].sort((a, b) => a.label.localeCompare(b.label))
  const running = forwards.filter((f) => statuses[f.id]?.state === 'running').length
  const noHosts = vault.hosts.length === 0

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <div className="page-title">
            Port forwarding
            {forwards.length > 0 && (
              <span className={`chip count-chip ${running > 0 ? 'accent' : ''}`}>
                {running} of {forwards.length} running
              </span>
            )}
          </div>
          <div className="page-sub">Tunnels run on this device only while they are started.</div>
        </div>
        <div className="grow" />
        <button
          className="btn primary fab"
          disabled={noHosts}
          title={noHosts ? 'Add a host first' : undefined}
          onClick={() => setEditing({ forward: null })}
        >
          <Plus size={15} /> New forward
        </button>
      </div>
      <div
        className="page-body"
        onContextMenu={(e) =>
          showMenu(e, [
            {
              label: 'New forward',
              icon: <Plus size={15} />,
              disabled: noHosts,
              onSelect: () => setEditing({ forward: null })
            }
          ])
        }
      >
        {forwards.length === 0 ? (
          <div className="tunnel-empty">
            <div className="empty">
              <ArrowLeftRight size={34} />
              <h3>No port forwards yet</h3>
              <p>
                {noHosts
                  ? 'Add a host first: every tunnel runs through one.'
                  : 'Pick what you want a tunnel for.'}
              </p>
            </div>
            <div className="recipes">
              {RECIPES.map((recipe) => (
                <button
                  key={recipe.kind}
                  type="button"
                  className="recipe"
                  disabled={noHosts}
                  title={noHosts ? 'Add a host first' : undefined}
                  onClick={() => setEditing({ forward: null, kind: recipe.kind })}
                >
                  <span className="recipe-icon">{recipe.icon}</span>
                  <span className="recipe-kind">{KIND_LABEL[recipe.kind]}</span>
                  <span className="recipe-title">{recipe.title}</span>
                  <span className="recipe-text">{recipe.text}</span>
                  <span className="recipe-flow">{recipe.flow}</span>
                </button>
              ))}
            </div>
          </div>
        ) : (
          <div className="tunnel-grid">
            {forwards.map((forward) => (
              <Tunnel
                key={forward.id}
                forward={forward}
                status={statuses[forward.id]}
                onEdit={() => setEditing({ forward })}
              />
            ))}
          </div>
        )}
      </div>
      {editing && (
        <ForwardDialog
          forward={editing.forward}
          kind={editing.kind}
          onClose={() => setEditing(null)}
        />
      )}
    </div>
  )
}
