// What the page finds in place of Tauri when it runs in a plain browser: the
// few things `@tauri-apps/api` asks of `window.__TAURI_INTERNALS__`, answered
// by the bridge (src-tauri/examples/bridge.rs) instead of a window. The page
// itself is the built one, unchanged.

/** Runs in the page, before any of its own scripts. */
function install(token) {
  const callbacks = new Map()
  let lastCallback = 0
  const headers = { 'x-soffy-bridge': token }

  const transformCallback = (callback, once = false) => {
    const id = ++lastCallback
    callbacks.set(id, (data) => {
      if (once) callbacks.delete(id)
      return callback?.(data)
    })
    return id
  }
  const unregisterCallback = (id) => void callbacks.delete(id)
  const runCallback = (id, data) => callbacks.get(id)?.(data)

  // The stream is a run of frames: a kind (0 an event as JSON, 1 terminal
  // output as bytes), four bytes of length, then that many bytes. Each goes
  // to the page's channel numbered in order, as Tauri delivers them.
  async function listen(channel) {
    const response = await fetch('/stream', { headers })
    if (!response.ok) throw new Error(`The bridge refused the stream (${response.status}).`)
    const reader = response.body.getReader()
    const text = new TextDecoder()
    let waiting = new Uint8Array(0)
    let index = 0
    const pump = async () => {
      for (;;) {
        const { value, done } = await reader.read()
        if (done) return
        const joined = new Uint8Array(waiting.length + value.length)
        joined.set(waiting)
        joined.set(value, waiting.length)
        waiting = joined
        while (waiting.length >= 5) {
          const length = new DataView(waiting.buffer, waiting.byteOffset).getUint32(1)
          if (waiting.length < 5 + length) break
          const body = waiting.slice(5, 5 + length)
          const message = waiting[0] === 1 ? body.buffer : JSON.parse(text.decode(body))
          waiting = waiting.slice(5 + length)
          runCallback(channel, { message, index: index++ })
        }
      }
    }
    pump().catch((error) => console.error(`bridge stream: ${error}`))
  }

  async function invoke(cmd, args = {}) {
    // As Tauri sends them: a channel travels as "__CHANNEL__:<its id>".
    const sent = JSON.parse(JSON.stringify(args))
    if (cmd === 'listen') return listen(Number(String(sent.stream).replace('__CHANNEL__:', '')))
    if (cmd === 'call') {
      const response = await fetch('/call', { method: 'POST', headers, body: JSON.stringify(sent) })
      if (!response.ok) throw new Error(`The bridge refused the call (${response.status}).`)
      return response.json()
    }
    throw new Error(`Command ${cmd} not found`)
  }

  window.__TAURI_INTERNALS__ = { invoke, transformCallback, unregisterCallback, runCallback, callbacks }

  // A refusal by the content security policy is a problem the test must see.
  document.addEventListener('securitypolicyviolation', (event) =>
    console.error(`Content security policy: ${event.violatedDirective} refused ${event.blockedURI}`)
  )
}

/** The script to run in every new document. */
export const shimSource = (token) => `(${install})(${JSON.stringify(token)})`
