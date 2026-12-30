import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { withTitleBar } from '@/test/title-bar'
import { ExportHost } from '@/features/attachment-export/actions'
import { Workbench } from './workbench'

// Each add-on hook can be made to throw while the workbench renders it.
const broken = vi.hoisted(() => ({ exportSettings: false, submission: false, translation: false, summary: false, verification: false, actionItems: false, contextInspector: false }))
vi.mock('@/features/attachment-export/api', async load => {
  const actual = await load<typeof import('@/features/attachment-export/api')>()
  return { ...actual, useExportSettings: () => {
    if (broken.exportSettings) throw new Error('export settings bug')
    return actual.useExportSettings()
  } }
})
vi.mock('@/features/attachment-export/use-submission', async load => {
  const actual = await load<typeof import('@/features/attachment-export/use-submission')>()
  return { ...actual, useSubmission: (...args: Parameters<typeof actual.useSubmission>) => {
    if (broken.submission) throw new Error('export submission bug')
    return actual.useSubmission(...args)
  } }
})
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
vi.mock('./context-inspector', async (load) => {
  const actual = await load<typeof import('./context-inspector')>()
  return { ...actual, ContextInspector: (props: Parameters<typeof actual.ContextInspector>[0]) => {
    if (broken.contextInspector) throw new Error('context inspector bug')
    return actual.ContextInspector(props)
  } }
})

const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}
const summary: EmailSummary = {
  senderGroup: null,
  id: 'birthday', accountId: account.id, folderId: inbox.id, subject: '生日快乐', preview: '',
  from: { name: null, address: 'sender@example.com' }, receivedAt: '2026-11-29T07:58:31.000Z',
  isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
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
    Object.assign(broken, { exportSettings: false, submission: false, translation: false, summary: false, verification: false, actionItems: false, contextInspector: false })
    vi.restoreAllMocks()
  })

  it.each(['exportSettings', 'submission'] as const)('keeps the message and download working when %s throws', async hook => {
    broken[hook] = true
    const client = setup()
    const message = { ...summary, hasAttachment: true }
    client.listEmails.mockResolvedValue({ ...page, items: [message] })
    client.getEmail.mockResolvedValue({ ...detail, summary: message, attachments: [
      { id: 'birthday:1', filename: 'document.pdf', size: 123, isInline: false, mimeType: 'application/pdf' },
    ] })
    client.saveAttachment.mockResolvedValue({ status: 'downloaded' })
    render(withTitleBar(<ExportHost client={client}><Workbench client={client} /></ExportHost>))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByRole('heading', { level: 2, name: '生日快乐' })).toBeVisible()
    expect(screen.getByText('今天(11月22日)是你的生日')).toBeVisible()
    expect(screen.getByRole('button', { name: '回复' })).toBeEnabled()
    await userEvent.click(screen.getByRole('button', { name: '保存附件 document.pdf' }))
    expect(client.saveAttachment).toHaveBeenCalledWith('birthday', 'birthday:1')
    expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane')
    for (const call of client.reportUiFailure.mock.calls) expect(call).toEqual(['readingPane'])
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

  it.each(['summary', 'aiTranslate'] as const)('runs a swiped %s on the targeted message and preserves its reader on failure', async (action) => {
    const client = setup()
    const { settings } = await client.getSettings()
    const connection = { id: 'c1', providerId: 'openai', name: 'Test', protocol: 'openaiCompatible' as const,
      baseUrl: 'https://example.test/v1', useProxy: false, hasKey: true }
    client.aiState.mockResolvedValue({ connections: [connection], defaultModel: { connectionId: 'c1', modelId: 'model', name: 'Model', contextLength: null, outputLength: null },
      translationModel: null, route: { kind: 'direct' }, proxyPasswordSet: false })
    await client.updateSettings({ mail: { ...settings.mail, swipeRight: action },
      translation: { ...settings.translation, provider: 'ai', consentedProvider: 'ai', consentedAi: { connectionId: connection.id, baseUrl: connection.baseUrl } } })
    const other = { ...summary, id: 'other', subject: '另一封邮件' }
    client.listEmails.mockResolvedValue({ ...page, items: [other, summary] })
    client.getEmail.mockImplementation(async (id) => ({ ...detail, summary: id === other.id ? other : summary,
      body: { ...detail.body!, hasHtml: action === 'aiTranslate' } }))
    client.assistantStart.mockRejectedValue(new Error('service unavailable'))
    client.translateEmail.mockRejectedValue(new Error('service unavailable'))
    render(withTitleBar(<Workbench client={client} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getByText(other.subject))
    expect(await screen.findByRole('heading', { name: other.subject })).toBeInTheDocument()
    fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase: 'begin' } }))
    fireEvent.wheel(within(list).getByText(summary.subject), { deltaX: -130, cancelable: true })
    fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase: 'end' } }))
    expect(await screen.findByRole('heading', { name: summary.subject })).toBeInTheDocument()
    if (action === 'summary') {
      await waitFor(() => expect(client.assistantStart).toHaveBeenCalledTimes(1))
      expect(client.assistantStart).toHaveBeenCalledWith(expect.objectContaining({ kind: expect.objectContaining({ type: 'emailSummary', emailId: summary.id }) }))
    } else {
      await waitFor(() => expect(client.translateEmail).toHaveBeenCalledExactlyOnceWith(summary.id, undefined))
    }
    expect(screen.getByRole('button', { name: '回复' })).toBeEnabled()
    expect(screen.queryByText('这封邮件没能显示出来')).not.toBeInTheDocument()
  })

  it('isolates ContextInspector failures while keeping the email readable', async () => {
    broken.contextInspector = true
    const client = setup()
    const base = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...base,
      settings: { ...base.settings, layout: { ...base.settings.layout, contextInspectorOpen: true } },
    })
    render(withTitleBar(<Workbench client={client} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByRole('heading', { level: 2, name: '生日快乐' })).toBeInTheDocument()
    expect(screen.getByText('今天(11月22日)是你的生日')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
    expect(screen.queryByText('这封邮件没能显示出来')).not.toBeInTheDocument()
    await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('contextInspector'))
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
