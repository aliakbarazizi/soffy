import { Copy, FileDown, KeyRound, Pencil, Plus, Trash2, Upload } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import type { KeyAlgorithm, KeyView } from '@shared/types'
import { copyText } from '../actions'
import { call, errorText } from '../api'
import { MoreButton, showMenu, type MenuItems } from '../components/ContextMenu'
import { usePhone } from '../phone'
import { attempt, succeeds, useApp } from '../store'
import { Field, Modal, SecretInput, Segmented } from '../ui'

function GenerateDialog(props: { onClose(): void }): ReactNode {
  const [label, setLabel] = useState('')
  const [algorithm, setAlgorithm] = useState<KeyAlgorithm>('ed25519')
  const [busy, setBusy] = useState(false)

  const submit = async (): Promise<void> => {
    setBusy(true)
    const key = await attempt(() => call('vault:generateKey', { label, algorithm }), 'Key created.')
    setBusy(false)
    if (key) props.onClose()
  }

  return (
    <Modal
      title="Generate a key"
      onClose={props.onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={busy}>
            {busy ? 'Generating…' : 'Generate'}
          </button>
        </>
      }
    >
      <Field label="Name">
        <input
          className="input"
          value={label}
          placeholder="e.g. Work servers"
          autoFocus
          onChange={(e) => setLabel(e.target.value)}
        />
      </Field>
      <div className="field">
        <span className="field-label">Type</span>
        <Segmented<KeyAlgorithm>
          value={algorithm}
          onChange={setAlgorithm}
          options={[
            { value: 'ed25519', label: 'Ed25519' },
            { value: 'rsa', label: 'RSA 4096' },
            { value: 'ecdsa', label: 'ECDSA P-256' }
          ]}
        />
        <span className="field-hint">
          {algorithm === 'ed25519'
            ? 'Recommended. Small, fast, accepted by any current server.'
            : algorithm === 'rsa'
              ? 'For old servers that do not accept Ed25519.'
              : 'Use only if a server specifically requires it.'}
        </span>
      </div>
      <p className="field-hint">
        The private key is stored only inside the encrypted vault, so it needs no passphrase of its
        own.
      </p>
    </Modal>
  )
}

function ImportDialog(props: { onClose(): void }): ReactNode {
  const [label, setLabel] = useState('')
  const [privateKey, setPrivateKey] = useState('')
  const [passphrase, setPassphrase] = useState('')
  const [error, setError] = useState('')

  const pick = async (): Promise<void> => {
    const file = await attempt(() => call('vault:pickKeyFile'))
    if (!file) return
    setPrivateKey(file.content)
    if (!label) setLabel(file.name)
  }

  const submit = async (): Promise<void> => {
    setError('')
    try {
      await call('vault:importKey', { label, privateKey, passphrase: passphrase || undefined })
      useApp.getState().toast('success', 'Key added.')
      props.onClose()
    } catch (err) {
      setError(errorText(err))
    }
  }

  return (
    <Modal
      wide
      title="Import a private key"
      onClose={props.onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!privateKey.trim()}>
            Import
          </button>
        </>
      }
    >
      <Field label="Name">
        <input className="input" value={label} autoFocus onChange={(e) => setLabel(e.target.value)} />
      </Field>
      <Field label="Private key">
        <textarea
          className="textarea mono"
          style={{ minHeight: 130 }}
          value={privateKey}
          placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
          spellCheck={false}
          onChange={(e) => setPrivateKey(e.target.value)}
        />
      </Field>
      <div className="desktop-only">
        <button type="button" className="btn small" onClick={() => void pick()}>
          <Upload size={13} /> Choose a key file…
        </button>
      </div>
      <Field label="Key passphrase" hint="Only if the key file is protected by one.">
        <SecretInput value={passphrase} onChange={setPassphrase} />
      </Field>
      {error && <div className="error-text">{error}</div>}
    </Modal>
  )
}

function RenameDialog(props: { keyView: KeyView; onClose(): void }): ReactNode {
  const [label, setLabel] = useState(props.keyView.label)
  const submit = async (): Promise<void> => {
    if (await attempt(() => call('vault:renameKey', props.keyView.id, label))) props.onClose()
  }
  return (
    <Modal
      title="Rename key"
      onClose={props.onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!label.trim()}>
            Save
          </button>
        </>
      }
    >
      <Field label="Name">
        <input className="input" value={label} autoFocus onChange={(e) => setLabel(e.target.value)} />
      </Field>
    </Modal>
  )
}

function InstallDialog(props: { keyView: KeyView; onClose(): void }): ReactNode {
  const hosts = useApp((s) => s.vault!.hosts)
  const [hostId, setHostId] = useState(hosts[0]?.id ?? '')
  const [busy, setBusy] = useState(false)

  const submit = async (): Promise<void> => {
    const host = hosts.find((h) => h.id === hostId)
    if (!host) return
    setBusy(true)
    const done = await succeeds(
      () => call('keys:deploy', props.keyView.id, hostId),
      `Key installed on ${host.label}. You can now switch that host to sign in with it.`
    )
    setBusy(false)
    if (done) props.onClose()
  }

  return (
    <Modal
      title={`Install "${props.keyView.label}" on a server`}
      onClose={props.onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!hostId || busy}>
            {busy ? 'Installing…' : 'Install'}
          </button>
        </>
      }
    >
      <p className="muted">
        Soffy signs in to the host the way it is set up now and adds the public key to
        ~/.ssh/authorized_keys for that user.
      </p>
      <Field label="Host">
        <select className="select" value={hostId} onChange={(e) => setHostId(e.target.value)}>
          {hosts.length === 0 && <option value="">No hosts yet</option>}
          {hosts.map((h) => (
            <option key={h.id} value={h.id}>
              {h.label} ({h.username || '?'}@{h.address})
            </option>
          ))}
        </select>
      </Field>
    </Modal>
  )
}

