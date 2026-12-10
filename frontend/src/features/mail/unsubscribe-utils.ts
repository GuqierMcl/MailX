import type { EmailUnsubscribe } from '@/generated/accounts'
import { parseMailtoUrl } from './mailto'

export type WebUnsubscribeTarget = {
  url: string
  host: string
  isHttp: boolean
}

export type MailtoUnsubscribeTarget = {
  url: string
  recipient: string
  subject: string
}

export type DescribedUnsubscribe = {
  primary: 'web' | 'mailto'
  web: WebUnsubscribeTarget | null
  mailto: MailtoUnsubscribeTarget | null
}

function parseWebTarget(raw: string | null | undefined): WebUnsubscribeTarget | null {
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  if (!trimmed) return null
  try {
    const parsed = new URL(trimmed)
    if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') return null
    if (!parsed.hostname || parsed.username || parsed.password) return null
    return {
      url: parsed.toString(),
      host: parsed.hostname,
      isHttp: parsed.protocol === 'http:',
    }
  } catch {
    return null
  }
}

function parseMailtoTarget(raw: string | null | undefined): MailtoUnsubscribeTarget | null {
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  if (!trimmed) return null
  const prefill = parseMailtoUrl(trimmed)
  const recipient = prefill?.to?.[0]?.address?.trim()
  if (!prefill || !recipient) return null
  return {
    url: trimmed,
    recipient,
    subject: prefill.subject?.trim() ?? '',
  }
}

/**
 * Re-validates an email's `unsubscribe` metadata into display-ready targets.
 * Prefers `https://` web links over `mailto:`, and `mailto:` over unencrypted `http://`.
 * Never throws; malformed inputs return `null`.
 */
export function describeUnsubscribe(
  unsubscribe: EmailUnsubscribe | null | undefined,
): DescribedUnsubscribe | null {
  if (!unsubscribe) return null
  const web = parseWebTarget(unsubscribe.webUrl)
  const mailto = parseMailtoTarget(unsubscribe.mailtoUrl)
  if (!web && !mailto) return null

  let primary: 'web' | 'mailto'
  if (web && !web.isHttp) {
    primary = 'web'
  } else if (mailto) {
    primary = 'mailto'
  } else {
    primary = 'web'
  }
  return { primary, web, mailto }
}
