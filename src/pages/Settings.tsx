import { CircleArrowUp, Cloud, CloudOff, Lock, RefreshCw, TriangleAlert, X } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { importSshConfig, installUpdate, lockVault } from '../actions'
import { call, errorText, isCancelled } from '../api'
import { GoogleClientForm } from '../components/GoogleClient'
import { attempt, useApp } from '../store'
import { Field, Modal, SecretInput, timeAgo } from '../ui'

/** Where a person gets the newest installer. */
const RELEASES_PAGE = 'https://github.com/aliakbarazizi/soffy/releases/latest'

/** The Google client sign-in goes through, with a way to change or remove it. */
function ClientRow(): ReactNode {
  const sync = useApp((s) => s.sync)
  const ask = useApp((s) => s.ask)
  const [editing, setEditing] = useState(false)
  // Where the system signs in there is no client to show or change.
  if (!sync || sync.client === 'system') return null

  const remove = async (): Promise<void> => {
    const ok = await ask({
      title: 'Remove your Google client?',
      message: sync.signedIn
        ? 'This device is signed out of Google and stops syncing until you sign in again. The vault stays on this device.'
        : 'Soffy forgets this client ID. The vault stays on this device.',
      confirmLabel: 'Remove'
    })
    if (ok) await attempt(() => call('sync:clearClient'))
  }

  if (editing) {
    return (
      <div className="client-edit">
        <GoogleClientForm
          intro={
            <p className="muted">
              Enter the Google client ID and secret you want this device to use. Every device you sync has
              to use the same one.
              {sync.signedIn && ' Saving a different one signs this device out of Google first.'}
            </p>
          }
          onSaved={() => setEditing(false)}
          onCancel={() => setEditing(false)}
        />
      </div>
    )
  }

  return (
    <div className="client-row">
      <span className="muted">Google client</span>
      {/* The one of the build is nobody's to remove, only to replace. */}
      {sync.client === 'builtin' ? (
        <span className="muted">Built into Soffy</span>
      ) : (
        sync.clientId && (
          <span className="mono muted truncate selectable" title={sync.clientId}>
            {sync.clientId}
          </span>
        )
      )}
      <button type="button" className="link" onClick={() => setEditing(true)}>
        {sync.client === 'builtin' ? 'Use your own' : 'Change'}
      </button>
      {sync.client === 'custom' && (
        <button type="button" className="link" onClick={() => void remove()}>
          Remove
        </button>
      )}
    </div>
  )
}

