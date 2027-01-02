import type { SecretOp } from '@/features/web-auth/auth-api'
import type { NotificationDestination, NotificationKind, NotificationTarget } from '@/features/web-auth/notification-api'
import { targetOrigin } from './notification-model'

// Persisted targets can come from a version that supported other channels.
const supported: Record<NotificationKind, true> = {
  webhook: true, feishu: true, wecom: true, telegram: true, bark: true, ntfy: true,
}

export function knownChannel(kind: string): kind is NotificationKind {
  return Object.hasOwn(supported, kind)
}

export const emptySecret: SecretOp = { action: 'replace', value: '' }
const ntfyReservedTopics = new Set(['docs', 'static', 'file', 'app', 'metrics', 'account', 'settings', 'signup', 'login', 'v1'])

export function destinationDraft(kind: NotificationKind, stored?: NotificationTarget['destination']): NotificationDestination {
  const keep: SecretOp = { action: 'keep' }
  const clear: SecretOp = { action: 'clear' }
  const required = stored?.origin ? keep : emptySecret
  switch (kind) {
    case 'webhook': return { kind, url: required, token: stored?.tokenSet ? keep : clear }
    case 'feishu': return { kind, url: required, signingKey: stored?.signingKeySet ? keep : clear }
    case 'wecom': return { kind, url: required }
    case 'telegram': return { kind, chatId: required, token: required }
    case 'bark': return { kind, url: required, deviceKey: required }
    case 'ntfy': return { kind, url: required, topic: required, token: stored?.tokenSet ? keep : clear }
  }
}

// A changed recipient cannot inherit a credential, even when the old value was typed in this draft.
export function resetCredential(edit: SecretOp) {
  return edit.action === 'clear' ? edit : emptySecret
}

export function clearSubmitted(value: NotificationDestination): NotificationDestination {
  const reset = (edit: SecretOp) => edit.action === 'replace' ? emptySecret : edit
  switch (value.kind) {
    case 'webhook': return { ...value, url: reset(value.url), token: reset(value.token) }
    case 'feishu': return { ...value, url: reset(value.url), signingKey: reset(value.signingKey) }
    case 'wecom': return { ...value, url: reset(value.url) }
    case 'telegram': return { ...value, chatId: reset(value.chatId), token: reset(value.token) }
    case 'bark': return { ...value, url: reset(value.url), deviceKey: reset(value.deviceKey) }
    case 'ntfy': return { ...value, url: reset(value.url), topic: reset(value.topic), token: reset(value.token) }
  }
}

export function destinationOrigin(value: NotificationDestination, stored?: NotificationTarget['destination']) {
  if (value.kind === 'telegram') return 'https://api.telegram.org'
  if (value.url.action === 'keep') return stored?.origin
  if (value.url.action !== 'replace') return ''
  const origin = targetOrigin(value.url.value)
  if (!origin) return ''
  const url = new URL(value.url.value)
  switch (value.kind) {
    case 'webhook': return origin
    case 'feishu': return origin === 'https://open.feishu.cn' && !url.href.includes('?') &&
      /^\/open-apis\/bot\/v2\/hook\/[a-zA-Z0-9_-]+$/.test(url.pathname) ? origin : ''
    case 'wecom': return origin === 'https://qyapi.weixin.qq.com' && url.pathname === '/cgi-bin/webhook/send' &&
      /^\?key=[a-zA-Z0-9_-]+$/.test(url.search) ? origin : ''
    case 'bark':
    case 'ntfy': {
      if (url.pathname !== '/' || url.href.includes('?')) return ''
      const publicHost = value.kind === 'ntfy' ? 'ntfy.sh' : 'api.day.app'
      if (url.protocol === 'http:' && url.hostname.replace(/\.+$/, '') === publicHost) return ''
      return origin
    }
  }
}

export function destinationError(value: NotificationDestination, origin?: string) {
  if (value.kind === 'ntfy') {
    if (!origin) return 'externalNotifications.invalidNtfyUrl'
    if (value.topic.action === 'replace') {
      const topic = value.topic.value
      if (!/^[A-Za-z0-9_-]{1,64}$/.test(topic) || ntfyReservedTopics.has(topic)) return 'externalNotifications.invalidTopic'
    }
  }
  if (!origin) return 'externalNotifications.invalidDestination'
  if (value.kind === 'telegram') {
    if (value.chatId.action === 'replace') {
      const id = value.chatId.value
      if (!/^-?[1-9]\d{0,15}$/.test(id) || BigInt(id.replace(/^-/, '')) >= 2n ** 52n) return 'externalNotifications.invalidChat'
    }
    if (value.token.action === 'replace' && !/^[1-9]\d*:[A-Za-z0-9_-]+$/.test(value.token.value)) return 'externalNotifications.invalidBotToken'
  }
  if (value.kind === 'bark' && value.deviceKey.action === 'replace' && /[,\s]/.test(value.deviceKey.value)) {
    return 'externalNotifications.invalidDevice'
  }
  return null
}
