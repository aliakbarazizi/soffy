// Runs the real interface against the real core and a stand-in SSH server,
// and checks the things that differ between operating systems: the vault, a
// terminal session, copy and paste, and files.
//
//   pnpm build:ui && node e2e/run.mjs
//
// The interface is the built page (dist/), in a browser without a window.
// In place of the Tauri window it talks to the bridge
// (src-tauri/examples/bridge.rs), which runs the same dispatcher the window
// does. Nothing appears on screen, and the clipboard and keychain of whoever
// runs this are left alone: the bridge keeps its own.
//
// Needs Chrome, Chromium or Edge (CHROME_PATH names another) and cargo.
import { spawn, spawnSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { attach, sleep } from './cdp.mjs'
import { findChrome, startChrome } from './chrome.mjs'
import { HOME, PASSWORD, USER, startSshServer } from './ssh-server.mjs'
import { shimSource } from './tauri-shim.mjs'

const root = resolve(import.meta.dirname, '..')
const platform = process.platform
const windows = platform === 'win32'
const mac = platform === 'darwin'

const CTRL = 2
const META = 4
const SHIFT = 8
const hex = (text) => Buffer.from(text, 'latin1').toString('hex')
const CLIPBOARD = 'alpha\r\nbeta\r\ngamma' // Windows line endings, on purpose
const PASTED = hex('alpha\rbeta\rgamma')
const PASSPHRASE = 'app test vault, nothing real'

const freePort = () =>
  new Promise((done, fail) => {
    const probe = net.createServer()
    probe.once('error', fail)
    probe.listen(0, '127.0.0.1', () => {
      const { port } = probe.address()
      probe.close(() => done(port))
    })
  })

/** Builds the bridge and returns its executable. */
function buildBridge() {
  const built = spawnSync('cargo', ['build', '-p', 'soffy', '--example', 'bridge'], {
    cwd: root,
    stdio: 'inherit'
  })
  if (built.error) throw new Error(`Could not run cargo: ${built.error.message}`)
  if (built.status !== 0) throw new Error('The bridge did not build.')
  const target = process.env.CARGO_TARGET_DIR ?? join(root, 'target')
  return join(target, 'debug', 'examples', windows ? 'bridge.exe' : 'bridge')
}

/**
 * The policy the app ships with. Only where the page may connect differs:
 * here that is the bridge it was loaded from, not Tauri's own channel.
 */
function contentSecurityPolicy() {
  const config = JSON.parse(readFileSync(join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'))
  return config.app.security.csp.replace(/connect-src [^;]*/, "connect-src 'self'")
}

/** Starts the bridge; resolves with its address once it is listening. */
function startBridge(executable, args) {
  const bridge = spawn(executable, args, { stdio: ['pipe', 'pipe', 'pipe'] })
  let errors = ''
  bridge.stderr.on('data', (chunk) => {
    errors = (errors + chunk).slice(-4000)
  })
  const address = new Promise((done, fail) => {
    let printed = ''
    bridge.stdout.on('data', (chunk) => {
      printed += chunk
      const line = printed.match(/^(http:\/\/\S+)\r?\n/)
      if (line) done(line[1])
    })
    bridge.once('error', fail)
    bridge.once('exit', (code) => fail(new Error(`The bridge stopped (${code}). ${errors}`)))
    setTimeout(() => fail(new Error('The bridge did not start.')), 30_000).unref()
  })
  // Whoever awaits the address hears of a failure; nobody else needs to.
  address.catch(() => {})
  return { bridge, address, errors: () => errors }
}

const results = []
let failures = 0
function check(name, got, want = true) {
  const ok = got === want
  if (!ok) failures++
  results.push(
    ok
      ? `  ok    ${name}`
      : `  FAIL  ${name}\n          got  ${JSON.stringify(got)}\n          want ${JSON.stringify(want)}`
  )
}

async function waitUntil(probe, what, timeoutMs = 30_000) {
  const until = Date.now() + timeoutMs
  while (!(await probe())) {
    if (Date.now() > until) throw new Error(`Timed out waiting for: ${what}`)
    await sleep(100)
  }
}

async function main() {
  if (!existsSync(join(root, 'dist', 'index.html'))) {
    throw new Error('Nothing to test: dist/ is missing. Run `pnpm build:ui` first.')
  }
  const chrome = findChrome()
  const bridgeFile = buildBridge()

  const temp = mkdtempSync(join(tmpdir(), 'soffy-app-test-'))
  const dirs = Object.fromEntries(
    ['app', 'browser', 'server', 'local'].map((name) => {
      mkdirSync(join(temp, name))
      return [name, join(temp, name)]
    })
  )
  const downloads = join(dirs.app, 'downloads')
  writeFileSync(join(dirs.server, 'hello.txt'), 'hello from the server\n')
  writeFileSync(join(dirs.local, 'dropped.txt'), 'dropped on the window\n')
  writeFileSync(join(dirs.local, 'picked.txt'), 'picked in the dialog\n')

  const server = await startSshServer(dirs.server)
  const token = randomUUID()
  const started = startBridge(bridgeFile, [
    '--root', dirs.app,
    '--dist', join(root, 'dist'),
    '--token', token,
    '--csp', contentSecurityPolicy()
  ])
  const debugPort = await freePort()
  console.log(`Starting ${chrome} without a window (${platform})`)
  const browser = startChrome(chrome, dirs.browser, debugPort)

  let page
  try {
    const address = await started.address
    /** The test playing the system: what a file dialog returns, what is dropped on the window. */
    const control = async (path, body) => {
      const response = await fetch(address + path, {
        method: 'POST',
        headers: { 'x-soffy-bridge': token },
        body: JSON.stringify(body)
      })
      if (!response.ok) throw new Error(`The bridge refused ${path} (${response.status}).`)
    }

    page = await attach(debugPort)
    await page.send('Page.addScriptToEvaluateOnNewDocument', { source: shimSource(token) })
    await page.send('Page.navigate', { url: address })

    // ---- first launch: a new vault ----
    await page.waitFor(`document.querySelector('.gate-card') !== null`, 'the welcome screen')
    const info = await page.invoke('app:info')
    check('the app reports the system it runs on', info.platform, platform)

    await page.click('Start a new vault', { text: true })
    await page.fill('Master passphrase', PASSPHRASE)
    await page.fill('Type it again', PASSPHRASE)
    check(
      '"Stay unlocked on this device" is offered, and off unless chosen',
      await page.eval(`document.querySelector('.check input')?.checked ?? 'not offered'`),
      false
    )
    await page.click('.btn.primary.wide')
    await page.waitFor(`document.querySelector('.sidebar') !== null`, 'the main screen')
    check('vault file written', existsSync(join(dirs.app, 'data', 'vault.json')))

    const key = await page.invoke('vault:generateKey', { label: 'test key', algorithm: 'ed25519' })
    check('generates an SSH key', key.keyType, 'ssh-ed25519')

    // ---- a terminal session ----
    await page.invoke('vault:saveHost', {
      label: 'test server',
      address: '127.0.0.1',
      port: server.port,
      username: USER,
      auth: 'password',
      password: PASSWORD,
      keyId: null,
      groupId: null,
      tags: [],
      color: null,
      jumpHostId: null,
      startupCommand: '',
      keepAliveSeconds: 0,
      connectTimeoutSeconds: 20,
      agentForwarding: false,
      env: [],
      terminalFontSize: null,
      notes: ''
    })
    await page.waitFor(`document.querySelector('.host-card') !== null`, 'the host card')
    await page.eval(`document.querySelector('.host-card').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))`)
    await page.waitFor(`document.querySelector('.modal') !== null`, 'the server key question')
    check(
      'asks before trusting an unknown server',
      (await page.eval(`document.querySelector('.modal').innerText`)).includes('SHA256:')
    )
    await page.click('Trust and connect', { text: true })
    await page.waitFor(
      `document.querySelector('.term-overlay') === null && document.querySelector('.xterm') !== null`,
      'the terminal to connect'
    )
    await page.waitFor(
      `[...document.querySelectorAll('.xterm-rows > div')].some((row) => row.textContent.includes('Soffy test server'))`,
      'server output in the terminal'
    )
    check('shell opened on the server', server.shells, 1)

    // ---- the session's tab ----
    await page.waitFor(
      `document.querySelector('.tab .tab-icon.open') !== null`,
      'the tab to show the session as connected'
    )
    check(
      'the tab bar offers the files of the session in front',
      await page.eval(`document.querySelector('.tab-tools')?.innerText.includes('Files') ?? false`)
    )
    await page.waitFor(
      `document.querySelector('.host-icon svg[aria-label="Ubuntu"]') !== null`,
      "the host to show the logo of the server's system"
    )
    check(
      'the tab shows the logo too',
      await page.eval(`document.querySelector('.tab .tab-icon svg[aria-label="Ubuntu"]') !== null`)
    )
    if (process.env.SOFFY_E2E_SHOT) writeFileSync(process.env.SOFFY_E2E_SHOT, await page.screenshot())

    const focusTerminal = () =>
      page.eval(`(document.querySelector('.xterm-helper-textarea').focus(), true)`)
    // Clicked once, as a person would. Until a page has been clicked, Chrome
    // on Linux keeps Ctrl+C, Ctrl+V and Ctrl+X to itself and the page never
    // sees them: focus given from a script is not enough for it.
    const inTerminal = await page.eval(`(() => {
      const box = document.querySelector('.xterm-screen').getBoundingClientRect()
      return { x: Math.round(box.left + box.width / 2), y: Math.round(box.top + box.height / 2) }
    })()`)
    await page.mouse('mousePressed', inTerminal.x, inTerminal.y, 'left')
    await page.mouse('mouseReleased', inTerminal.x, inTerminal.y, 'left')
    await focusTerminal()
    await server.take()

    // Count pastes the browser does on its own, and note whether each key
    // press was taken away from it.
    await page.eval(`(() => {
      window.__pastes = 0
      window.__keys = []
      window.addEventListener('paste', () => window.__pastes++, true)
      window.addEventListener('keydown', (event) => {
        const record = { code: event.code }
        window.__keys.push(record)
        setTimeout(() => { record.prevented = event.defaultPrevented })
      }, true)
      return true
    })()`)
    const prevented = (code) =>
      page.eval(`window.__keys.filter((k) => k.code === ${JSON.stringify(code)}).pop()?.prevented === true`)

    for (const [key, code, keyCode] of [['l', 'KeyL', 76], ['s', 'KeyS', 83]]) {
      await page.press({ key, code, keyCode, text: key })
    }
    await page.press({ key: 'Enter', code: 'Enter', keyCode: 13, text: '\r' })
    check('typing reaches the server', await server.take(), hex('ls\r'))

    // ---- paste ----
    const ctrlV = () => page.press({ key: 'v', code: 'KeyV', keyCode: 86, modifiers: CTRL })
    const ctrlShiftV = () => page.press({ key: 'V', code: 'KeyV', keyCode: 86, modifiers: CTRL | SHIFT })
    const shiftInsert = () => page.press({ key: 'Insert', code: 'Insert', keyCode: 45, modifiers: SHIFT })
    // What Cmd+V does on a Mac: the key goes by, then the Paste item of the
    // application menu has the web view fire a paste event with the clipboard
    // in it. The event is made here, so no real clipboard is read.
    const cmdV = async () => {
      await page.press({ key: 'v', code: 'KeyV', keyCode: 86, modifiers: META })
      const text = await page.invoke('app:clipboardRead')
      await page.eval(`(() => {
        const clipboard = new DataTransfer()
        clipboard.setData('text/plain', ${JSON.stringify(text)})
        document.activeElement.dispatchEvent(
          new ClipboardEvent('paste', { clipboardData: clipboard, bubbles: true, cancelable: true })
        )
        return true
      })()`)
    }
    const emptySpot = () =>
      page.eval(`(() => {
        const box = document.querySelector('.xterm-screen').getBoundingClientRect()
        return { x: Math.round(box.right - 24), y: Math.round(box.bottom - 12) }
      })()`)
    const rightClick = async (modifiers = 0) => {
      const { x, y } = await emptySpot()
      await page.mouse('mousePressed', x, y, 'right', 1, modifiers)
      await page.mouse('mouseReleased', x, y, 'right', 1, modifiers)
    }

    await page.invoke('app:clipboardWrite', CLIPBOARD)

    await ctrlShiftV()
    check('Ctrl+Shift+V pastes once, with single line breaks', await server.take(), PASTED)
    check('Ctrl+Shift+V is taken away from the browser', await prevented('KeyV'))

    await shiftInsert()
    check('Shift+Insert pastes once', await server.take(), PASTED)
    check('Shift+Insert is taken away from the browser', await prevented('Insert'))

    await ctrlV()
    if (windows) {
      check('Ctrl+V pastes once (Windows)', await server.take(), PASTED)
      check('Ctrl+V is taken away from the browser', await prevented('KeyV'))
    } else {
      check('Ctrl+V goes to the program as ^V', await server.take(), '16')
    }

    if (mac) {
      await cmdV()
      check('Cmd+V pastes once (macOS)', await server.take(), PASTED)
      check('Cmd+V is left to the application menu', await prevented('KeyV'), false)
    } else {
      check('the browser never pasted a second copy', await page.eval('window.__pastes'), 0)
    }

    await rightClick()
    check(
      windows ? 'right-click pastes once (Windows)' : 'right-click sends nothing',
      await server.take(),
      windows ? PASTED : ''
    )

    server.print('\x1b[?2004h')
    await sleep(300)
    await ctrlShiftV()
    check(
      'a program that asks for bracketed paste gets it',
      await server.take(),
      hex('\x1b[200~alpha\rbeta\rgamma\x1b[201~')
    )
    // Copied text that carries the "paste ends here" marker must not get the
    // rest of itself run as typed commands.
    await page.invoke('app:clipboardWrite', 'one\x1b[201~two')
    await ctrlShiftV()
    check('pasted text cannot end the paste early', await server.take(), hex('\x1b[200~one[201~two\x1b[201~'))
    if (mac) {
      await cmdV()
      check('nor when pasted with Cmd+V', await server.take(), hex('\x1b[200~one[201~two\x1b[201~'))
    }
    await page.invoke('app:clipboardWrite', CLIPBOARD)
    server.print('\x1b[?2004l')

    if (windows) {
      server.print('\x1b[?1000h')
      await sleep(300)
      await rightClick()
      check('right-click is left to a program that uses the mouse', (await server.take()).includes(PASTED), false)
      await rightClick(SHIFT)
      check('Shift+right-click pastes even then', (await server.take()).includes(PASTED))
      server.print('\x1b[?1000l')
      await sleep(300)
    }

    await page.invoke('app:clipboardWrite', '')
    await ctrlShiftV()
    check('pasting an empty clipboard sends nothing', await server.take(), '')

    // ---- copy ----
    server.print('\r\nREADY\r\n$ ')
    await page.waitFor(
      `[...document.querySelectorAll('.xterm-rows > div')].some((row) => row.textContent.trim() === 'READY')`,
      'the word to select'
    )
    const selectWord = async () => {
      const { x, y } = await page.eval(`(() => {
        const row = [...document.querySelectorAll('.xterm-rows > div')].find((r) => r.textContent.trim() === 'READY')
        const box = row.getBoundingClientRect()
        return { x: Math.round(box.left + 12), y: Math.round(box.top + box.height / 2) }
      })()`)
      for (const count of [1, 2]) {
        await page.mouse('mousePressed', x, y, 'left', count)
        await page.mouse('mouseReleased', x, y, 'left', count)
      }
      await sleep(150)
    }
    const selected = () => page.eval(`document.querySelectorAll('.xterm-selection div').length > 0`)
    const ctrlC = () => page.press({ key: 'c', code: 'KeyC', keyCode: 67, modifiers: CTRL })

    await page.invoke('app:clipboardWrite', 'untouched')
    await selectWord()
    check('double-click selects a word', await selected())
    await page.press({ key: 'C', code: 'KeyC', keyCode: 67, modifiers: CTRL | SHIFT })
    check('Ctrl+Shift+C is not sent to the program', await server.take(), '')
    check('Ctrl+Shift+C copies the selection', await page.invoke('app:clipboardRead'), 'READY')

    await page.invoke('app:clipboardWrite', 'untouched')
    await selectWord()
    await ctrlC()
    if (windows) {
      check('Ctrl+C with a selection is not sent to the program (Windows)', await server.take(), '')
      check('Ctrl+C with a selection copies it (Windows)', await page.invoke('app:clipboardRead'), 'READY')
      check('the selection is cleared after copying', await selected(), false)
    } else {
      check('Ctrl+C interrupts even with a selection', await server.take(), '03')
      check('Ctrl+C leaves the clipboard alone', await page.invoke('app:clipboardRead'), 'untouched')
    }
    await focusTerminal()
    await page.press({ key: 'x', code: 'KeyX', keyCode: 88, text: 'x' }) // typing clears any selection
    await server.take()
    await ctrlC()
    check('Ctrl+C with nothing selected interrupts', await server.take(), '03')

    // ---- files ----
    check(
      'a file the user did not choose cannot be uploaded',
      await page
        .invoke('sftp:upload', 'no-such-session', [join(dirs.app, 'data', 'vault.json')], '/tmp')
        .then(() => 'uploaded', (error) => /Choose the files to upload/.test(error.message)),
      true
    )

    const listed = (name) =>
      `[...document.querySelectorAll('.file-row .file-name')].some((n) => n.textContent.trim() === ${JSON.stringify(name)})`
    const onServer = (name) => join(dirs.server, name)
    const sameFile = (one, other) =>
      existsSync(one) && existsSync(other) && readFileSync(one).equals(readFileSync(other))

    await page.eval(`(() => {
      const files = [...document.querySelectorAll('.tab-tools button')].find((b) => b.textContent.includes('Files'))
      files.click()
      return true
    })()`)
    await page.waitFor(listed('hello.txt'), 'the folder on the server to be listed')
    check(
      'the files tab opens in the folder the session starts in',
      await page.eval(`document.querySelector('[aria-label="Folder path"]').value`),
      HOME
    )

    // Dragged over the window, then dropped: the window reports both, and the
    // tab in front takes the files.
    await control('/control/drag', true)
    await page.waitFor(`document.querySelector('.drop-hint') !== null`, 'the drop hint')
    check(
      'files dragged over the window are offered the folder in front',
      await page.eval(`document.querySelector('.drop-hint').textContent`),
      `Drop to upload to ${HOME}`
    )
    await control('/control/drop', [join(dirs.local, 'dropped.txt')])
    await waitUntil(
      () => sameFile(onServer('dropped.txt'), join(dirs.local, 'dropped.txt')),
      'the dropped file to arrive on the server'
    )
    check('a file dropped on the window is uploaded', true)
    await page.waitFor(listed('dropped.txt'), 'the listing to show the dropped file')
    check('the drop hint goes away after the drop', await page.eval(`document.querySelector('.drop-hint') === null`))

    await control('/control/picks', [join(dirs.local, 'picked.txt')])
    await page.click('Upload', { text: true })
    await waitUntil(
      () => sameFile(onServer('picked.txt'), join(dirs.local, 'picked.txt')),
      'the picked file to arrive on the server'
    )
    check('a file chosen in the dialog is uploaded', true)

    await control('/control/picks', [downloads])
    await page.eval(`(() => {
      const row = [...document.querySelectorAll('.file-row')].find((r) => r.textContent.includes('hello.txt'))
      row.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
      return true
    })()`)
    await waitUntil(
      () => sameFile(join(downloads, 'hello.txt'), onServer('hello.txt')),
      'the download to arrive'
    )
    check('a double-clicked file is downloaded to the chosen folder', true)

    // ---- lock ----
    await page.invoke('vault:lock')
    await page.waitFor(`document.body.innerText.includes('Unlock your vault')`, 'the lock screen')
    await sleep(500)
    check('locking ends the session on the server', server.shells, 0)

    check('nothing was logged as an error', page.problems.join(' | '), '')
  } catch (error) {
    failures++
    results.push(`  FAIL  ${error.message}`)
    if (page) {
      const shot = join(root, 'e2e-failure.png')
      await page.screenshot().then((png) => writeFileSync(shot, png), () => {})
      results.push(`        picture of the page: ${shot}`)
      if (page.problems.length) results.push(`        the page logged: ${page.problems.join(' | ')}`)
    }
    if (started.errors().trim()) results.push(`        bridge output:\n${started.errors().trim()}`)
  } finally {
    page?.close()
    // Its standard input closing is the bridge's cue to end; the kill is for one that hangs.
    started.bridge.stdin.end()
    browser.kill()
    await server.close()
    await sleep(500)
    started.bridge.kill()
    rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 })
  }

  console.log(results.join('\n'))
  console.log(failures ? `\n${failures} check(s) failed.` : `\nAll ${results.length} checks passed.`)
  process.exit(failures ? 1 : 0)
}

main().catch((error) => {
  console.error(error.message)
  process.exit(1)
})
