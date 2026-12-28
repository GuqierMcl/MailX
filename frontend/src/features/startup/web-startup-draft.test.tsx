import { afterEach, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { AUTOSAVE_DELAY_MS } from '@/features/composer/use-draft-editor'
import { Workbench } from '@/features/mail/workbench'
import { applySessionMetadata } from '@/features/web-auth/auth-api'
import { WebAuthGate } from '@/features/web-auth/web-auth-gate'
import type { Draft } from '@/generated/accounts'
import { createHttpClient } from '@/lib/http-client'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { withTitleBar } from '@/test/title-bar'
import { StartupGate } from './startup-gate'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  transport: 'http',
}))

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  applySessionMetadata(null)
})

async function editDraft() {
  const account = exampleAccount()
  const draft: Draft = {
    id: 'draft', accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null,
    to: [{ address: 'test@example.org', name: null }], cc: [], bcc: [], subject: '', bodyHtml: '<p>正文</p>', bodyText: '正文',
    inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null,
    createdAt: '2026-10-24T00:00:00Z', updatedAt: '2026-10-24T00:00:00Z', revision: 3, attachments: [],
  }
  vi.spyOn(window, 'fetch').mockImplementation(async (url) => {
    if (url === '/api/v1/auth/session') {
      const owner = { email: 'owner@example.org', displayName: 'Owner', totpEnabled: false }
      const instanceId = '11223344-5566-4788-9900-aabbccddeeff'
      return Response.json({ ok: true, data: { authenticated: true, owner, instanceId, loginMethod: 'local', csrfToken: 'current' } })
    }
    if (url === '/api/v1/startup') {
      return Response.json({ ok: true, data: {
        state: 'failed', revision: 1, canRetry: true, error: { code: 'storageUnavailable', field: null, message: '' },
      } })
    }
    return Response.json({ ok: false, error: { code: 'coreNotReady', field: null, message: '' } }, { status: 503 })
  })

  // Keep the HTTP client's interruption subscription and resync path. Only the
  // request that hits the restarting server needs to cross the HTTP boundary.
  const http = createHttpClient()
  const { onResync, saveAttachment, updateDraft } = http
  const client = testClient([account])
  client.listFolders.mockResolvedValue([{
    id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox', selectable: true,
    countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
  }])
  client.createDraft.mockResolvedValue(draft)
  client.getDraft.mockResolvedValue(draft)
  client.updateDraft.mockImplementation(async ({ subject, bodyHtml }) => ({ ...draft, subject, bodyHtml, revision: draft.revision + 1 }))
  await client.updateSettings({ compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'inline' } })
  Object.assign(http, client, { onResync })
  render(
    <WebAuthGate>
      {() => <StartupGate client={http}>{withTitleBar(<Workbench client={http} />)}</StartupGate>}
    </WebAuthGate>,
  )
  await waitFor(() => expect(client.listEmails).toHaveBeenCalled())
  fireEvent.click(screen.getAllByRole('button', { name: '写邮件' })[0])
  const composer = within(await screen.findByRole('region', { name: '写邮件' }))
  const body = await composer.findByRole('textbox', { name: '正文' }, { timeout: 5000 })
  const subject = composer.getByRole('textbox', { name: '主题' })
  const close = composer.getByRole('button', { name: '关闭' })
  const list = composer.getByRole('button', { name: '无序列表' })
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.mouseDown(list)
  fireEvent.click(list)
  fireEvent.change(subject, { target: { value: '未保存的主题' } })
  expect(body.querySelector('ul li')).toHaveTextContent('正文')
  expect(client.updateDraft).not.toHaveBeenCalled()
  return { client, subject, body, close, saveAttachment, updateDraft }
}

const pendingEdit = {
  id: 'draft', expectedRevision: 3, subject: '未保存的主题', bodyHtml: '<ul><li><p>正文</p></li></ul>',
}

it('keeps the live editor and its pending autosave behind the restart dialog, then resyncs without reloading it', async () => {
  const { client, subject, body, close, saveAttachment } = await editDraft()
  client.listSyncStates.mockClear()
  client.setInlineComposer.mockClear()
  await act(async () => { await expect(saveAttachment('mail', 'file')).rejects.toThrow() })
  const retry = screen.getByRole('button', { name: '重试初始化' })
  expect(subject.closest('[inert]')).toHaveAttribute('aria-hidden', 'true')
  expect(fireEvent.click(close)).toBe(false)
  expect(fireEvent.keyDown(window, { key: 'Enter', ctrlKey: true })).toBe(false)
  expect(fireEvent.keyDown(retry, { key: 'Enter', metaKey: true })).toBe(false)
  expect(client.updateDraft).not.toHaveBeenCalled()
  expect(client.queueSend).not.toHaveBeenCalled()
  await act(async () => { fireEvent.click(retry) })
  expect(screen.getByRole('textbox', { name: '主题' })).toBe(subject)
  expect(subject).toHaveValue(pendingEdit.subject)
  expect(screen.getByRole('textbox', { name: '正文' })).toBe(body)
  expect(body.querySelector('ul li')).toHaveTextContent('正文')
  expect(client.listSyncStates).toHaveBeenCalledOnce()
  expect(client.setInlineComposer).toHaveBeenCalledExactlyOnceWith('draft')
  expect(client.getDraft).toHaveBeenCalledOnce()
  expect(client.updateDraft).not.toHaveBeenCalled()
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining(pendingEdit))
})

it('retains a failed autosave through recovery and saves the edited content only on explicit retry', async () => {
  const { client, subject, body, updateDraft } = await editDraft()
  client.updateDraft.mockImplementationOnce(updateDraft)
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining(pendingEdit))
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试初始化' })) })
  expect(screen.getByText('保存失败')).toBeVisible()
  expect(subject).toHaveValue(pendingEdit.subject)
  expect(body.querySelector('ul li')).toHaveTextContent('正文')
  expect(client.getDraft).toHaveBeenCalledOnce()
  expect(client.updateDraft).toHaveBeenCalledOnce()
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重试' })) })
  expect(client.updateDraft).toHaveBeenCalledTimes(2)
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining(pendingEdit))
  expect(screen.queryByText('保存失败')).toBeNull()
})
