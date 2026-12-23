import { useQuery } from '@tanstack/react-query'
import type { EmailHeaderInsights, EmailOriginInsight, SenderDateInfo } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { t } from '@/i18n'

/**
 * Queries bounded, offline RFC 5322 header insights for a message only when
 * the user expands header details or opens the headers inspector dialog.
 */
export function useEmailHeaderInsights(
  client: MailxClient,
  emailId: string | null | undefined,
  bodyState: string | null | undefined,
  reloadVersion = 0,
  enabled = false,
) {
  const id = emailId ?? ''
  const state = bodyState ?? 'missing'
  return useQuery<EmailHeaderInsights>({
    queryKey: mailKeys.emailHeaders(id, state, reloadVersion),
    queryFn: () => client.getEmailHeaderInsights(id),
    enabled: Boolean(id) && enabled,
  })
}

/** Compact sender local time (`YYYY-MM-DD HH:MM (UTC±HH:MM)`) for expanded card headers. */
export function formatSenderTimeShort(date: SenderDateInfo): string {
  const hhmm = date.senderLocalTime.length >= 16
    ? date.senderLocalTime.slice(0, 16)
    : date.senderLocalTime
  return `${hhmm} (${date.utcOffsetLabel})`
}

/** Concise, non-misleading origin label for the expanded header details grid. */
export function formatDeliveryOriginSummary(origin: EmailOriginInsight): string | null {
  if (origin.kind === 'clientIp' && origin.clientIp) {
    return origin.relayProvider
      ? t('mail:deliveryClientIpViaProvider', { ip: origin.clientIp, provider: origin.relayProvider })
      : t('mail:deliveryClientIp', { ip: origin.clientIp })
  }
  if (origin.kind === 'providerRelay') {
    if (origin.relayProvider) {
      return t('mail:deliveryViaProvider', { provider: origin.relayProvider })
    }
    if (origin.relayHost) {
      return t('mail:deliveryViaHost', { host: origin.relayHost })
    }
  }
  return null
}

/** Formats non-negative elapsed delay between two consecutive `Received` timestamps. */
export function formatHopDelta(previousIso: string | null, currentIso: string | null): string | null {
  if (!previousIso || !currentIso) return null
  const prevMs = Date.parse(previousIso)
  const currMs = Date.parse(currentIso)
  if (!Number.isFinite(prevMs) || !Number.isFinite(currMs)) return null
  const diffSec = Math.round((currMs - prevMs) / 1000)
  if (diffSec < 0) return null
  if (diffSec < 60) return `+${diffSec}s`
  const mins = Math.floor(diffSec / 60)
  const secs = diffSec % 60
  if (mins < 60) return secs > 0 ? `+${mins}m ${secs}s` : `+${mins}m`
  const hours = Math.floor(mins / 60)
  const remMins = mins % 60
  return remMins > 0 ? `+${hours}h ${remMins}m` : `+${hours}h`
}

/**
 * Filters raw RFC 5322 headers by grouping folded continuation lines with their
 * owning header field so searching a field name or value keeps the whole header intact.
 */
export function filterRawHeaders(rawHeaders: string, query: string): string {
  const needle = query.trim().toLowerCase()
  if (!needle) return rawHeaders
  const blocks: string[] = []
  let current: string[] = []
  for (const line of rawHeaders.split('\n')) {
    if ((line.startsWith(' ') || line.startsWith('\t')) && current.length > 0) {
      current.push(line)
    } else {
      if (current.length > 0) blocks.push(current.join('\n'))
      current = [line]
    }
  }
  if (current.length > 0) blocks.push(current.join('\n'))
  return blocks
    .filter((block) => block.toLowerCase().includes(needle))
    .join('\n')
}