function SyncCard(): ReactNode {
  const sync = useApp((s) => s.sync)
  const ask = useApp((s) => s.ask)
  const toast = useApp((s) => s.toast)
  const [busy, setBusy] = useState(false)
  const [signInError, setSignInError] = useState('')
  const [remotePassphrase, setRemotePassphrase] = useState('')

  if (!sync) return null
  // The system's own account sheet (a phone), not the browser.
  const onSheet = sync.client === 'system'

  const signIn = async (): Promise<void> => {
    setBusy(true)
    setSignInError('')
    try {
      await call('sync:signIn')
    } catch (err) {
      if (!isCancelled(err)) {
        // On a phone it can name what to register at Google: it stays, to be read and copied.
        if (onSheet) setSignInError(errorText(err))
        else toast('error', errorText(err))
      }
    }
    setBusy(false)
  }

  const signOut = async (): Promise<void> => {
    const ok = await ask({
      title: 'Sign out of Google?',
      message:
        'The vault stays on this device. It just stops syncing until you sign in again. Your other devices stay signed in.',
      confirmLabel: 'Sign out'
    })
    if (ok) await attempt(() => call('sync:signOut'))
  }

  const deleteRemote = async (): Promise<void> => {
    const ok = await ask({
      title: 'Delete the copy in Google Drive?',
      message:
        'The vault is removed from Google Drive and this device is signed out. The vault on this device stays. ' +
        'Sign out on your other devices first: one that is still signed in uploads its copy again.',
      confirmLabel: 'Delete and sign out',
      danger: true
    })
    if (ok) await attempt(() => call('sync:deleteRemote'), 'Removed from Google Drive.')
  }

  const syncNow = async (passphrase?: string): Promise<void> => {
    setBusy(true)
    const status = await attempt(() => call('sync:now', passphrase))
    setBusy(false)
    if (status?.state === 'idle') {
      setRemotePassphrase('')
      toast('success', 'Vault is in sync.')
    }
  }

  if (!sync.configured) {
    return (
      <div className="card">
        <h3>
          <CloudOff size={15} style={{ verticalAlign: -2 }} /> Sync between devices
        </h3>
        <GoogleClientForm
          intro={
            <p className="muted">
              Soffy can keep the vault in your own Google Drive, encrypted before it leaves this
              device. To sign in to Google it needs a client ID, which you create once, for free, in
              Google Cloud. Use the same one on every device.
            </p>
          }
        />
      </div>
    )
  }

  if (!sync.signedIn) {
    return (
      <div className="card">
        <h3>
          <Cloud size={15} style={{ verticalAlign: -2 }} /> Sync between devices
        </h3>
        <p className="muted">
          Keep the vault in your own Google Drive. It is encrypted on this device before upload, so
          Google only ever stores unreadable data, and Soffy can only see its own hidden folder.
        </p>
        <div className="card-actions">
          <button className="btn primary" disabled={busy} onClick={() => void signIn()}>
            {!busy
              ? 'Sign in with Google'
              : onSheet
                ? 'Waiting for Google…'
                : 'Waiting for the browser…'}
          </button>
          {/* The sheet covers the app and has a way out of its own. */}
          {busy && !onSheet && (
            <button className="btn" onClick={() => void call('sync:signOut')}>
              Cancel
            </button>
          )}
        </div>
        {signInError && (
          <div className="notice danger" style={{ marginTop: 12 }}>
            <TriangleAlert size={16} color="var(--danger)" />
            {/* A certificate fingerprint has no spaces to break at. */}
            <span className="selectable" style={{ minWidth: 0, overflowWrap: 'anywhere' }}>
              {signInError}
            </span>
          </div>
        )}
        <ClientRow />
      </div>
    )
  }

  const stateText =
    sync.state === 'syncing'
      ? 'Syncing…'
      : sync.state === 'error'
        ? 'Last sync failed'
        : sync.state === 'needs-passphrase'
          ? 'Waiting for a passphrase'
          : sync.lastSyncAt
            ? `In sync · ${timeAgo(sync.lastSyncAt)}`
            : 'Not synced yet'

  return (
    <div className="card">
      <h3>
        <Cloud size={15} style={{ verticalAlign: -2 }} /> Sync between devices
      </h3>
      <dl className="kv">
        <dt>Google account</dt>
        <dd className="selectable">{sync.account ?? 'Connected'}</dd>
        <dt>Status</dt>
        <dd>{stateText}</dd>
      </dl>

      {sync.state === 'error' && sync.error && (
        <div className="notice danger" style={{ marginTop: 12 }}>
          <TriangleAlert size={16} color="var(--danger)" />
          <span className="selectable">{sync.error}</span>
        </div>
      )}

      {sync.state === 'needs-passphrase' && (
        <form
          style={{ display: 'flex', flexDirection: 'column', gap: 10, marginTop: 12 }}
          onSubmit={(e) => {
            e.preventDefault()
            void syncNow(remotePassphrase)
          }}
        >
          <div className="notice warn">
            <TriangleAlert size={16} color="var(--warn)" />
            <span>
              The vault in Google Drive is protected by a different master passphrase. Enter it to
              combine both vaults. From then on, this device uses that passphrase too.
            </span>
          </div>
          {sync.error && <div className="error-text">{sync.error}</div>}
          <Field label="Passphrase of the vault in Google Drive">
            <SecretInput value={remotePassphrase} onChange={setRemotePassphrase} />
          </Field>
          <div>
            <button className="btn primary" disabled={!remotePassphrase || busy}>
              Combine vaults
            </button>
          </div>
        </form>
      )}

      <div className="card-actions">
        <button
          className="btn"
          disabled={busy || sync.state === 'syncing' || sync.state === 'needs-passphrase'}
          onClick={() => void syncNow()}
        >
          <RefreshCw size={14} /> Sync now
        </button>
        <button className="btn ghost" onClick={() => void signOut()}>
          Sign out
        </button>
        <button className="btn ghost" onClick={() => void deleteRemote()}>
          Delete the copy in Drive…
        </button>
      </div>
      <ClientRow />
    </div>
  )
}

function PassphraseDialog(props: { onClose(): void }): ReactNode {
  const signedIn = useApp((s) => s.sync?.signedIn ?? false)
  const [current, setCurrent] = useState('')
  const [next, setNext] = useState('')
  const [repeat, setRepeat] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const ready = current.length > 0 && next.length >= 8 && next === repeat && !busy

  const submit = async (): Promise<void> => {
    if (!ready) return
    setBusy(true)
    setError('')
    try {
      await call('vault:changePassphrase', current, next)
      useApp.getState().toast('success', 'Master passphrase changed.')
      props.onClose()
    } catch (err) {
      setError(errorText(err))
      setBusy(false)
    }
  }

  return (
    <Modal
      title="Change master passphrase"
      onClose={props.onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!ready}>
            {busy ? 'Changing…' : 'Change passphrase'}
          </button>
        </>
      }
    >
      <Field label="Current passphrase">
        <SecretInput value={current} onChange={setCurrent} autoFocus />
      </Field>
      <Field label="New passphrase" hint="At least 8 characters. A few random words work well.">
        <SecretInput value={next} onChange={setNext} />
      </Field>
      <Field label="New passphrase again">
        <SecretInput value={repeat} onChange={setRepeat} />
        {repeat && repeat !== next && (
          <span className="error-text">The two passphrases are different.</span>
        )}
      </Field>
      {signedIn && (
        <p className="field-hint">
          Your other devices will ask for the new passphrase the next time they sync.
        </p>
      )}
      {error && <div className="error-text">{error}</div>}
    </Modal>
  )
}

