import { CloudDownload, Plus, TriangleAlert } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { ApiError, call, errorText, isCancelled } from '../api'
import { GoogleClientForm } from '../components/GoogleClient'
import { WindowControls } from '../components/WindowControls'
import { useApp } from '../store'
import { Field, SecretInput } from '../ui'

const MIN_LENGTH = 8

function Brand(): ReactNode {
  return (
    <div className="brand">
      {/* The app icon's drawing (build/icon.svg): an S, as a cable between two machines. */}
      <svg className="brand-mark" viewBox="232 232 560 560" aria-hidden="true">
        <defs>
          <linearGradient id="brand-cable" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0" stopColor="#7be6c0" />
            <stop offset="1" stopColor="#4aa8e8" />
          </linearGradient>
        </defs>
        <path
          d="M676 352C648 300 590 272 512 272C410 272 340 326 340 398C340 474 410 512 512 512C614 512 684 550 684 626C684 698 614 752 512 752C434 752 376 724 348 672"
          fill="none"
          stroke="url(#brand-cable)"
          strokeWidth="78"
          strokeLinecap="round"
        />
        <circle cx="676" cy="352" r="58" fill="#10151b" stroke="#7be6c0" strokeWidth="30" />
        <circle cx="348" cy="672" r="58" fill="#10151b" stroke="#4aa8e8" strokeWidth="30" />
      </svg>
      <div className="brand-name">Soffy</div>
    </div>
  )
}

function strengthOf(passphrase: string): { width: string; color: string; label: string } {
  const length = passphrase.length
  const words = passphrase.trim().split(/\s+/).filter(Boolean).length
  if (length === 0) return { width: '0%', color: 'var(--border)', label: '' }
  if (length < MIN_LENGTH) {
    return { width: '15%', color: 'var(--danger)', label: `At least ${MIN_LENGTH} characters` }
  }
  if (length >= 20 || words >= 4) return { width: '100%', color: 'var(--accent)', label: 'Strong' }
  if (length >= 13) return { width: '65%', color: 'var(--warn)', label: 'Fair — longer is better' }
  return { width: '35%', color: 'var(--danger)', label: 'Weak — use a few random words' }
}

function RememberOption(props: { value: boolean; onChange(value: boolean): void }): ReactNode {
  const canRemember = useApp((s) => s.canRemember)
  const android = useApp((s) => s.info?.platform === 'android')
  if (!canRemember) return null
  return (
    <label className="check">
      <input
        type="checkbox"
        checked={props.value}
        onChange={(e) => props.onChange(e.target.checked)}
      />
      <span>
        Stay unlocked on this device
        <div className="field-hint">
          {android
            ? 'The key is kept sealed by this phone, and opens only while the phone is unlocked, until you lock Soffy.'
            : 'The key is kept in this device\'s keychain until you lock Soffy.'}
        </div>
      </span>
    </label>
  )
}

function Create(props: { onBack(): void }): ReactNode {
  const [passphrase, setPassphrase] = useState('')
  const [repeat, setRepeat] = useState('')
  const [remember, setRemember] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const strength = strengthOf(passphrase)
  const ready = passphrase.length >= MIN_LENGTH && passphrase === repeat && !busy

  const submit = async (): Promise<void> => {
    if (!ready) return
    setBusy(true)
    setError('')
    try {
      await call('vault:create', passphrase, remember)
    } catch (err) {
      setError(errorText(err))
      setBusy(false)
    }
  }

  return (
    <form
      className="gate-card"
      onSubmit={(e) => {
        e.preventDefault()
        void submit()
      }}
    >
      <Brand />
      <h1>Choose a master passphrase</h1>
      <p className="muted">
        It encrypts everything Soffy stores: hosts, passwords and keys. You will type the same
        passphrase on every device.
      </p>
      <Field label="Master passphrase">
        <SecretInput value={passphrase} onChange={setPassphrase} autoFocus />
        <div className="strength">
          <div style={{ width: strength.width, background: strength.color }} />
        </div>
        <span className="field-hint">{strength.label || '\u00a0'}</span>
      </Field>
      <Field label="Type it again">
        <SecretInput value={repeat} onChange={setRepeat} />
        {repeat && repeat !== passphrase && (
          <span className="error-text">The two passphrases are different.</span>
        )}
      </Field>
      <div className="notice warn">
        <TriangleAlert size={16} color="var(--warn)" />
        <span>There is no reset. If you forget this passphrase the vault cannot be opened.</span>
      </div>
      <RememberOption value={remember} onChange={setRemember} />
      {error && <div className="error-text">{error}</div>}
      <button className="btn primary wide" disabled={!ready}>
        {busy ? 'Creating…' : 'Create vault'}
      </button>
      <button type="button" className="link" onClick={props.onBack}>
        Back
      </button>
    </form>
  )
}

