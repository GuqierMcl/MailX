import {
  getWebPush, registerWebPush, setWebPushVerification, type CurrentBinding, type PushIdentity, type VerificationMode,
} from '@/features/web-auth/web-push-api'
import type { NotificationSource } from '@/features/web-auth/notification-api'
import type { LocalProof } from '@/features/web-auth/auth-api'
import { browserNotificationPermission, type BrowserNotificationPermission } from './web-notification-model'

export const PUSH_SCRIPT = '/mailx-push.js'
const LOCK = 'mailx.web-push'
const PUSH_TIMEOUT_MS = 15_000

export function pushServiceWorker() {
  try {
    return navigator.serviceWorker
  } catch {
    // Private windows and storage policy can block access to the API itself.
    return undefined
  }
}

export function pushCapability(): BrowserNotificationPermission | 'homeScreen' {
  if (window.isSecureContext === false) return 'insecure'
  const ios = /iP(hone|ad|od)/.test(navigator.userAgent) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1)
  if (ios && !window.matchMedia?.('(display-mode: standalone)').matches &&
      !('standalone' in navigator && navigator.standalone)) return 'homeScreen'
  const permission = browserNotificationPermission()
  if (permission === 'denied') return permission
  if (!pushServiceWorker() || !window.PushManager || !crypto.subtle) return 'unsupported'
  return permission
}

type PushFailure = 'workerFailed' | 'workerUpdate' | 'subscribeFailed' | 'changed' | 'permissionRequired' | 'cleanupFailed' | 'keyChanged'

export class PushBrowserError extends Error {
  readonly reason: PushFailure
  constructor(reason: PushFailure) {
    super(reason)
    this.reason = reason
  }
}

async function exclusive<T>(work: () => Promise<T>, reason: PushFailure = 'subscribeFailed'): Promise<T> {
  if (!navigator.locks) return work()
  const controller = new AbortController()
  let timeout: number | undefined
  try {
    // Only time out the queue. Once acquired, keep the lock until each
    // bounded browser/HTTP operation has finished.
    const queued = new Promise<never>((_, reject) => {
      timeout = window.setTimeout(() => {
        reject(new PushBrowserError(reason))
        controller.abort()
      }, PUSH_TIMEOUT_MS)
    })
    const request = navigator.locks.request(LOCK, { signal: controller.signal }, async () => {
      window.clearTimeout(timeout)
      if (controller.signal.aborted) throw new PushBrowserError(reason)
      return work()
    })
    return await Promise.race([request, queued])
  } finally {
    window.clearTimeout(timeout)
  }
}

// Push API calls can stay pending indefinitely. Timing out releases the UI and
// lock, but cannot cancel a browser operation. Always re-read before retrying.
async function waitForPush<T>(operation: Promise<T>, reason: PushFailure, timeoutMs = PUSH_TIMEOUT_MS) {
  let timeout: number | undefined
  try {
    return await Promise.race([
      operation,
      new Promise<never>((_, reject) => {
        timeout = window.setTimeout(() => reject(new PushBrowserError(reason)), timeoutMs)
      }),
    ])
  } finally {
    window.clearTimeout(timeout)
  }
}

function readSubscription(worker: ServiceWorkerRegistration) {
  return waitForPush(worker.pushManager.getSubscription(), 'subscribeFailed')
}

async function endpointHash(subscription: PushSubscription) {
  const hash = await waitForPush(crypto.subtle.digest('SHA-256', new TextEncoder().encode(subscription.endpoint)), 'subscribeFailed')
  return Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, '0')).join('')
}

function isPushWorker(registration: ServiceWorkerRegistration) {
  return registration.scope === new URL('/', location.origin).href &&
    registration.active?.scriptURL === new URL(PUSH_SCRIPT, location.origin).href
}

export async function activePushWorker() {
  const serviceWorker = pushServiceWorker()
  if (!serviceWorker) return null
  const registration = await waitForPush(serviceWorker.getRegistration('/'), 'workerFailed')
  return registration && isPushWorker(registration) ? registration : null
}

export async function browserPushStatus() {
  const capability = pushCapability()
  try {
    const worker = await activePushWorker()
    const subscription = worker && await readSubscription(worker)
    return {
      capability, verified: !!worker, hash: subscription ? await endpointHash(subscription) : null,
      expiresAt: subscription?.expirationTime, failed: false,
    }
  } catch {
    return { capability, verified: false, hash: null, expiresAt: null, failed: true }
  }
}

