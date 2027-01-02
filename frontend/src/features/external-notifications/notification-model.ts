import type { NotificationKind, NotificationTemplate } from '@/features/web-auth/notification-api'
import { authErrorKey } from '@/features/web-auth/auth-errors'
import { WebAuthApiError } from '@/features/web-auth/auth-api'

const placeholder = '{{count}}'
const encoder = new TextEncoder()

export function templatePreview({ title, text }: NotificationTemplate, test = false) {
  return {
    title: (test ? '[Test] ' : '') + title.replaceAll(placeholder, '2'),
    text: text.replaceAll(placeholder, '2'),
  }
}

export function validTemplate(template: NotificationTemplate) {
  const { title, text } = template
  if (!title.trim() || !text.trim() || /\p{Cc}/u.test(title) || /\p{Cc}/u.test(text.replaceAll('\n', ''))) return false
  if ([title, text].some(value => /[{}]/.test(value.replaceAll(placeholder, '')))) return false
  // The count always shortens the template. Only the test prefix can add bytes.
  return encoder.encode(title).length <= 256 && encoder.encode(text).length <= 4096 &&
    encoder.encode(templatePreview(template, true).title).length <= 256
}

// The gateway's APS envelope adds 111 bytes before the two escaped strings.
// Match Go's encoding/json treatment of HTML and JavaScript line separators.
function barkAlertBytes(value: string) {
  const escaped = JSON.stringify(value).replace(/[<>&\u2028\u2029]/gu, '\\u0000')
  return encoder.encode(escaped).length - 2
}

function mobileTemplateError(template: NotificationTemplate, kind: 'bark' | 'ntfy', topic?: string) {
  const largest = {
    title: template.title.replaceAll(placeholder, '500'),
    text: template.text.replaceAll(placeholder, '500'),
  }
  for (const { title, text } of [templatePreview(template, true), largest]) {
    if (kind === 'bark') {
      if (111 + barkAlertBytes(title) + barkAlertBytes(text) > 4096) return 'externalNotifications.barkLength'
    } else {
      // A stored topic stays secret. Check the minimum here and the actual topic on the server.
      const body = JSON.stringify({ topic: topic || 'x', title, message: text })
      if (encoder.encode(body).length > 8192) return 'externalNotifications.ntfyLength'
    }
  }
  return null
}

export function templateError(template: NotificationTemplate, kind: NotificationKind, topic?: string) {
  if (!validTemplate(template)) return 'externalNotifications.invalidTemplate'
  if (kind === 'webhook') return null
  if (kind === 'bark' || kind === 'ntfy') return mobileTemplateError(template, kind, topic)
  const message = template.title + '\n' + template.text
  if ((kind === 'wecom' || kind === 'feishu') && /<at[ >\n]|<@|@(?:all|everyone|所有人|全体成员)/i.test(message)) {
    return 'externalNotifications.mentions'
  }
  const test = '[Test] ' + message.replaceAll(placeholder, '2')
  const largest = message.replaceAll(placeholder, '500')
  if (kind === 'wecom' && [test, largest].some(text => encoder.encode(text).length > 2048)) return 'externalNotifications.wecomLength'
  if (kind === 'telegram' && [test, largest].some(text => [...text].length > 4096)) return 'externalNotifications.telegramLength'
  return null
}

export function targetOrigin(value: string) {
  if (!/^https?:\/\/[^/?#@]+(?:[/?]|$)/i.test(value) || /[\s\p{Cc}\\#]/u.test(value)) return ''
  try {
    const url = new URL(value)
    return url.port === '0' ? '' : url.origin
  } catch {
    return ''
  }
}

const results = [
  'accepted', 'notSent', 'rateLimited', 'redirect', 'blocked', 'forbidden', 'rejected',
  'unknown', 'cancelled', 'network', 'certificate', 'reset', 'settings', 'configuration', 'credentials', 'payloadTooLarge', 'proxyPassword',
  'feishuKeyword', 'feishuIp', 'feishuSignature', 'wecomGroup', 'wecomRemoved', 'wecomDisabled', 'telegramMigration', 'barkDevice',
] as const

export function httpWarningKey(kind: NotificationKind) {
  if (kind === 'bark') return 'externalNotifications.barkHttp'
  if (kind === 'ntfy') return 'externalNotifications.ntfyHttp'
  return 'externalNotifications.httpWarning'
}

export function resultKey(result: string | null, kind?: NotificationKind) {
  if (kind === 'ntfy') {
    if (result === 'accepted') return 'externalNotifications.results.ntfyAccepted'
    if (result === 'forbidden' || result === 'rejected') return 'externalNotifications.results.ntfyRejected'
  }
  const key = results.find(candidate => candidate === result) ?? 'unknown'
  return `externalNotifications.results.${key}` as const
}

export function notificationError(error: unknown) {
  if (error instanceof WebAuthApiError) {
    if (error.code === 'revision_conflict') return 'externalNotifications.conflict'
    if (error.code === 'transport' || error.code === 'request_failed') return 'externalNotifications.unconfirmed'
    if (error.code === 'validation') {
      switch (error.field) {
        case 'name': return 'externalNotifications.invalidName'
        case 'chatId': return 'externalNotifications.invalidChat'
        case 'deviceKey': return 'externalNotifications.invalidDevice'
        case 'topic': return 'externalNotifications.invalidTopic'
        case 'url':
        case 'signingKey':
        case 'token':
        case 'destination': return 'externalNotifications.invalidDestination'
        case 'targets': return 'externalNotifications.tooMany'
        case 'sources': return 'externalNotifications.invalidSources'
        case 'template': return 'externalNotifications.invalidTemplate'
        case 'barkPayload': return 'externalNotifications.barkLength'
        case 'ntfyPayload': return 'externalNotifications.ntfyLength'
        case 'confirmHttp': return 'externalNotifications.confirmHttp'
      }
    }
  }
  return authErrorKey(error, 'security')
}

export type NotificationError = ReturnType<typeof notificationError> | 'externalNotifications.readFailed' | 'externalNotifications.unavailable'
