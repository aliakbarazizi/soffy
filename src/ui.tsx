import { CircleAlert, CircleCheck, Eye, EyeOff, Info, X } from 'lucide-react'
import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { useBack } from './phone'
import { useApp } from './store'

export function Field(props: {
  label: string
  hint?: ReactNode
  className?: string
  children: ReactNode
}): ReactNode {
  return (
    <label className={`field ${props.className ?? ''}`}>
      <span className="field-label">{props.label}</span>
      {props.children}
      {props.hint && <span className="field-hint">{props.hint}</span>}
    </label>
  )
}

export function SecretInput(props: {
  value: string
  onChange(value: string): void
  placeholder?: string
  autoFocus?: boolean
  ariaLabel?: string
}): ReactNode {
  const [shown, setShown] = useState(false)
  return (
    <div className="input-group">
      <input
        className="input"
        type={shown ? 'text' : 'password'}
        value={props.value}
        placeholder={props.placeholder}
        autoFocus={props.autoFocus}
        aria-label={props.ariaLabel}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => props.onChange(e.target.value)}
      />
      <button
        type="button"
        className="icon-btn"
        style={{ height: 32, width: 32 }}
        title={shown ? 'Hide' : 'Show'}
        aria-label={shown ? 'Hide' : 'Show'}
        onClick={() => setShown(!shown)}
      >
        {shown ? <EyeOff size={15} /> : <Eye size={15} />}
      </button>
    </div>
  )
}

export function Segmented<T extends string>(props: {
  value: T
  options: { value: NoInfer<T>; label: string }[]
  onChange(value: T): void
}): ReactNode {
  return (
    <div className="segmented" role="radiogroup">
      {props.options.map((option) => (
        <button
          key={option.value}
          type="button"
          role="radio"
          aria-checked={props.value === option.value}
          className={props.value === option.value ? 'on' : ''}
          onClick={() => props.onChange(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  )
}

/** A dialog. Escape and a click on the backdrop close it, Enter submits its form. */
export function Modal(props: {
  title: ReactNode
  wide?: boolean
  onClose(): void
  onSubmit?(): void
  footer: ReactNode
  children: ReactNode
}): ReactNode {
  const titleId = useId()
  const { onClose } = props
  useBack(onClose)
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') {
        e.stopPropagation()
        onClose()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [onClose])

  return (
    <div className="backdrop" onMouseDown={(e) => e.target === e.currentTarget && props.onClose()}>
      <form
        className={`modal ${props.wide ? 'wide' : ''}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onSubmit={(e) => {
          e.preventDefault()
          props.onSubmit?.()
        }}
      >
        <div className="modal-head" id={titleId}>
          {props.title}
        </div>
        <div className="modal-body">{props.children}</div>
        <div className="modal-foot">{props.footer}</div>
      </form>
    </div>
  )
}

export function ConfirmHost(): ReactNode {
  const confirm = useApp((s) => s.confirm)
  const settle = useApp((s) => s.settleConfirm)
  if (!confirm) return null
  return (
    <Modal
      title={confirm.title}
      onClose={() => settle(false)}
      onSubmit={() => settle(true)}
      footer={
        <>
          <button type="button" className="btn" onClick={() => settle(false)}>
            Cancel
          </button>
          <button type="submit" className={`btn ${confirm.danger ? 'danger solid' : 'primary'}`} autoFocus>
            {confirm.confirmLabel}
          </button>
        </>
      }
    >
      <p className="muted" style={{ whiteSpace: 'pre-line' }}>
        {confirm.message}
      </p>
    </Modal>
  )
}

export function Toasts(): ReactNode {
  const toasts = useApp((s) => s.toasts)
  const dismiss = useApp((s) => s.dismissToast)
  return (
    <div className="toasts" role="status" aria-live="polite">
      {toasts.map((toast) => (
        <div key={toast.id} className={`toast ${toast.kind}`}>
          {toast.kind === 'error' ? (
            <CircleAlert size={16} color="var(--danger)" />
          ) : toast.kind === 'success' ? (
            <CircleCheck size={16} color="var(--accent)" />
          ) : (
            <Info size={16} color="var(--info)" />
          )}
          <span className="grow">{toast.text}</span>
          <button className="icon-btn" aria-label="Dismiss" onClick={() => dismiss(toast.id)}>
            <X size={13} />
          </button>
        </div>
      ))}
    </div>
  )
}

/** A button that opens a small menu below it; closes on outside click or Escape. */
export function Menu(props: {
  label: ReactNode
  title: string
  children(close: () => void): ReactNode
}): ReactNode {
  const [open, setOpen] = useState(false)
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const onDown = (e: MouseEvent): void => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false)
    }
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') setOpen(false)
    }
    window.addEventListener('mousedown', onDown)
    window.addEventListener('keydown', onKey)
    return () => {
      window.removeEventListener('mousedown', onDown)
      window.removeEventListener('keydown', onKey)
    }
  }, [open])

  return (
    <div className="menu-anchor" ref={ref}>
      <button
        type="button"
        className="btn ghost small"
        title={props.title}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {props.label}
      </button>
      {open && (
        <div className="menu" role="menu">
          {props.children(() => setOpen(false))}
        </div>
      )}
    </div>
  )
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  const units = ['KB', 'MB', 'GB', 'TB']
  let value = bytes / 1024
  let unit = 0
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024
    unit++
  }
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${units[unit]}`
}

export function formatDate(ms: number): string {
  if (!ms) return ''
  return new Date(ms).toLocaleString(undefined, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit'
  })
}

export function timeAgo(ms: number): string {
  const seconds = Math.max(0, Math.round((Date.now() - ms) / 1000))
  if (seconds < 10) return 'just now'
  if (seconds < 60) return `${seconds}s ago`
  const minutes = Math.round(seconds / 60)
  if (minutes < 60) return `${minutes} min ago`
  const hours = Math.round(minutes / 60)
  if (hours < 24) return `${hours} h ago`
  return formatDate(ms)
}