/** Prepare a working script before the user gesture that authorizes delivery. */
export async function preparePushWorker() {
  try {
    const ready = navigator.serviceWorker.register(PUSH_SCRIPT, { scope: '/', updateViaCache: 'none' })
      .then(() => navigator.serviceWorker.ready)
    const registration = await waitForPush(ready, 'workerFailed')
    if (!isPushWorker(registration)) throw new PushBrowserError('workerFailed')
    return registration
  } catch {
    throw new PushBrowserError('workerFailed')
  }
}

export type PendingPush = { identity: PushIdentity; hash: string; created: boolean; expiresAt: number | null }

export async function startBrowserPush(worker: ServiceWorkerRegistration, identity: PushIdentity): Promise<PendingPush> {
  if (browserNotificationPermission() !== 'granted') throw new PushBrowserError('permissionRequired')
  return exclusive(async () => {
    try {
      const bytes = atob(identity.publicKey.replaceAll('-', '+').replaceAll('_', '/'))
      const applicationServerKey = Uint8Array.from(bytes, char => char.charCodeAt(0))
      const existing = await readSubscription(worker)
      const key = existing?.options.applicationServerKey
      if (key && (key.byteLength !== applicationServerKey.length ||
          !new Uint8Array(key).every((byte, index) => byte === applicationServerKey[index]))) {
        throw new PushBrowserError('keyChanged')
      }
      const subscription = existing ?? await waitForPush(
        worker.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey }), 'subscribeFailed',
      )
      return { hash: await endpointHash(subscription), created: !existing, identity, expiresAt: subscription.expirationTime }
    } catch (error) {
      if (error instanceof PushBrowserError) throw error
      throw new PushBrowserError('subscribeFailed')
    }
  })
}

export function confirmBrowserPush(token: string, pending: PendingPush, current: CurrentBinding | null,
  sources: NotificationSource[], proof: LocalProof) {
  return exclusive(async () => {
    const worker = await activePushWorker()
    const subscription = worker && await readSubscription(worker)
    if (!subscription || pushCapability() !== 'granted' || await endpointHash(subscription) !== pending.hash) {
      throw new PushBrowserError('changed')
    }
    const { p256dh, auth } = subscription.toJSON().keys ?? {}
    if (!p256dh || !auth) throw new PushBrowserError('subscribeFailed')
    return registerWebPush(token, {
      id: current?.id, revision: current?.revision, keyVersion: pending.identity.keyVersion, proof, sources,
      subscription: { endpoint: subscription.endpoint, p256dh, auth }, expirationTime: subscription.expirationTime,
    })
  })
}

// An installed script may still be waiting for the previous worker to exit.
// Only the active worker can confirm that it understands code notifications.
async function confirmCodeWorker(registration: ServiceWorkerRegistration): Promise<2> {
  const active = registration.active
  if (!active || typeof MessageChannel === 'undefined') throw new PushBrowserError('workerUpdate')
  const { port1, port2 } = new MessageChannel()
  try {
    const version = await waitForPush(new Promise<unknown>(resolve => {
      port1.onmessage = event => resolve(event.data?.version)
      active.postMessage({ type: 'mailx-push-capabilities' }, [port2])
    }), 'workerUpdate', 3_000)
    if (version !== 2 || active !== registration.active) throw new PushBrowserError('workerUpdate')
    return version
  } catch {
    throw new PushBrowserError('workerUpdate')
  } finally {
    port1.close()
    port2.close()
  }
}

export function changeBrowserVerification(token: string, binding: CurrentBinding, sources: NotificationSource[],
  mode: VerificationMode, proof?: LocalProof, revoke?: boolean) {
  return exclusive(async () => {
    const worker = await activePushWorker()
    const subscription = worker && await readSubscription(worker)
    if (!worker || !subscription || pushCapability() !== 'granted' || await endpointHash(subscription) !== binding.endpointHash) {
      throw new PushBrowserError('changed')
    }
    const workerVersion = mode === 'code' ? await confirmCodeWorker(worker) : undefined
    return setWebPushVerification(token, {
      id: binding.id, revision: binding.revision, endpointHash: binding.endpointHash, sources, mode, proof, revoke, workerVersion,
    })
  })
}

// The same subscription can be in use by a second tab. Re-read server and local
// ownership under the registration lock before undoing any browser-side change.
export function releaseBrowserPush(token: string, hash: string) {
  return exclusive(async () => {
    try {
      const worker = await activePushWorker()
      const subscription = worker && await readSubscription(worker)
      if (!subscription || await endpointHash(subscription) !== hash) return
      const status = await getWebPush(token)
      if (status.current?.endpointHash === hash) return
      if (!await waitForPush(subscription.unsubscribe(), 'cleanupFailed')) throw new PushBrowserError('cleanupFailed')
    } catch {
      throw new PushBrowserError('cleanupFailed')
    }
  }, 'cleanupFailed')
}
