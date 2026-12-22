import type { ErrorCode } from '@/generated/accounts'

const SETTINGS_ERRORS: ReadonlySet<ErrorCode> = new Set([
  'aiNotConfigured',
  'aiKeyRejected',
  'aiQuotaExceeded',
  'aiModelNotFound',
  'aiProxy',
  'aiToolsUnsupported',
  'assistantDisabled',
])

/** True when resolving the failure requires checking or switching AI settings. */
export function needsAiSettings(code: ErrorCode | null | undefined): boolean {
  return Boolean(code && SETTINGS_ERRORS.has(code))
}

/** True when a fixed one-shot card (briefing, summary, compose) should point to AI settings instead of retrying. */
export function cardErrorNeedsSettings(code: ErrorCode | null | undefined): boolean {
  return needsAiSettings(code) || code === 'aiContextTooLong'
}

/** Primary quiet inline recovery action for a failed chat turn. */
export function chatFailureAction(code: ErrorCode | null | undefined): 'newChat' | 'settings' | 'retry' {
  if (code === 'assistantContextFull' || code === 'aiContextTooLong') return 'newChat'
  if (needsAiSettings(code)) return 'settings'
  return 'retry'
}
