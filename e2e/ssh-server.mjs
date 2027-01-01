// A stand-in SSH server for the app test. It runs inside the test, so the
// same test works on macOS, Windows and Linux without an sshd installed.
// It accepts one user and password, opens a "shell" that runs nothing, and
// remembers every byte the terminal sends, which is what the test checks. It
// also says it runs Ubuntu when asked for /etc/os-release, and serves one
// folder of this machine over SFTP as the user's home.
import { promises as fs } from 'node:fs'
import { join, posix } from 'node:path'
import ssh2 from 'ssh2'

const { Server, utils } = ssh2
const { STATUS_CODE, flagsToString } = utils.sftp

export const USER = 'tester'
export const PASSWORD = 'e2e-password'
/** What the server calls the folder it serves. */
export const HOME = '/home/tester'

/** Answers SFTP requests out of `root`, which the client sees as HOME. */
function serveFiles(sftp, root) {
  const handles = new Map()
  let lastHandle = 0
  const remember = (entry) => {
    const handle = Buffer.alloc(4)
    handle.writeUInt32BE(++lastHandle)
    handles.set(handle.toString('hex'), entry)
    return handle
  }
  const entryOf = (handle) => handles.get(handle.toString('hex'))

  // Nothing outside HOME exists as far as the client can tell.
  const local = (remote) => {
    const path = posix.resolve(HOME, remote)
    if (path !== HOME && !path.startsWith(`${HOME}/`)) throw Object.assign(new Error(), { code: 'ENOENT' })
    return join(root, ...path.slice(HOME.length).split('/').filter(Boolean))
  }
  const attrsOf = (stats) => ({
    mode: stats.mode,
    uid: 1000,
    gid: 1000,
    size: stats.size,
    atime: Math.floor(stats.atimeMs / 1000),
    mtime: Math.floor(stats.mtimeMs / 1000)
  })
  // A handler either answers with data and says so, or returns nothing,
  // which means "done" to the client. Anything thrown becomes a failure.
  const ANSWERED = Symbol('answered')
  const on = (request, work) =>
    sftp.on(request, (id, ...args) => {
      Promise.resolve()
        .then(() => work(id, ...args))
        .then((result) => result === ANSWERED || sftp.status(id, STATUS_CODE.OK))
        .catch((error) =>
          sftp.status(id, error.code === 'ENOENT' ? STATUS_CODE.NO_SUCH_FILE : STATUS_CODE.FAILURE)
        )
    })
  const attrs = (id, stats) => (sftp.attrs(id, attrsOf(stats)), ANSWERED)
  const status = (id, code) => (sftp.status(id, code), ANSWERED)

  on('REALPATH', (id, path) => {
    sftp.name(id, [{ filename: posix.resolve(HOME, path), longname: '', attrs: {} }])
    return ANSWERED
  })
  on('STAT', async (id, path) => attrs(id, await fs.stat(local(path))))
  on('LSTAT', async (id, path) => attrs(id, await fs.lstat(local(path))))
  on('FSTAT', async (id, handle) => attrs(id, await entryOf(handle).file.stat()))
  on('SETSTAT', () => {})
  on('FSETSTAT', () => {})

  on('OPENDIR', async (id, path) => {
    const dir = local(path)
    if (!(await fs.stat(dir)).isDirectory()) throw new Error('not a folder')
    sftp.handle(id, remember({ dir, listed: false }))
    return ANSWERED
  })
  on('READDIR', async (id, handle) => {
    const entry = entryOf(handle)
    const names = entry.listed ? [] : await fs.readdir(entry.dir)
    entry.listed = true
    if (names.length === 0) return status(id, STATUS_CODE.EOF)
    const list = []
    for (const filename of names) {
      list.push({ filename, longname: filename, attrs: attrsOf(await fs.lstat(join(entry.dir, filename))) })
    }
    sftp.name(id, list)
    return ANSWERED
  })

  on('OPEN', async (id, path, flags) => {
    sftp.handle(id, remember({ file: await fs.open(local(path), flagsToString(flags) ?? 'r') }))
    return ANSWERED
  })
  on('WRITE', async (_id, handle, offset, data) => {
    await entryOf(handle).file.write(data, 0, data.length, offset)
  })
  on('READ', async (id, handle, offset, length) => {
    const chunk = Buffer.alloc(length)
    const { bytesRead } = await entryOf(handle).file.read(chunk, 0, length, offset)
    if (bytesRead === 0) return status(id, STATUS_CODE.EOF)
    sftp.data(id, chunk.subarray(0, bytesRead))
    return ANSWERED
  })
  on('CLOSE', async (_id, handle) => {
    await entryOf(handle)?.file?.close()
    handles.delete(handle.toString('hex'))
  })

  on('MKDIR', async (_id, path) => void (await fs.mkdir(local(path))))
  on('RMDIR', async (_id, path) => void (await fs.rmdir(local(path))))
  on('REMOVE', async (_id, path) => void (await fs.unlink(local(path))))
  on('RENAME', async (_id, from, to) => void (await fs.rename(local(from), local(to))))

  sftp.on('end', () => {
    for (const entry of handles.values()) void entry.file?.close().catch(() => {})
  })
}