type Dialog =
  | { kind: 'generate' }
  | { kind: 'import' }
  | { kind: 'rename'; key: KeyView }
  | { kind: 'install'; key: KeyView }

export function KeysPage(): ReactNode {
  const vault = useApp((s) => s.vault)!
  const ask = useApp((s) => s.ask)
  const [dialog, setDialog] = useState<Dialog | null>(null)
  const phone = usePhone()
  const close = (): void => setDialog(null)
  const keys = [...vault.keys].sort((a, b) => a.label.localeCompare(b.label))

  const exportPrivate = async (key: KeyView): Promise<void> => {
    const ok = await ask({
      title: `Copy the private key "${key.label}"?`,
      message:
        'Anyone who gets this text can sign in to every server that accepts the key.\n' +
        'It goes to the clipboard unencrypted; clear it when you are done.',
      confirmLabel: 'Copy private key',
      danger: true
    })
    if (!ok) return
    const privateKey = await attempt(() => call('vault:revealPrivateKey', key.id))
    if (privateKey) await copyText(privateKey, 'Private key copied.')
  }

  const remove = async (key: KeyView): Promise<void> => {
    const users = vault.hosts.filter((h) => h.keyId === key.id).length
    const ok = await ask({
      title: `Delete the key "${key.label}"?`,
      message:
        'It is removed from the vault on every device and cannot be recovered.' +
        (users ? `\n${users} host${users > 1 ? 's' : ''} sign in with it and will stop working.` : ''),
      confirmLabel: 'Delete key',
      danger: true
    })
    if (ok) await attempt(() => call('vault:deleteKey', key.id))
  }

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <div className="page-title">Keys</div>
          <div className="page-sub">Private keys live only in the encrypted vault.</div>
        </div>
        <div className="grow" />
        <button className="btn" onClick={() => setDialog({ kind: 'import' })}>
          <Upload size={14} /> Import
        </button>
        <button className="btn primary fab" onClick={() => setDialog({ kind: 'generate' })}>
          <Plus size={15} /> Generate key
        </button>
      </div>

      <div className="page-body">
        {keys.length === 0 ? (
          <div className="empty">
            <KeyRound size={34} />
            <h3>No keys yet</h3>
            <p>Generate a key here, or import one you already use. It then follows you to every device.</p>
          </div>
        ) : (
          <div className="list">
            {keys.map((key) => {
              const menu: MenuItems = [
                {
                  label: 'Copy public key',
                  icon: <Copy size={15} />,
                  onSelect: () => void copyText(key.publicKey, 'Public key copied.')
                },
                {
                  label: 'Install on server…',
                  icon: <Upload size={15} />,
                  onSelect: () => setDialog({ kind: 'install', key })
                },
                '-',
                {
                  label: 'Rename',
                  icon: <Pencil size={15} />,
                  onSelect: () => setDialog({ kind: 'rename', key })
                },
                {
                  label: 'Copy private key',
                  icon: <FileDown size={15} />,
                  onSelect: () => void exportPrivate(key)
                },
                '-',
                {
                  label: 'Delete',
                  icon: <Trash2 size={15} />,
                  danger: true,
                  onSelect: () => void remove(key)
                }
              ]
              return (
                <div
                  className="row"
                  key={key.id}
                  // A key has no one thing a tap would do: on a phone it opens the menu.
                  onClick={(e) => phone && showMenu(e, menu)}
                  onContextMenu={(e) => showMenu(e, menu)}
                >
                  <div className="host-icon">
                    <KeyRound size={16} />
                  </div>
                  <div className="grow">
                    <div className="row-title truncate">
                      {key.label}{' '}
                      {key.hasPassphrase && <span className="chip">passphrase saved</span>}
                    </div>
                    <div className="row-sub mono truncate selectable">
                      {key.keyType} · {key.fingerprint}
                    </div>
                  </div>
                  <div className="row-actions" onClick={(e) => e.stopPropagation()}>
                    <button
                      className="btn small"
                      onClick={() => void copyText(key.publicKey, 'Public key copied.')}
                    >
                      <Copy size={13} /> Public key
                    </button>
                    <button
                      className="btn small"
                      title="Add this key to a server's authorized_keys"
                      onClick={() => setDialog({ kind: 'install', key })}
                    >
                      Install on server…
                    </button>
                    <button
                      className="icon-btn"
                      title="Rename"
                      aria-label={`Rename ${key.label}`}
                      onClick={() => setDialog({ kind: 'rename', key })}
                    >
                      <Pencil size={15} />
                    </button>
                    <button
                      className="icon-btn"
                      title="Copy private key"
                      aria-label={`Copy private key ${key.label}`}
                      onClick={() => void exportPrivate(key)}
                    >
                      <FileDown size={15} />
                    </button>
                    <button
                      className="icon-btn danger"
                      title="Delete"
                      aria-label={`Delete ${key.label}`}
                      onClick={() => void remove(key)}
                    >
                      <Trash2 size={15} />
                    </button>
                  </div>
                  <MoreButton label={`More for ${key.label}`} menu={() => menu} />
                </div>
              )
            })}
          </div>
        )}
      </div>

      {dialog?.kind === 'generate' && <GenerateDialog onClose={close} />}
      {dialog?.kind === 'import' && <ImportDialog onClose={close} />}
      {dialog?.kind === 'rename' && <RenameDialog keyView={dialog.key} onClose={close} />}
      {dialog?.kind === 'install' && <InstallDialog keyView={dialog.key} onClose={close} />}
    </div>
  )
}
