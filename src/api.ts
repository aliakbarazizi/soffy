import { Channel, invoke } from '@tauri-apps/api/core'
import type { EventChannel, EventMap, InvokeChannel, InvokeMap, IpcResult } from '@shared/ipc'

export class ApiError extends Error {
  constructor(
    readonly code: string,
    message: string
  ) {
    super(message)
    this.name = 'ApiError'
  }
}

type Listener<K extends EventChannel> = (payload: EventMap[K]) => void

const listeners: { [K in EventChannel]?: Set<Listener<K>> } = {}

function announce<K extends EventChannel>(channel: K, payload: EventMap[K]): void {
  listeners[channel]?.forEach((listener) => listener(payload))
}

// Everything the core announces arrives on this one stream, in order: events
// as JSON, terminal output as bytes (length of the session id, the id, the output).
const idText = new TextDecoder()
const stream = new Channel<ArrayBuffer | { channel: EventChannel; payload: unknown }>((message) => {
  if (!(message instanceof ArrayBuffer)) return announce(message.channel, message.payload as never)
  const bytes = new Uint8Array(message)
  const output = 1 + bytes[0]
  announce('term:data', {
    sessionId: idText.decode(bytes.subarray(1, output)),
    data: bytes.subarray(output)
  })
})
const listening = invoke('listen', { stream })

/** Typed request to the core. Rejects with an ApiError carrying a code. */
export async function call<K extends InvokeChannel>(
  channel: K,
  ...args: Parameters<InvokeMap[K]>
): Promise<ReturnType<InvokeMap[K]>> {
  // Nothing is asked before the core knows where to send what it announces.
  await listening
  const result = await invoke<IpcResult<ReturnType<InvokeMap[K]>>>('call', { channel, args })
  if (!result.ok) throw new ApiError(result.code, result.message)
  return result.value
}

/** Subscribes to a notification from the core. Returns the unsubscribe function. */
export function on<K extends EventChannel>(channel: K, listener: Listener<K>): () => void {
  const set: Set<Listener<K>> = (listeners[channel] ??= new Set() as never)
  set.add(listener)
  return () => set.delete(listener)
}

export const errorText = (err: unknown): string => (err instanceof Error ? err.message : String(err))

export const isCancelled = (err: unknown): boolean =>
  err instanceof ApiError && err.code === 'CANCELLED'