/** `filesRoot`: the folder of this machine that SFTP clients get as their home. */
export async function startSshServer(filesRoot) {
  let received = Buffer.alloc(0)
  let lastByteAt = 0
  const shells = new Set()

  const server = new Server({ hostKeys: [utils.generateKeyPairSync('ed25519').private] }, (client) => {
    client.on('authentication', (ctx) => {
      if (ctx.method === 'password' && ctx.username === USER && ctx.password === PASSWORD) {
        ctx.accept()
      } else {
        ctx.reject(['password'])
      }
    })
    client.on('ready', () => {
      client.on('session', (acceptSession) => {
        const session = acceptSession()
        for (const request of ['pty', 'window-change', 'env']) {
          session.on(request, (accept) => accept?.())
        }
        // What Soffy asks once per host, to show the logo of its system.
        session.on('exec', (acceptExec, _reject, info) => {
          const stream = acceptExec()
          if (info.command.includes('/etc/os-release')) {
            stream.write('NAME="Ubuntu"\nID=ubuntu\nID_LIKE=debian\nLinux\n')
          }
          stream.exit(0)
          stream.end()
        })
        session.on('shell', (acceptShell) => {
          const stream = acceptShell()
          shells.add(stream)
          stream.on('close', () => shells.delete(stream))
          stream.on('data', (chunk) => {
            received = Buffer.concat([received, chunk])
            lastByteAt = Date.now()
          })
          stream.write('Soffy test server\r\n$ ')
        })
        session.on('sftp', (acceptSftp) => serveFiles(acceptSftp(), filesRoot))
      })
    })
    client.on('error', () => {})
  })

  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })

  return {
    port: server.address().port,
    get shells() {
      return shells.size
    },
    /** What the server prints to the terminal. */
    print(text) {
      for (const stream of shells) stream.write(text)
    },
    /**
     * Everything the terminal sent since the last call, as hex. Waits until
     * nothing more has arrived for a moment, so a slow paste is seen whole
     * and a second, unwanted paste is not missed.
     */
    async take(quietMs = 400, maxMs = 5_000) {
      const start = Date.now()
      for (;;) {
        const now = Date.now()
        const quietSince = Math.max(lastByteAt, start)
        if (now - quietSince >= quietMs || now - start >= maxMs) break
        await new Promise((resolve) => setTimeout(resolve, 50))
      }
      const hex = received.toString('hex')
      received = Buffer.alloc(0)
      return hex
    },
    close() {
      for (const stream of shells) stream.destroy()
      return new Promise((resolve) => server.close(resolve))
    }
  }
}
