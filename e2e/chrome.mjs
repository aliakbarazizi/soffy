// Finds a Chromium-family browser on this computer and runs it without a
// window, on a profile of its own that is thrown away afterwards.
import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import { homedir } from 'node:os'
import { delimiter, join } from 'node:path'

function candidates() {
  const env = process.env
  if (process.platform === 'darwin') {
    const apps = [
      'Google Chrome.app/Contents/MacOS/Google Chrome',
      'Chromium.app/Contents/MacOS/Chromium',
      'Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
      'Brave Browser.app/Contents/MacOS/Brave Browser'
    ]
    return ['/Applications', join(homedir(), 'Applications')].flatMap((dir) =>
      apps.map((app) => join(dir, app))
    )
  }
  if (process.platform === 'win32') {
    const roots = [env.PROGRAMFILES, env['PROGRAMFILES(X86)'], env.LOCALAPPDATA].filter(Boolean)
    const apps = ['Google\\Chrome\\Application\\chrome.exe', 'Microsoft\\Edge\\Application\\msedge.exe']
    return roots.flatMap((root) => apps.map((app) => join(root, app)))
  }
  const names = ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser', 'microsoft-edge']
  return (env.PATH ?? '').split(delimiter).flatMap((dir) => names.map((name) => join(dir, name)))
}

/** CHROME_PATH wins; otherwise the first browser found. */
export function findChrome() {
  const chosen = process.env.CHROME_PATH
  if (chosen) {
    if (!existsSync(chosen)) throw new Error(`CHROME_PATH does not exist: ${chosen}`)
    return chosen
  }
  const found = candidates().find((file) => existsSync(file))
  if (!found) {
    throw new Error(
      'The app test drives the interface in Chrome, Chromium or Edge, and none is installed. ' +
        'Install one, or point CHROME_PATH at its executable.'
    )
  }
  return found
}

export function startChrome(executable, profileDir, debugPort) {
  const flags = [
    '--headless=new',
    `--remote-debugging-port=${debugPort}`,
    `--user-data-dir=${profileDir}`,
    '--window-size=1240,800',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-extensions',
    '--disable-sync',
    '--disable-component-update',
    '--disable-background-networking',
    '--mute-audio',
    // A page nobody looks at is still expected to keep its timers going.
    '--disable-renderer-backgrounding',
    '--disable-background-timer-throttling',
    '--disable-backgrounding-occluded-windows'
  ]
  // Keep the browser out of the system keychain.
  if (process.platform === 'darwin') flags.push('--use-mock-keychain')
  if (process.platform === 'linux') {
    flags.push('--password-store=basic')
    // CI containers cannot set up Chromium's sandbox.
    if (process.env.CI) flags.push('--no-sandbox')
  }
  return spawn(executable, [...flags, 'about:blank'], { stdio: 'ignore' })
}
