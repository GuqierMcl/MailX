import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

// Each add-on hook can be made to throw while the workbench renders it.
const broken = vi.hoisted(() => ({ translation: false, summary: false, verification: false, actionItems: false }))
vi.mock('./translation/use-email-translation', async (load) => {
  const actual = await load<typeof import('./translation/use-email-translation')>()
  return { ...actual, useEmailTranslation: (...args: Parameters<typeof actual.useEmailTranslation>) => {
    if (broken.translation) throw new Error('translation bug')
    return actual.useEmailTranslation(...args)
  } }
})
vi.mock('./summary/use-email-summary', async (load) => {
  const actual = await load<typeof import('./summary/use-email-summary')>()
  return { ...actual, useEmailSummary: (...args: Parameters<typeof actual.useEmailSummary>) => {
    if (broken.summary) throw new Error('summary bug')
    return actual.useEmailSummary(...args)
  } }
})
vi.mock('./action-items/use-email-action-items', async (load) => {
  const actual = await load<typeof import('./action-items/use-email-action-items')>()
  return { ...actual, useEmailActionItems: (...args: Parameters<typeof actual.useEmailActionItems>) => {
    if (broken.actionItems) throw new Error('action items bug')
    return actual.useEmailActionItems(...args)
  } }
})
vi.mock('./use-verification-codes', async (load) => {
  const actual = await load<typeof import('./use-verification-codes')>()
  return { ...actual, useVerificationCodes: (...args: Parameters<typeof actual.useVerificationCodes>) => {
    if (broken.verification) throw new Error('verification bug')
    return actual.useVerificationCodes(...args)
  } }
})

const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
}
const summary: EmailSummary = {
  senderGroup: null,
  id: 'birthday', accountId: account.id, folderId: inbox.id, subject: '生日快乐', preview: '',
  from: { name: null, address: 'sender@example.com' }, receivedAt: '2026-11-29T07:58:31.000Z',
  isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', pendingChanges: false, matchSnippet: null,
  to: { addresses: [], total: 0 }, localOnly: false, archived: false,
}
const detail: EmailDetail = {
  summary, to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, bodyFailure: null,
  body: { text: '今天(11月22日)是你的生日', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
}
const page: EmailPage = {
  items: [summary], nextCursor: null,
  coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: '2026-09-18', syncedBefore: null, windowCapped: false, historyReachedEnd: false },
}

function setup() {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
  client.listEmails.mockResolvedValue(page)
  client.getEmail.mockResolvedValue(detail)
  return client
}

describe('reader add-ons whose hooks fail', () => {
  beforeEach(() => { vi.spyOn(console, 'error').mockImplementation(() => undefined) })
  afterEach(() => {
    Object.assign(broken, { translation: false, summary: false, verification: false, actionItems: false })
    vi.restoreAllMocks()
  })

  it('leave the list and the opened email readable, and log which ones failed', async () => {
    Object.assign(broken, { translation: true, summary: true, verification: true, actionItems: true })
    const client = setup()
    render(withTitleBar(<Workbench client={client} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByRole('heading', { level: 2, name: '生日快乐' })).toBeInTheDocument()
    expect(screen.getByText('今天(11月22日)是你的生日')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
    expect(screen.queryByText('界面出错了')).not.toBeInTheDocument()
    expect(screen.queryByText('这封邮件没能显示出来')).not.toBeInTheDocument()
    await waitFor(() => {
      for (const area of ['translation', 'summary', 'verificationCode', 'actionItems']) expect(client.reportUiFailure).toHaveBeenCalledWith(area)
    })
  })

  it('report nothing while they work', async () => {
    const client = setup()
    render(withTitleBar(<Workbench client={client} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByText('今天(11月22日)是你的生日')).toBeInTheDocument()
    expect(client.reportUiFailure).not.toHaveBeenCalled()
  })
})