export function SettingsPage(): ReactNode {
  const vault = useApp((s) => s.vault)!
  const info = useApp((s) => s.info)
  const ask = useApp((s) => s.ask)
  const updateProgress = useApp((s) => s.updateProgress)
  const [changing, setChanging] = useState(false)
  const knownHosts = [...vault.knownHosts].sort((a, b) => a.id.localeCompare(b.id))

  const forget = async (id: string): Promise<void> => {
    const ok = await ask({
      title: `Forget the key of ${id}?`,
      message: 'Soffy will ask you to check the fingerprint again on the next connection.',
      confirmLabel: 'Forget'
    })
    if (ok) await attempt(() => call('vault:deleteKnownHost', id))
  }

  return (
    <div className="page">
      <div className="page-head">
        <div className="page-title">Settings</div>
        <div className="grow" />
        {/* The sidebar has Lock on a computer; a phone's dock has no room for it. */}
        <button className="btn narrow-only" onClick={() => void lockVault()}>
          <Lock size={15} /> Lock
        </button>
      </div>
      <div className="page-body">
        <div className="settings">
          {/* First, where a phone shows it without scrolling: it has no sidebar to say so. */}
          {info?.newerVersion && (
            <div className="card">
              <h3>
                <CircleArrowUp size={15} style={{ verticalAlign: -2 }} /> Soffy {info.newerVersion}{' '}
                is out
              </h3>
              <p className="muted">
                You have {info.version}. Soffy downloads the new version and opens its installer;
                nothing is installed without you.
              </p>
              <div className="card-actions">
                <button
                  className="btn primary"
                  disabled={updateProgress !== null}
                  onClick={() => void installUpdate()}
                >
                  {updateProgress
                    ? `Downloading… ${Math.floor((updateProgress.received / updateProgress.total) * 100)}%`
                    : 'Download & install'}
                </button>
                <button
                  className="btn"
                  onClick={() => void attempt(() => call('app:openExternal', RELEASES_PAGE))}
                >
                  Release notes
                </button>
              </div>
            </div>
          )}
          <SyncCard />

          <div className="card">
            <h3>Master passphrase</h3>
            <p className="muted">
              One passphrase encrypts the whole vault. It is never stored or uploaded, and it cannot
              be reset.
            </p>
            <div className="card-actions">
              <button className="btn" onClick={() => setChanging(true)}>
                Change passphrase…
              </button>
              <button className="btn" onClick={() => void lockVault()}>
                <Lock size={14} /> Lock now
              </button>
            </div>
          </div>

          <div className="card desktop-only">
            <h3>Import</h3>
            <p className="muted">Bring in the hosts you already have in ~/.ssh/config on this device.</p>
            <div className="card-actions">
              <button className="btn" onClick={() => void importSshConfig()}>
                Import from ~/.ssh/config…
              </button>
            </div>
          </div>

          <div className="card">
            <h3>Known servers</h3>
            <p className="muted">
              Server keys you have accepted. Soffy warns you if one of them ever changes.
            </p>
            {knownHosts.length === 0 ? (
              <p className="field-hint" style={{ marginTop: 10 }}>
                None yet.
              </p>
            ) : (
              <div className="list" style={{ marginTop: 12 }}>
                {knownHosts.map((known) => (
                  <div className="row" key={known.id} style={{ minHeight: 44 }}>
                    <div className="grow">
                      <div className="row-title truncate">{known.id}</div>
                      <div className="row-sub mono truncate selectable">
                        {known.keyType} · {known.fingerprint}
                      </div>
                    </div>
                    <button
                      className="icon-btn"
                      title="Forget"
                      aria-label={`Forget ${known.id}`}
                      onClick={() => void forget(known.id)}
                    >
                      <X size={15} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>

          <p className="field-hint" style={{ marginTop: 16 }}>
            Soffy {info?.version}
          </p>
        </div>
      </div>
      {changing && <PassphraseDialog onClose={() => setChanging(false)} />}
    </div>
  )
}
