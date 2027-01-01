// A small Chrome DevTools Protocol client, enough to drive the app's page.

export async function attach(port, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs
  let target
  while (!target) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json()
      target = list.find((t) => t.type === 'page')
    } catch {
      // the app is still starting
    }
    if (!target) {
      if (Date.now() > deadline) throw new Error('The browser did not start.')
      await sleep(250)
    }
  }

  const socket = new WebSocket(target.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => {
    socket.onopen = resolve
    socket.onerror = () => reject(new Error('Could not connect to the browser.'))
  })

  let nextId = 1
  const pending = new Map()
  const problems = []
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data)
    if (message.id && pending.has(message.id)) {
      const { resolve, reject } = pending.get(message.id)
      pending.delete(message.id)
      if (message.error) reject(new Error(message.error.message))
      else resolve(message.result)
    } else if (message.method === 'Runtime.consoleAPICalled') {
      if (['error', 'warning', 'assert'].includes(message.params.type)) {
        problems.push(message.params.args.map((a) => a.value ?? a.description).join(' '))
      }
    } else if (message.method === 'Runtime.exceptionThrown') {
      const details = message.params.exceptionDetails
      problems.push(details.exception?.description ?? details.text)
    } else if (message.method === 'Log.entryAdded') {
      // What the browser itself complains about: a file that did not load,
      // something the content security policy refused.
      const { level, text, url } = message.params.entry
      if (level === 'error') problems.push(url ? `${text} (${url})` : text)
    }
  }

  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextId++
      pending.set(id, { resolve, reject })
      socket.send(JSON.stringify({ id, method, params }))
    })
  await send('Runtime.enable')
  await send('Log.enable')
  await send('Page.enable')
  // No window has the focus in a headless browser; the page must believe it does.
  await send('Emulation.setFocusEmulationEnabled', { enabled: true })

  const page = {
    send,
    /** Errors, warnings and uncaught exceptions the page logged. */
    problems,
    close: () => socket.close(),

    async eval(expression) {
      const result = await send('Runtime.evaluate', {
        expression,
        awaitPromise: true,
        returnByValue: true
      })
      if (result.exceptionDetails) {
        const details = result.exceptionDetails
        throw new Error(details.exception?.description ?? details.text)
      }
      return result.result.value
    },

    async waitFor(expression, what, timeoutMs = 30_000) {
      const until = Date.now() + timeoutMs
      for (;;) {
        const value = await page.eval(expression).catch(() => false)
        if (value) return value
        if (Date.now() > until) throw new Error(`Timed out waiting for: ${what}`)
        await sleep(100)
      }
    },

    /** Asks the core for something, the way the interface does. */
    invoke(channel, ...args) {
      return page.eval(
        `window.__TAURI_INTERNALS__.invoke('call', ${JSON.stringify({ channel, args })})` +
          `.then((r) => { if (!r.ok) throw new Error(r.message); return r.value })`
      )
    },

    /** Clicks a CSS selector, or the first enabled button containing the text. */
    async click(target, { text = false } = {}) {
      const clicked = await page.eval(`(() => {
        const wanted = ${JSON.stringify(target)}
        const element = ${text}
          ? [...document.querySelectorAll('button, .choice, .nav-item')].find(
              (e) => e.textContent.includes(wanted) && !e.disabled
            )
          : document.querySelector(wanted)
        if (!element) return false
        element.click()
        return true
      })()`)
      if (!clicked) throw new Error(`Nothing to click: ${target}`)
      await sleep(120)
    },

    /** Types into the field with this label, and checks it arrived. */
    async fill(label, value) {
      const field = `[...document.querySelectorAll('.field')]
        .find((f) => f.querySelector('.field-label')?.textContent.trim() === ${JSON.stringify(label)})
        ?.querySelector('input, textarea')`
      for (let attempt = 0; attempt < 4; attempt++) {
        const focused = await page.eval(`(() => {
          const input = ${field}
          if (!input) return false
          input.focus()
          input.select()
          return true
        })()`)
        if (!focused) throw new Error(`No field labelled: ${label}`)
        await send('Input.insertText', { text: value })
        await sleep(60)
        if ((await page.eval(`${field}.value`)) === value) return
      }
      throw new Error(`Could not fill the field: ${label}`)
    },

    /** One key press. `text` makes it a key that types a character. */
    async press({ key, code, keyCode, modifiers = 0, text, commands }) {
      const base = {
        key,
        code,
        windowsVirtualKeyCode: keyCode,
        nativeVirtualKeyCode: keyCode,
        modifiers
      }
      await send('Input.dispatchKeyEvent', {
        type: text ? 'keyDown' : 'rawKeyDown',
        ...base,
        ...(text ? { text } : {}),
        ...(commands ? { commands } : {})
      })
      await send('Input.dispatchKeyEvent', { type: 'keyUp', ...base })
    },

    async mouse(type, x, y, button, clickCount = 1, modifiers = 0) {
      const buttons = type === 'mousePressed' ? (button === 'right' ? 2 : 1) : 0
      await send('Input.dispatchMouseEvent', { type, x, y, button, buttons, clickCount, modifiers })
    },

    async screenshot() {
      const { data } = await send('Page.captureScreenshot', { format: 'png' })
      return Buffer.from(data, 'base64')
    }
  }
  return page
}

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