function Restore(props: { onBack(): void }): ReactNode {
  const sync = useApp((s) => s.sync)
  const [passphrase, setPassphrase] = useState('')
  const [remember, setRemember] = useState(false)
  const [busy, setBusy] = useState<'signin' | 'restore' | null>(null)
  const [error, setError] = useState('')
  // The other device may use a client of the person's own, not the build's.
  const [ownClient, setOwnClient] = useState(false)

  const signIn = async (): Promise<void> => {
    setBusy('signin')
    setError('')
    try {
      await call('sync:signIn')
    } catch (err) {
      if (!isCancelled(err)) setError(errorText(err))
    }
    setBusy(null)
  }

  const restore = async (): Promise<void> => {
    if (!passphrase) return
    setBusy('restore')
    setError('')
    try {
      await call('sync:restore', passphrase, remember)
    } catch (err) {
      setError(
        err instanceof ApiError && err.code === 'WRONG_PASSPHRASE'
          ? 'That passphrase does not open the vault in this Google account.'
          : errorText(err)
      )
      setBusy(null)
    }
  }

  return (
    <form
      className="gate-card"
      onSubmit={(e) => {
        e.preventDefault()
        void restore()
      }}
    >
      <Brand />
      <h1>Get your vault from Google Drive</h1>
      {!sync?.configured ? (
        <GoogleClientForm
          saveLabel="Continue"
          intro={
            <p className="muted">
              This copy of Soffy has no Google client ID yet. Enter the one you use on your other
              device.
            </p>
          }
        />
      ) : ownClient ? (
        <GoogleClientForm
          saveLabel="Continue"
          intro={
            <p className="muted">
              Enter the Google client ID and secret you use on your other device.
            </p>
          }
          onSaved={() => setOwnClient(false)}
          onCancel={() => setOwnClient(false)}
        />
      ) : !sync.signedIn ? (
        <>
          <p className="muted">
            Sign in with the Google account you use on your other device. Soffy can only see its own
            hidden folder in Drive, nothing else.
          </p>
          <button
            type="button"
            className="btn primary wide"
            disabled={busy !== null}
            onClick={() => void signIn()}
          >
            {busy !== 'signin'
              ? 'Sign in with Google'
              : sync.client === 'system'
                ? 'Waiting for Google…'
                : 'Waiting for the browser…'}
          </button>
          {/* The system's account sheet (a phone) covers the app and has a way out of its own. */}
          {busy === 'signin' && sync.client !== 'system' && (
            <button type="button" className="link" onClick={() => void call('sync:signOut')}>
              Cancel sign-in
            </button>
          )}
          {busy === null && sync.client === 'custom' && (
            <button type="button" className="link" onClick={() => void call('sync:clearClient')}>
              Use a different Google client
            </button>
          )}
          {busy === null && sync.client === 'builtin' && (
            <button type="button" className="link" onClick={() => setOwnClient(true)}>
              Use your own Google client
            </button>
          )}
        </>
      ) : (
        <>
          <p className="muted">
            Signed in{sync.account ? ` as ${sync.account}` : ''}. Enter the master passphrase you
            chose on your other device.
          </p>
          <Field label="Master passphrase">
            <SecretInput value={passphrase} onChange={setPassphrase} autoFocus />
          </Field>
          <RememberOption value={remember} onChange={setRemember} />
          <button className="btn primary wide" disabled={!passphrase || busy !== null}>
            {busy === 'restore' ? 'Downloading…' : 'Open vault'}
          </button>
          <button type="button" className="link" onClick={() => void call('sync:signOut')}>
            Use a different Google account
          </button>
        </>
      )}
      {/* On a phone it can name what to register at Google: to be copied, fingerprint and all. */}
      {error && (
        <div className="error-text selectable" style={{ overflowWrap: 'anywhere' }}>
          {error}
        </div>
      )}
      <button type="button" className="link" onClick={props.onBack}>
        Back
      </button>
    </form>
  )
}

