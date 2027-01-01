import { call } from './api'
import { attempt, succeeds, useApp } from './store'

const plural = (n: number, word: string): string => `${n} ${word}${n === 1 ? '' : 's'}`

/** Confirms, then copies hosts (and plain key files) from ~/.ssh/config into the vault. */
export async function importSshConfig(): Promise<void> {
  const { ask, toast } = useApp.getState()
  const ok = await ask({
    title: 'Import from ~/.ssh/config?',
    message:
      'Every host in your SSH config is added to the vault.\n' +
      'Key files they point to are copied into the vault too, unless the key has a passphrase.',
    confirmLabel: 'Import'
  })
  if (!ok) return
  const result = await attempt(() => call('vault:importSshConfig'))
  if (!result) return
  if (result.hosts === 0) return toast('info', 'Nothing new to import.')
  toast(
    'success',
    `Imported ${plural(result.hosts, 'host')}${result.keys ? ` and ${plural(result.keys, 'key')}` : ''}.`
  )
}

export async function copyText(text: string, done: string): Promise<void> {
  await succeeds(() => call('app:clipboardWrite', text), done)
}

/** Locks the vault, asking first when that would cut off something running. */
export async function lockVault(): Promise<void> {
  const { tabs, forwards, ask } = useApp.getState()
  const tunnels = Object.values(forwards).filter(
    (f) => f.state === 'running' || f.state === 'starting'
  ).length
  if (tabs.length > 0 || tunnels > 0) {
    const ok = await ask({
      title: 'Lock the vault?',
      message: 'Open terminals, file sessions and port forwards will be closed.',
      confirmLabel: 'Lock'
    })
    if (!ok) return
  }
  await attempt(() => call('vault:lock'))
}
