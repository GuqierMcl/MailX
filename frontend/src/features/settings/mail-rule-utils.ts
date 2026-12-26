import type { Account } from '@/generated/accounts'

/** Prefill payload passed when launching rule creation from an existing message or tag. */
export interface MailRulePrefill {
  accountId?: string | null
  senderAddress?: string
  senderName?: string | null
  subjectSuggestion?: string | null
  addTagIds?: string[]
  nameSuggestion?: string | null
}

/** Strips common reply/forward prefixes to produce a clean subject keyword suggestion. */
export function normalizeRuleSubject(subject: string): string {
  let current = subject.trim()
  const prefix = /^(?:(?:re|fwd|fw|回复|转发|答复)\s*[:：]\s*)+/i
  while (prefix.test(current)) {
    current = current.replace(prefix, '').trim()
  }
  return current
}

export function isLocalContainerAccount(account: Account): boolean {
  return 'backend' in account && account.backend === 'local'
}

export function isPop3Account(account: Account): boolean {
  return 'backend' in account && account.backend === 'pop3'
}