function Welcome(): ReactNode {
  const [mode, setMode] = useState<'choose' | 'create' | 'restore'>('choose')
  if (mode === 'create') return <Create onBack={() => setMode('choose')} />
  if (mode === 'restore') return <Restore onBack={() => setMode('choose')} />
  return (
    <div className="gate-card">
      <Brand />
      {/* Drawn on a phone only, where the screen is taller than the words need. */}
      <div className="gate-art" aria-hidden="true">
        <div className="gate-term">
          <div className="gate-term-bar">
            <i />
            <i />
            <i />
          </div>
          <div>
            <b>$</b> ssh deploy@web-1
          </div>
          <div className="muted">Last login: Tue 09:14 from 10.0.0.5</div>
          <div>
            <b>web-1 ~ $</b> tail -f app.log
          </div>
          <div className="muted">GET /health 200 in 3 ms</div>
          <div>
            <b>web-1 ~ $</b> <u />
          </div>
        </div>
      </div>
      <h1>Your servers, on every device</h1>
      <p className="muted">
        Terminal, file transfer and port forwarding, with hosts and keys kept in one encrypted
        vault.
      </p>
      <button className="choice" onClick={() => setMode('create')}>
        <Plus size={20} />
        <span>
          <div className="choice-title">Start a new vault</div>
          <div className="muted">First time using Soffy</div>
        </span>
      </button>
      <button className="choice" onClick={() => setMode('restore')}>
        <CloudDownload size={20} />
        <span>
          <div className="choice-title">I already use Soffy on another device</div>
          <div className="muted">Get the vault from Google Drive</div>
        </span>
      </button>
    </div>
  )
}

function Unlock(): ReactNode {
  const sync = useApp((s) => s.sync)
  const [passphrase, setPassphrase] = useState('')
  const [remember, setRemember] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')

  const submit = async (): Promise<void> => {
    if (!passphrase || busy) return
    setBusy(true)
    setError('')
    try {
      await call('vault:unlock', passphrase, remember)
    } catch (err) {
      setError(errorText(err))
      setBusy(false)
    }
  }

  return (
    <form
      className="gate-card"
      onSubmit={(e) => {
        e.preventDefault()
        void submit()
      }}
    >
      <Brand />
      <h1>Unlock your vault</h1>
      <Field label="Master passphrase">
        <SecretInput value={passphrase} onChange={setPassphrase} autoFocus />
      </Field>
      {error && <div className="error-text">{error}</div>}
      <RememberOption value={remember} onChange={setRemember} />
      <button className="btn primary wide" disabled={!passphrase || busy}>
        {busy ? 'Unlocking…' : 'Unlock'}
      </button>
      {sync?.signedIn && (
        <button type="button" className="link" onClick={() => void call('sync:signOut')}>
          Sign out of Google{sync.account ? ` (${sync.account})` : ''}
        </button>
      )}
    </form>
  )
}

export function Gate(): ReactNode {
  const phase = useApp((s) => s.phase)
  return (
    <div className="gate">
      <div className="gate-drag" data-tauri-drag-region>
        <WindowControls />
      </div>
      {phase === 'locked' ? <Unlock /> : <Welcome />}
    </div>
  )
}
