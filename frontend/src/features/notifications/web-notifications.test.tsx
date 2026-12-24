import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, render, waitFor } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Folder, NewMail, SnoozeDue } from '@/generated/accounts'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from './defaults'
import { WebNotificationsSync } from './web-notifications'
import {
  browserNotificationPermission,
  requestBrowserNotificationPermission,
  computeWebBadgeCount,
  formatWebNewMailNotification,
  formatWebSnoozeNotification,
} from './web-notification-model'

const makeFolder = (overrides: Partial<Folder>): Folder => ({
  id: 'f-inbox',
  accountId: 'acc-1',
  parentId: null,
  name: 'INBOX',
  role: 'inbox',
  origin: 'remote',
  selectable: true,
  countsKnown: true,
  unreadCount: 0,
  totalCount: 0,
  archivedCount: 0,
  archivedUnreadCount: 0,
  ...overrides,
})

afterEach(() => {
  document.title = 'MailX'
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('computeWebBadgeCount', () => {
  it('counts only selectable inbox folders with known counts outside excluded accounts', () => {
    const folders = [
      makeFolder({ id: '1', accountId: 'a', role: 'inbox', unreadCount: 4 }),
      makeFolder({ id: '2', accountId: 'b', role: 'inbox', unreadCount: 3 }),
      makeFolder({ id: '3', accountId: 'a', role: 'sent', unreadCount: 9 }),
      makeFolder({ id: '4', accountId: 'c', role: 'inbox', countsKnown: false, unreadCount: 5 }),
      makeFolder({ id: '5', accountId: 'd', role: 'inbox', selectable: false, unreadCount: 2 }),
    ]

    expect(computeWebBadgeCount(folders, DEFAULT_BADGE)).toBe(7)
    expect(computeWebBadgeCount(folders, { enabled: true, excludedAccounts: ['b'] })).toBe(4)
    expect(computeWebBadgeCount(folders, { enabled: false, excludedAccounts: [] })).toBe(0)
  })
})

describe('browser notification permissions', () => {
  afterEach(() => vi.unstubAllGlobals())

  it.each(['granted', 'denied', 'default'] as const)('reads %s on a secure context', async (permission) => {
    vi.stubGlobal('isSecureContext', true)
    const requestPermission = vi.fn().mockResolvedValue('granted')
    vi.stubGlobal('Notification', { permission, requestPermission })
    expect(browserNotificationPermission()).toBe(permission)
    expect(await requestBrowserNotificationPermission()).toBe(permission === 'default' ? 'granted' : permission)
    expect(requestPermission).toHaveBeenCalledTimes(permission === 'default' ? 1 : 0)
  })

  it('distinguishes missing APIs from an insecure context', () => {
    vi.stubGlobal('Notification', undefined)
    vi.stubGlobal('isSecureContext', true)
    expect(browserNotificationPermission()).toBe('unsupported')
    vi.stubGlobal('isSecureContext', false)
    expect(browserNotificationPermission()).toBe('insecure')
  })
})

describe('formatWebNewMailNotification', () => {
  const sampleMail: NewMail = {
    accountId: 'acc-1',
    accountName: 'Work',
    count: 1,
    messages: [
      {
        emailId: 'email-1',
        from: { name: 'Bob', address: 'bob@example.com' },
        subject: 'Quarterly review',
        receivedAt: '2026-12-20T10:00:00Z',
        isPriority: true,
        inMainList: true,
      },
    ],
  }

  it('respects enabled, mutedAccounts, mutedSenders, scope, and showPreview', () => {
    expect(formatWebNewMailNotification(sampleMail, { ...DEFAULT_NOTIFICATIONS, enabled: false })).toBeNull()
    expect(
      formatWebNewMailNotification(sampleMail, { ...DEFAULT_NOTIFICATIONS, mutedAccounts: ['acc-1'] }),
    ).toBeNull()
    expect(
      formatWebNewMailNotification(sampleMail, { ...DEFAULT_NOTIFICATIONS, mutedSenders: ['BOB@example.com'] }),
    ).toBeNull()
    expect(
      formatWebNewMailNotification(
        {
          ...sampleMail,
          messages: [{ ...sampleMail.messages[0]!, isPriority: false }],
        },
        { ...DEFAULT_NOTIFICATIONS, scope: 'priorityOnly', priorityOnly: true },
      ),
    ).toBeNull()

    const detailed = formatWebNewMailNotification(sampleMail, DEFAULT_NOTIFICATIONS)
    expect(detailed).toEqual({
      title: 'Bob · Work',
      body: 'Quarterly review',
      tag: 'mailx-mail-email-1',
      open: { accountId: 'acc-1', emailId: 'email-1' },
    })

    const hidden = formatWebNewMailNotification(sampleMail, {
      ...DEFAULT_NOTIFICATIONS,
      showPreview: false,
    })
    expect(hidden).toEqual({
      title: 'Work',
      body: '1 封新邮件',
      tag: 'mailx-mail-email-1',
      open: { accountId: 'acc-1', emailId: 'email-1' },
    })
  })

  it('summarizes multiple arrivals with deduplicated senders', () => {
    const batch: NewMail = {
      accountId: 'acc-1',
      accountName: 'Work',
      count: 2,
      messages: [
        {
          emailId: 'e-1',
          from: { name: 'Alice', address: 'alice@example.com' },
          subject: 'First',
          receivedAt: '2026-12-20T10:00:00Z',
          inMainList: true,
        },
        {
          emailId: 'e-2',
          from: { name: 'Bob', address: 'bob@example.com' },
          subject: 'Second',
          receivedAt: '2026-12-20T09:59:00Z',
          inMainList: true,
        },
      ],
    }

    const result = formatWebNewMailNotification(batch, DEFAULT_NOTIFICATIONS)
    expect(result?.title).toBe('Work')
    expect(result?.body).toBe('2 封新邮件，来自 Alice、Bob')
    expect(result?.open).toEqual({ accountId: 'acc-1', emailId: null })
  })
})

describe('formatWebSnoozeNotification', () => {
  it('formats a single awakened snooze message and respects showPreview', () => {
    const due: SnoozeDue = {
      count: 1,
      items: [
        {
          emailId: 'em-snooze',
          accountId: 'acc-1',
          accountName: 'Work',
          from: { name: 'Carol', address: 'carol@example.com' },
          subject: 'Follow up',
          isPriority: false,
        },
      ],
    }

    expect(formatWebSnoozeNotification(due, DEFAULT_NOTIFICATIONS)).toEqual({
      title: '延后提醒',
      body: 'Carol：Follow up',
      tag: 'mailx-snooze-em-snooze',
      open: { accountId: 'acc-1', emailId: 'em-snooze' },
    })
    expect(
      formatWebSnoozeNotification(due, { ...DEFAULT_NOTIFICATIONS, showPreview: false })?.body,
    ).toBe('有 1 封延后邮件已到期')
  })
})

describe('WebNotificationsSync', () => {
  it('syncs unread count to document.title and delivers snooze browser notifications', async () => {
    const account = exampleAccount({ id: 'acc-1' })
    const client = testClient([account])
    client.listFolders.mockResolvedValue([
      makeFolder({ id: 'inbox-1', accountId: 'acc-1', unreadCount: 5 }),
    ])
    let snoozeListener: ((due: SnoozeDue) => void) | undefined
    client.onSnoozeDue.mockImplementation((listener) => {
      snoozeListener = listener
      return () => undefined
    })

    const created: Array<{ title: string; options?: NotificationOptions; close: ReturnType<typeof vi.fn> }> = []
    class FakeNotification {
      static permission: NotificationPermission = 'granted'
      static requestPermission = vi.fn(async () => 'granted' as NotificationPermission)
      onclick: (() => void) | null = null
      close = vi.fn()
      constructor(title: string, options?: NotificationOptions) {
        created.push({ title, options, close: this.close })
      }
    }
    vi.stubGlobal('Notification', FakeNotification)
    vi.spyOn(document, 'hasFocus').mockReturnValue(false)

    const { unmount } = render(<WebNotificationsSync client={client} />)
    await waitFor(() => expect(document.title).toBe('(5) MailX'))

    act(() => {
      snoozeListener?.({
        count: 1,
        items: [
          {
            emailId: 'em-1',
            accountId: 'acc-1',
            accountName: account.displayName,
            from: { name: 'Dana', address: 'dana@example.com' },
            subject: 'Reminder',
            isPriority: true,
          },
        ],
      })
    })

    expect(created).toHaveLength(1)
    expect(created[0]?.title).toBe('延后提醒')
    expect(created[0]?.options?.body).toBe('Dana：Reminder')

    unmount()
    expect(document.title).toBe('MailX')
  })
})
