import { ShieldAlert, ShieldCheck } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import type { PromptRequest } from '@shared/types'
import { useApp } from '../store'
import { Field, Modal, SecretInput } from '../ui'

type InputPrompt = Extract<PromptRequest, { kind: 'input' }>
type HostKeyPrompt = Extract<PromptRequest, { kind: 'hostkey' }>

function InputDialog({ prompt }: { prompt: InputPrompt }): ReactNode {
  const answer = useApp((s) => s.answerPrompt)
  const [values, setValues] = useState(() => prompt.fields.map(() => ''))
  const set = (index: number, value: string): void =>
    setValues(values.map((v, i) => (i === index ? value : v)))

  return (
    <Modal
      title={prompt.title}
      onClose={() => answer(prompt.requestId, null)}
      onSubmit={() => answer(prompt.requestId, values)}
      footer={
        <>
          <button type="button" className="btn" onClick={() => answer(prompt.requestId, null)}>
            Cancel
          </button>
          <button type="submit" className="btn primary">
            Continue
          </button>
        </>
      }
    >
      <p className="muted">{prompt.message}</p>
      {prompt.fromServer && (
        <>
          {prompt.fromServer.text && (
            <blockquote className="server-words selectable">{prompt.fromServer.text}</blockquote>
          )}
          <p className="field-hint">
            These questions come from the server, and the answers go to it. Soffy never asks for
            your master passphrase here.
          </p>
        </>
      )}
      {prompt.fields.map((field, index) => (
        <Field key={index} label={field.label}>
          {field.secret ? (
            <SecretInput value={values[index]} onChange={(v) => set(index, v)} autoFocus={index === 0} />
          ) : (
            <input
              className="input"
              value={values[index]}
              autoFocus={index === 0}
              spellCheck={false}
              onChange={(e) => set(index, e.target.value)}
            />
          )}
        </Field>
      ))}
    </Modal>
  )
}

function HostKeyDialog({ prompt }: { prompt: HostKeyPrompt }): ReactNode {
  const answer = useApp((s) => s.answerPrompt)
  const changed = prompt.previousFingerprint !== null
  const target = `${prompt.host}:${prompt.port}`
  const decline = (): void => answer(prompt.requestId, null)
  const accept = (): void => answer(prompt.requestId, [])

  return (
    <Modal
      wide
      title={
        changed ? (
          <>
            <ShieldAlert size={18} color="var(--danger)" /> The key of {prompt.host} has changed
          </>
        ) : (
          <>
            <ShieldCheck size={18} color="var(--accent)" /> First connection to {prompt.host}
          </>
        )
      }
      onClose={decline}
      footer={
        changed ? (
          <>
            <button type="button" className="btn danger" onClick={accept}>
              Replace saved key and connect
            </button>
            <button type="button" className="btn primary" autoFocus onClick={decline}>
              Do not connect
            </button>
          </>
        ) : (
          <>
            <button type="button" className="btn" onClick={decline}>
              Cancel
            </button>
            <button type="button" className="btn primary" autoFocus onClick={accept}>
              Trust and connect
            </button>
          </>
        )
      }
    >
      {changed ? (
        <div className="notice danger">
          <ShieldAlert size={16} color="var(--danger)" />
          <span>
            {target} is presenting a different key than the one saved in your vault. That is
            expected after a server was reinstalled. It also happens when someone is intercepting
            the connection.
          </span>
        </div>
      ) : (
        <p className="muted">
          Soffy has not seen {target} before. If you can, compare this fingerprint with the one
          shown on the server itself.
        </p>
      )}
      {changed && (
        <Field label="Saved fingerprint">
          <div className="fingerprint">{prompt.previousFingerprint}</div>
        </Field>
      )}
      <Field label={changed ? 'Fingerprint presented now' : `Fingerprint (${prompt.keyType})`}>
        <div className="fingerprint">{prompt.fingerprint}</div>
      </Field>
    </Modal>
  )
}

/** Shows questions the core raises while connecting, one at a time. */
export function Prompts(): ReactNode {
  const prompt = useApp((s) => s.prompts[0])
  if (!prompt) return null
  return prompt.kind === 'input' ? (
    <InputDialog key={prompt.requestId} prompt={prompt} />
  ) : (
    <HostKeyDialog key={prompt.requestId} prompt={prompt} />
  )
}
