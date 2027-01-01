import { Copy, Pencil, Plus, ScrollText, Trash2 } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import type { Snippet } from '@shared/types'
import { copyText } from '../actions'
import { call } from '../api'
import { MoreButton, showMenu, type MenuItems } from '../components/ContextMenu'
import { usePhone } from '../phone'
import { attempt, useApp } from '../store'
import { Field, Modal } from '../ui'

function SnippetDialog(props: { snippet: Snippet | null; onClose(): void }): ReactNode {
  const [label, setLabel] = useState(props.snippet?.label ?? '')
  const [command, setCommand] = useState(props.snippet?.command ?? '')

  const submit = async (): Promise<void> => {
    const saved = await attempt(() =>
      call('vault:saveSnippet', { id: props.snippet?.id, label, command })
    )
    if (saved) props.onClose()
  }

  return (
    <Modal
      wide
      title={props.snippet ? 'Edit snippet' : 'New snippet'}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn primary"
            disabled={!command.trim()}
            onClick={() => void submit()}
          >
            {props.snippet ? 'Save' : 'Add'}
          </button>
        </>
      }
    >
      <Field label="Name">
        <input className="input" value={label} autoFocus onChange={(e) => setLabel(e.target.value)} />
      </Field>
      <Field label="Command" hint="Sent to the terminal exactly as written, followed by Enter.">
        <textarea
          className="textarea mono"
          style={{ minHeight: 110 }}
          value={command}
          spellCheck={false}
          onChange={(e) => setCommand(e.target.value)}
        />
      </Field>
    </Modal>
  )
}

export function SnippetsPage(): ReactNode {
  const vault = useApp((s) => s.vault)!
  const ask = useApp((s) => s.ask)
  const [editing, setEditing] = useState<Snippet | 'new' | null>(null)
  const phone = usePhone()
  const snippets = [...vault.snippets].sort((a, b) => a.label.localeCompare(b.label))

  const remove = async (snippet: Snippet): Promise<void> => {
    const ok = await ask({
      title: `Delete "${snippet.label}"?`,
      message: 'The snippet is removed on every device.',
      confirmLabel: 'Delete',
      danger: true
    })
    if (ok) await attempt(() => call('vault:deleteSnippet', snippet.id))
  }

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <div className="page-title">Snippets</div>
          <div className="page-sub">Commands you run often. Send one from any terminal tab.</div>
        </div>
        <div className="grow" />
        <button className="btn primary fab" onClick={() => setEditing('new')}>
          <Plus size={15} /> New snippet
        </button>
      </div>
      <div className="page-body">
        {snippets.length === 0 ? (
          <div className="empty">
            <ScrollText size={34} />
            <h3>No snippets yet</h3>
            <p>Save a command once and run it on any server with two clicks.</p>
          </div>
        ) : (
          <div className="list">
            {snippets.map((snippet) => {
              const menu: MenuItems = [
                { label: 'Edit', icon: <Pencil size={15} />, onSelect: () => setEditing(snippet) },
                {
                  label: 'Copy command',
                  icon: <Copy size={15} />,
                  onSelect: () => void copyText(snippet.command, 'Command copied.')
                },
                '-',
                {
                  label: 'Delete',
                  icon: <Trash2 size={15} />,
                  danger: true,
                  onSelect: () => void remove(snippet)
                }
              ]
              const onRow = (target: EventTarget): boolean => !(target as Element).closest('button')
              return (
                <div
                  className="row"
                  key={snippet.id}
                  // A finger has no double-click: on a phone one tap opens it.
                  onClick={(e) => phone && onRow(e.target) && setEditing(snippet)}
                  onDoubleClick={(e) => !phone && onRow(e.target) && setEditing(snippet)}
                  onContextMenu={(e) => showMenu(e, menu)}
                >
                  <div className="host-icon narrow-only">
                    <ScrollText size={16} />
                  </div>
                  <div className="grow">
                    <div className="row-title truncate">{snippet.label}</div>
                    <div className="row-sub mono truncate">{snippet.command.split('\n')[0]}</div>
                  </div>
                  <div className="row-actions">
                    <button
                      className="icon-btn"
                      title="Edit"
                      aria-label={`Edit ${snippet.label}`}
                      onClick={() => setEditing(snippet)}
                    >
                      <Pencil size={15} />
                    </button>
                    <button
                      className="icon-btn danger"
                      title="Delete"
                      aria-label={`Delete ${snippet.label}`}
                      onClick={() => void remove(snippet)}
                    >
                      <Trash2 size={15} />
                    </button>
                  </div>
                  <MoreButton label={`More for ${snippet.label}`} menu={() => menu} />
                </div>
              )
            })}
          </div>
        )}
      </div>
      {editing && (
        <SnippetDialog snippet={editing === 'new' ? null : editing} onClose={() => setEditing(null)} />
      )}
    </div>
  )
}
