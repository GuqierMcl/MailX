import { cachedDateTimeFormat } from '@/features/mail/format'
import { i18n, t } from '@/i18n'

// Task history may contain several runs in the same minute.
export function backupTime(value: string) {
  const instant = new Date(value)
  if (!Number.isFinite(instant.valueOf())) return t('mail:backup.unknownTime')
  return cachedDateTimeFormat(i18n.resolvedLanguage ?? i18n.language, 'backupTime', {
    year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
  }).format(instant)
}

export function dayBoundary(value: string, next = false): string | undefined {
  if (!value) return undefined
  const date = new Date(value + 'T00:00:00')
  if (!Number.isFinite(date.valueOf())) return undefined
  if (next) date.setDate(date.getDate() + 1)
  return date.toISOString()
}
