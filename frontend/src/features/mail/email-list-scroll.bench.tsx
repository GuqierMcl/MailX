import { act } from 'react'
import { DragDropProvider } from '@dnd-kit/react'
import { describe, expect, test } from 'vitest'
import { fireEvent, render } from '@/test/render'
import { testViewport } from '@/test/viewport'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { Account, EmailSummary, MailTag } from '@/generated/accounts'
import { EmailList } from './email-list'
import type { VerificationCodes } from './use-verification-codes'

const EMAIL_COUNT = 5_000
const BASE_NOW_MS = new Date('2026-12-30T12:00:00.000Z').getTime()

function buildAccounts(): Account[] {
  const mk = (id: string, displayName: string, emailAddress: string, color: string): Account => ({
    id,
    revision: 1,
    displayName,
    color,
    senderName: displayName,
    useProviderIcon: false,
    syncWindow: null,
    syncInterval: null,
    offlineWindow: null,
    emailAddress,
    providerId: null,
    mailboxSourceId: `src-${id}`,
    authentication: { kind: 'local' },
    route: { kind: 'direct' },
    routeRevision: 1,
    defaultRouteRevision: 1,
    connectionStatus: 'unverified',
    createdAt: '2026-01-01T00:00:00.000Z',
    updatedAt: '2026-01-01T00:00:00.000Z',
    imap: { host: 'imap.example.test', port: 993, tls: 'implicit', username: emailAddress },
    smtp: { host: 'smtp.example.test', port: 465, tls: 'implicit', username: emailAddress },
  })
  return [
    mk('acc-work', 'Work', 'alex@work.example', '#2563eb'),
    mk('acc-personal', 'Personal', 'alex@personal.example', '#16a34a'),
    mk('acc-oss', 'Open Source', 'alex@oss.example', '#d97706'),
  ]
}

function buildTags(): { tags: MailTag[]; tagsById: ReadonlyMap<string, MailTag> } {
  const tags: MailTag[] = [
    { id: 'tag-1', name: 'Urgent', color: '#ef4444', sortOrder: 0, totalCount: 400, unreadCount: 50, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-2', name: 'Finance', color: '#10b981', sortOrder: 1, totalCount: 300, unreadCount: 20, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-3', name: 'Design', color: '#8b5cf6', sortOrder: 2, totalCount: 250, unreadCount: 15, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-4', name: 'Infra', color: '#f59e0b', sortOrder: 3, totalCount: 200, unreadCount: 10, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-5', name: 'Legal', color: '#06b6d4', sortOrder: 4, totalCount: 150, unreadCount: 5, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
    { id: 'tag-6', name: 'Receipts', color: '#ec4899', sortOrder: 5, totalCount: 500, unreadCount: 0, createdAt: '2026-01-01T00:00:00.000Z', updatedAt: '2026-01-01T00:00:00.000Z' },
  ]
  return { tags, tagsById: new Map(tags.map((item) => [item.id, item])) }
}

const SENDERS = [
  { name: 'GitHub', address: 'notifications@github.com' },
  { name: 'Linear', address: 'updates@linear.app' },
  { name: 'Alice Chen', address: 'alice.chen@work.example' },
  { name: 'Bob Zhang', address: 'bob.zhang@work.example' },
  { name: 'Stripe Billing', address: 'billing@stripe.com' },
  { name: 'Cloudflare', address: 'noreply@cloudflare.com' },
  { name: 'Figma', address: 'comments@figma.com' },
  { name: 'Carol Lin', address: 'carol@oss.example' },
]

function buildEmails(accounts: Account[], tags: MailTag[]): EmailSummary[] {
  const result: EmailSummary[] = new Array(EMAIL_COUNT)
  for (let i = 0; i < EMAIL_COUNT; i += 1) {
    const account = accounts[i % accounts.length]!
    const sender = SENDERS[i % SENDERS.length]!
    // Spread across today, yesterday, this week, last week, and earlier buckets.
    const offsetMinutes = i < 40
      ? i * 10
      : i < 120
        ? 24 * 60 + (i - 40) * 12
        : i < 320
          ? 72 * 60 + (i - 120) * 20
          : i < 700
            ? 9 * 24 * 60 + (i - 320) * 25
            : 21 * 24 * 60 + (i - 700) * 45
    const receivedAt = new Date(BASE_NOW_MS - offsetMinutes * 60_000).toISOString()
    const isThread = i % 7 === 0
    const isSenderGroup = !isThread && i % 29 === 0
    const tagIds = i % 4 === 0 ? [tags[i % tags.length]!.id] : i % 11 === 0 ? [tags[i % tags.length]!.id, tags[(i + 2) % tags.length]!.id] : undefined
    result[i] = {
      id: `bench-mail-${i}`,
      accountId: account.id,
      folderId: `inbox-${account.id}`,
      subject: `Quarterly sync & deployment checklist #${i} — follow-up notes`,
      from: sender,
      to: { addresses: [{ name: account.displayName, address: account.emailAddress }], total: 1 },
      receivedAt,
      preview: `Preview snippet for message #${i}: reviewing latency budgets, migration safety, and rollout timeline across desktop and web builds.`,
      isRead: i % 3 !== 0,
      isStarred: i % 13 === 0,
      isPriority: i % 17 === 0,
      isReplied: i % 9 === 0,
      hasAttachment: i % 5 === 0,
      bodyState: i % 2 === 0 ? 'ready' : 'missing',
      previewState: 'ready',
      offlineState: i % 2 === 0 ? 'offlineReady' : 'headersOnly',
      pendingChanges: false,
      matchSnippet: null,
      localOnly: false,
      archived: false,
      tagIds,
      senderGroup: isSenderGroup
        ? { address: sender.address, displayName: sender.name, total: 8, unread: i % 2 === 0 ? 2 : 0 }
        : null,
      threadGroup: isThread
        ? {
            conversationId: `conv-${i}`,
            total: 4,
            unread: i % 2 === 0 ? 1 : 0,
            participantCount: 3,
            participants: [
              { name: sender.name, address: sender.address, isSelf: false, hasUnread: i % 2 === 0 },
              { name: account.displayName, address: account.emailAddress, isSelf: true, hasUnread: false },
            ],
            members: [
              { id: `bench-mail-${i}`, accountId: account.id, folderId: `inbox-${account.id}`, isRead: i % 2 !== 0, isStarred: false, archived: false, localOnly: false },
            ],
          }
        : undefined,
    }
  }
  return result
}

const noop = () => undefined
const alwaysTrue = () => true
const accounts = buildAccounts()
const { tags, tagsById } = buildTags()
const emails = buildEmails(accounts, tags)
const swipe = { swipeLeft: 'delete' as const, swipeRight: 'read' as const, onReaderAction: noop }
const verification: VerificationCodes = {
  status: () => undefined,
  requestVisible: noop,
  copy: async () => undefined,
  busy: () => false,
  copied: () => false,
}

function mountBenchList() {
  ;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true
  testViewport.height = 680
  render(
    <TooltipProvider>
      <DragDropProvider>
        <EmailList
          title="全部收件箱"
          emails={emails}
          accounts={accounts}
          loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false}
          loadingMore={false}
          refreshing={false}
          stale={false}
          loadMoreError={null}
          error={null}
          filter="all"
          search=""
          selectedId={emails[0]!.id}
          listDensity="default"
          listDividers
          showOfflineMarker
          previewLines="two"
          mailboxLabel="name"
          tagIndicator="dotAndName"
          groupByDate
          weekStartsOn="monday"
          tags={tags}
          tagsById={tagsById}
          swipe={swipe}
          verification={verification}
          onWarmBody={noop}
          onPrefetchEmail={noop}
          onFlag={noop}
          onArchive={noop}
          canArchive={alwaysTrue}
          onDelete={noop}
          onFilterChange={noop}
          onSelect={noop}
          onLoadMore={noop}
        />
      </DragDropProvider>
    </TooltipProvider>,
  )
  const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!
  const listEl = document.querySelector<HTMLElement>('[role="list"]')!
  return { viewport, listEl }
}

