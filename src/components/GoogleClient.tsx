import { ExternalLink } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { call, errorText } from '../api'
import { Field, SecretInput } from '../ui'

const GUIDE = 'https://github.com/aliakbarazizi/soffy#turning-on-google-drive-sync'

/**
 * Lets the person using Soffy enter their own Google client ID and secret:
 * the only way to sign in on a computer whose build carries none, and a choice
 * where it carries one. A phone never shows it: there the system signs in, and
 * there is none to enter.
 *
 * Not a <form>: it is also shown inside the first-launch form.
 */
export function GoogleClientForm(props: {
  /** Shown before the fields, to say why they are there. */
  intro?: ReactNode
  saveLabel?: string
  onSaved?(): void
  onCancel?(): void
}): ReactNode {
  const [clientId, setClientId] = useState('')
  const [clientSecret, setClientSecret] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const ready = clientId.trim().length > 0 && clientSecret.trim().length > 0 && !busy

  const save = async (): Promise<void> => {
    if (!ready) return
    setBusy(true)
    setError('')
    try {
      await call('sync:setClient', clientId, clientSecret)
      props.onSaved?.()
    } catch (err) {
      setError(errorText(err))
    }
    setBusy(false)
  }

  return (
    <div
      className="client-form"
      onKeyDown={(e) => {
        if (e.key !== 'Enter') return
        e.preventDefault() // keep an enclosing form from submitting
        void save()
      }}
    >
      {props.intro}
      <Field label="Client ID" hint="Ends in .apps.googleusercontent.com">
        <input
          className="input mono"
          value={clientId}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setClientId(e.target.value)}
        />
      </Field>
      <Field label="Client secret">
        <SecretInput value={clientSecret} onChange={setClientSecret} />
      </Field>
      {error && <div className="error-text">{error}</div>}
      <div className="client-form-actions">
        <button type="button" className="btn primary" disabled={!ready} onClick={() => void save()}>
          {busy ? 'Saving…' : (props.saveLabel ?? 'Save')}
        </button>
        {props.onCancel && (
          <button type="button" className="btn" onClick={props.onCancel}>
            Cancel
          </button>
        )}
        <button type="button" className="link" onClick={() => void call('app:openExternal', GUIDE)}>
          <ExternalLink size={13} style={{ verticalAlign: -2 }} /> How to get these
        </button>
      </div>
    </div>
  )
}
