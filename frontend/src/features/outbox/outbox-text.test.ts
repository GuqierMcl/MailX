import { afterEach, describe, expect, it } from 'vitest'
import { i18n } from '@/i18n'
import type { OutboxItem } from '@/generated/accounts'
import { heldReason, recipientsPreview, reasonText, STATE_LABELS } from './outbox-text'

afterEach(() => { void i18n.changeLanguage('zh-CN') })

describe('outbox display text', () => {
  it('resolves states and failure reasons at use time after a language change', async () => {
    expect(STATE_LABELS.queued).toBe('等待发送')
    await i18n.changeLanguage('en')
    expect(STATE_LABELS.queued).toBe('Waiting to send')
    expect(reasonText('network')).toBe('The network connection was interrupted')
    expect(reasonText('certificate')).toBe('The sending server’s certificate can’t be verified. Check the connection in account settings')
    expect(reasonText('authorizationRequired')).toBe('Your mailbox sign-in has expired. Sign in again in account settings and sending will continue automatically')
    expect(reasonText('authorizationUnavailable')).toBe("Can't confirm your mailbox sign-in right now. Sending will continue automatically")
    expect(reasonText('signInRequired')).toBe('Your mailbox sign-in has expired. Sign in again in account settings, then send again')
    expect(reasonText('providerPolicy')).toBe('Your organization has turned off this sign-in method for this mailbox. Ask your administrator to allow IMAP / SMTP access.')
    expect(reasonText('constructor')).toBe('Send failed')
    expect(reasonText(null)).toBe('Unknown reason')
  })

  it('gives a held reason only for a queued message with an error and no retry time', async () => {
    await i18n.changeLanguage('en')
    const queued = { state: 'queued', nextAttemptAt: null, error: null } as OutboxItem
    const blocked = { reason: 'authorizationUnavailable', smtpCode: null, text: null, rejected: [] }
    expect(heldReason(queued)).toBeNull()
    expect(heldReason({ ...queued, error: blocked })).toBe("Can't confirm your mailbox sign-in right now. Sending will continue automatically")
    expect(heldReason({ ...queued, error: blocked, nextAttemptAt: '2026-10-23T12:00:30.000Z' })).toBeNull()
    expect(heldReason({ ...queued, error: blocked, state: 'failed' })).toBeNull()
  })

  it('translates recipient count text while keeping names and their existing separator', async () => {
    await i18n.changeLanguage('en')
    expect(recipientsPreview({ recipients: ['林薇', 'a@example.org'], recipientCount: 5 }))
      .toBe('林薇、a@example.org and others (5 recipients)')
    expect(recipientsPreview({ recipients: ['{{name}}'], recipientCount: 1 })).toBe('{{name}}')
  })
})