describe('EmailList 5,000-row virtualized scroll hot path', () => {
  test('step-scroll 24 rows with stationary pointer hover', { timeout: 60_000 }, async ({ bench }) => {
    const { viewport, listEl } = mountBenchList()
    let stepCursor = 0

    // Sanity check: confirm scroll actually updates the virtualized window before measuring.
    act(() => {
      viewport.scrollTop = 90_000
      viewport.dispatchEvent(new Event('scroll'))
    })
    expect(listEl.textContent).not.toContain('#1 —')
    expect(listEl.textContent).toContain('#950 —')
    act(() => {
      viewport.scrollTop = 0
      viewport.dispatchEvent(new Event('scroll'))
    })

    await bench('step-scroll 24 rows + hover', () => {
      let previousRow: HTMLElement | null = null
      for (let step = 0; step < 24; step += 1) {
        stepCursor = (stepCursor + 78) % 360_000
        act(() => {
          viewport.scrollTop = stepCursor
          viewport.dispatchEvent(new Event('scroll'))
        })
        const rows = listEl.querySelectorAll<HTMLElement>('[role="listitem"]')
        const midRow = rows[Math.floor(rows.length / 2)] ?? null
        if (midRow && midRow !== previousRow) {
          act(() => {
            if (previousRow?.isConnected) fireEvent.mouseLeave(previousRow)
            fireEvent.mouseEnter(midRow, { clientX: 200, clientY: 320 })
          })
          previousRow = midRow
        }
      }
    }).run({ iterations: 20, warmupIterations: 3, time: 0 })
  })

  test('jump-scroll 8 full-viewport jumps across 5,000 emails', { timeout: 60_000 }, async ({ bench }) => {
    const { viewport, listEl } = mountBenchList()
    const offsets = [4_000, 18_000, 45_000, 90_000, 150_000, 220_000, 310_000, 0]

    // Sanity check: confirm jump updates the virtualized window.
    act(() => {
      viewport.scrollTop = 90_000
      viewport.dispatchEvent(new Event('scroll'))
    })
    expect(listEl.textContent).not.toContain('#1 —')
    expect(listEl.textContent).toContain('#950 —')
    act(() => {
      viewport.scrollTop = 0
      viewport.dispatchEvent(new Event('scroll'))
    })

    await bench('jump-scroll 8 viewport jumps', () => {
      for (const offset of offsets) {
        act(() => {
          viewport.scrollTop = offset
          viewport.dispatchEvent(new Event('scroll'))
        })
      }
    }).run({ iterations: 20, warmupIterations: 3, time: 0 })
  })
})
