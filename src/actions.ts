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

/**
 * What installing a newer version takes on each system. Soffy downloads the
 * installer and opens it; the rest is the person's, so it is said first.
 */
const UPDATE_STEPS: Record<string, string> = {
  darwin:
    'Soffy downloads it, opens the disk image and quits.\n' +
    'In the window that opens, drag Soffy onto Applications and choose Replace. Then open Soffy again.',
  win32:
    'Soffy downloads the installer, starts it and quits.\n' +
    'The installer puts the new version in place of this one.',
  linux:
    'Soffy downloads the new AppImage to your Downloads folder and quits.\n' +
    'Put it in place of the one you start Soffy from, or run the one-line install again.',
  android:
    'Soffy downloads it and hands it to Android, which asks before it installs.\n' +
    'The first time, Android also asks whether Soffy may install apps: allow it, then go back.'
}

/** Says what is about to happen, then downloads the newer release and opens its installer. */
export async function installUpdate(): Promise<void> {
  const { info, tabs, ask } = useApp.getState()
  if (!info?.newerVersion) return
  const steps = UPDATE_STEPS[info.platform] ?? 'Soffy downloads the installer and opens it.'
  const ok = await ask({
    title: `Install Soffy ${info.newerVersion}?`,
    message: `${steps}\nThe vault is not touched.${tabs.length > 0 ? ' Open sessions are closed.' : ''}`,
    confirmLabel: 'Download & install'
  })
  if (!ok) return
  await attempt(() => call('app:downloadUpdate'))
  // Failed, or handed over on a phone, where Soffy stays open: it can be asked again.
  useApp.setState({ updateProgress: null })
}
