import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { createDesktopClient, MailxClientError } from './mailx-client'
import { createHttpClient } from './http-client'
import * as clipboard from './clipboard'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { emailQuery } from '@/features/mail/format'
import type { ConnectionInput } from '@/generated/accounts'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: vi.fn() }))

beforeEach(() => { vi.clearAllMocks(); vi.mocked(isTauri).mockReturnValue(true) })

describe('desktop client boundary', () => {
  it('forwards MCP adapter IDs and explicit replacement without accepting file paths', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: null, requestId: 'request' })
    const client = createDesktopClient()
    await client.getMcpAgents()
    await client.setupMcpAgent('openCode')
    await client.setupMcpAgent('codex', true)
    await client.setupMcpAgent('kimiCode')
    await client.setupMcpAgent('zcode')
    await client.setupMcpAgent('antigravity')
    await client.removeMcpAgent('openCode')
    await client.diagnoseMcp()
    expect(invoke).toHaveBeenNthCalledWith(1, 'mcp_agents', undefined)
    expect(invoke).toHaveBeenNthCalledWith(2, 'mcp_agent_setup', { id: 'openCode', replace: false })
    expect(invoke).toHaveBeenNthCalledWith(3, 'mcp_agent_setup', { id: 'codex', replace: true })
    expect(invoke).toHaveBeenNthCalledWith(4, 'mcp_agent_setup', { id: 'kimiCode', replace: false })
    expect(invoke).toHaveBeenNthCalledWith(5, 'mcp_agent_setup', { id: 'zcode', replace: false })
    expect(invoke).toHaveBeenNthCalledWith(6, 'mcp_agent_setup', { id: 'antigravity', replace: false })
    expect(invoke).toHaveBeenNthCalledWith(7, 'mcp_agent_remove', { id: 'openCode' })
    expect(invoke).toHaveBeenNthCalledWith(8, 'mcp_diagnose', undefined)
  })

  it('manages login startup through host commands with no caller-supplied paths', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: { enabled: true, available: true }, requestId: 'request' })
    const client = createDesktopClient()
    await expect(client.getAutostart()).resolves.toEqual({ enabled: true, available: true })
    await client.setAutostart(true)
    expect(invoke).toHaveBeenNthCalledWith(1, 'autostart_get', undefined)
    expect(invoke).toHaveBeenNthCalledWith(2, 'autostart_set', { enabled: true })
  })

  it('manages default email client registration through host commands with no caller-supplied arguments', async () => {
    vi.mocked(invoke).mockResolvedValue({
      ok: true,
      data: { isDefault: false, available: true, opensSystemSettings: true },
      requestId: 'request',
    })
    const client = createDesktopClient()
    await expect(client.getDefaultMailClient()).resolves.toEqual({
      isDefault: false,
      available: true,
      opensSystemSettings: true,
    })
    await client.setDefaultMailClient()
    expect(invoke).toHaveBeenNthCalledWith(1, 'default_mail_get', undefined)
    expect(invoke).toHaveBeenNthCalledWith(2, 'default_mail_set', undefined)
  })

  it('undoes only the archive receipt issued by the host', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: null, requestId: 'request' })
    await createDesktopClient().undoArchive('receipt-1')
    expect(invoke).toHaveBeenCalledWith('emails_undo_archive', { undoToken: 'receipt-1' })
  })

  it('removes only the named account at the confirmed revision and returns its receipt', async () => {
    const data = { accountId: 'account', draftIds: ['draft'], credentialsPending: true }
    vi.mocked(invoke).mockResolvedValue({ ok: true, data, requestId: 'request' })
    await expect(createDesktopClient().removeAccount({ accountId: 'account', expectedRevision: 3 })).resolves.toEqual(data)
    expect(invoke).toHaveBeenCalledWith('accounts_remove', { request: { accountId: 'account', expectedRevision: 3 } })
  })
  it('unwraps results and forwards only the selected account identifier', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: { id: 'test' }, requestId: 'request' })
    expect(await createDesktopClient().getAccount('test')).toEqual({ id: 'test' })
    expect(invoke).toHaveBeenCalledWith('accounts_get', { accountId: 'test' })
  })

  it('exposes startup status commands without accepting client-side readiness', async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ ok: true, data: { state: 'initializing', revision: 1 }, requestId: 'request-1' })
      .mockResolvedValueOnce({ ok: true, data: { state: 'ready', revision: 2 }, requestId: 'request-2' })
    const client = createDesktopClient()
    await expect(client.getStartupStatus()).resolves.toEqual({ state: 'initializing', revision: 1 })
    await expect(client.retryStartup()).resolves.toEqual({ state: 'ready', revision: 2 })
    expect(invoke).toHaveBeenNthCalledWith(1, 'app_get_startup_status', undefined)
    expect(invoke).toHaveBeenNthCalledWith(2, 'app_retry_startup', undefined)
  })

  it('preserves sanitized service errors but does not reveal raw IPC errors', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ ok: false, error: { code: 'secretStoreLocked', message: '系统凭据库已锁定。', field: null }, requestId: 'request' })
    const client = createDesktopClient()
    await expect(client.listAccounts()).rejects.toMatchObject({ failure: { code: 'secretStoreLocked' } })
    vi.mocked(invoke).mockRejectedValueOnce(new Error('secret-value /private/user/data/db.sqlite'))
    await expect(client.listAccounts()).rejects.toThrow('与桌面应用的通信中断')
  })

  it('updates primary settings and dismisses suggestions for a specific account', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: [], requestId: 'request' })
    const client = createDesktopClient()
    const request = { accountId: 'work', replyTo: null, bcc: [] }
    await client.saveIdentityPrimary(request)
    await client.listIdentitySuggestions()
    await client.dismissIdentitySuggestion('work', 'sales@example.com')
    expect(invoke).toHaveBeenCalledWith('identities_save_primary', { request })
    expect(invoke).toHaveBeenCalledWith('identities_suggestions', undefined)
    expect(invoke).toHaveBeenCalledWith('identities_dismiss_suggestion', { accountId: 'work', address: 'sales@example.com' })
  })

  it('reads folders and sync states from the host', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: [], requestId: 'request' })
    const client = createDesktopClient()
    await client.listFolders('account')
    await client.listSyncStates()
    expect(invoke).toHaveBeenNthCalledWith(1, 'folders_list', { accountId: 'account' })
    expect(invoke).toHaveBeenNthCalledWith(2, 'sync_states', undefined)
  })

  it('uses the alias SMTP and sent-copy commands and cancels only the original verification', async () => {
    let finish!: (value: unknown) => void
    vi.mocked(invoke).mockImplementation((command) => command === 'identities_verify_smtp'
      ? new Promise((resolve) => { finish = resolve }) : Promise.resolve({ ok: true, data: [], requestId: 'test' }))
    const client = createDesktopClient()
    const target = { accountId: 'work', identityId: 'sales' }
    const request = { ...target, smtp: { host: 'relay.example', port: 465, tls: 'implicit' as const, username: 'alias' }, password: { action: 'keep' as const } }
    await client.saveIdentitySmtp(request)
    await client.removeIdentitySmtp(target)
    await client.retrySentCopy('copy')
    expect(invoke).toHaveBeenCalledWith('identities_save_smtp', { request })
    expect(invoke).toHaveBeenCalledWith('identities_remove_smtp', { request: target })
    expect(invoke).toHaveBeenCalledWith('outbox_retry_sent_copy', { id: 'copy' })
    const controller = new AbortController()
    const pending = client.verifyIdentitySmtp(target, controller.signal)
    const args = vi.mocked(invoke).mock.lastCall![1] as { request: { verificationId: string } }
    const verificationId = args.request.verificationId
    expect(invoke).toHaveBeenLastCalledWith('identities_verify_smtp', { request: { ...target, verificationId } })
    controller.abort()
    expect(invoke).toHaveBeenLastCalledWith('accounts_cancel_verification', { request: { accountId: target.accountId, verificationId } })
    finish({ ok: true, data: { status: 'failed', stage: 'configuration', code: 'canceled' } })
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' })
  })

  it('forwards the complete email query and the selected email identifier', async () => {
    const query = emailQuery({ folderRole: 'inbox', unread: true, text: '主题', limit: 100, cursor: 'next-page' })
    const page = { items: [], nextCursor: null, coverage: { headersComplete: false, bodiesComplete: false, syncedAfter: null, syncedBefore: null } }
    vi.mocked(invoke)
      .mockResolvedValueOnce({ ok: true, data: page, requestId: 'list' })
      .mockResolvedValueOnce({ ok: true, data: { summary: { id: 'email-id' } }, requestId: 'detail' })
      .mockResolvedValueOnce({ ok: true, data: { messages: [], possiblyIncomplete: false }, requestId: 'thread' })
    const client = createDesktopClient()
    await expect(client.listEmails(query)).resolves.toEqual(page)
    await expect(client.getEmail('email-id')).resolves.toEqual({ summary: { id: 'email-id' } })
    expect(invoke).toHaveBeenNthCalledWith(1, 'emails_list', { query })
    expect(invoke).toHaveBeenNthCalledWith(2, 'emails_get', { emailId: 'email-id' })
    await expect(client.getConversation('email-id')).resolves.toEqual({ messages: [], possiblyIncomplete: false })
    expect(invoke).toHaveBeenNthCalledWith(3, 'emails_get_conversation', { emailId: 'email-id' })
  })

  it('forwards the overview query to its own command', async () => {
    const overview = { newMail: { total: 0, accounts: [], latest: [], senders: [] }, starredUnread: 0, unreadSenders: [], verificationCodes: [], recentAttachments: [], generatedAt: '2026-11-14T12:00:00.000Z' }
    vi.mocked(invoke).mockResolvedValueOnce({ ok: true, data: overview, requestId: 'overview' })
    const client = createDesktopClient()
    await expect(client.getMailOverview({ since: '2026-11-14T00:00:00.000Z' })).resolves.toEqual(overview)
    expect(invoke).toHaveBeenCalledWith('emails_overview', { query: { since: '2026-11-14T00:00:00.000Z' } })
  })

  it('never invokes IPC when the desktop host is absent', async () => {
    vi.mocked(isTauri).mockReturnValue(false)
    const client = createDesktopClient()
    expect(client.available).toBe(false)
    await expect(client.listAccounts()).rejects.toBeInstanceOf(MailxClientError)
    await expect(client.listEmails(emailQuery({}))).rejects.toBeInstanceOf(MailxClientError)
    await expect(client.getEmail('email-id')).rejects.toBeInstanceOf(MailxClientError)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('fetches and prepares bodies, and confirms only the bound link identity without forwarding a URL', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: null, requestId: 'response' })
    const client = createDesktopClient()
    await client.fetchBody('email')
    await client.fetchBody('email', { force: true })
    await client.requestPreviews(['email', 'other'])
    await client.warmBodySession('email')
    await client.prepareBody('email')
    await client.bodyDelivered('email', 'document')
    await client.imageStatus('email', 'document')
    await client.retryImages('email', 'document')
    await client.bodyLinks('email', 'document')
    const request = { emailId: 'email', index: 3, documentToken: 'document', requestId: 'grant', url: 'https://ignored.example' }
    await client.requestLink(request)
    await client.openLink(request)
    await client.copyLink?.(request)
    await client.openContextLink?.(request)
    await client.linkKind?.(request)
    await client.copyBodyImage?.({ emailId: 'email', documentToken: 'document', source: { kind: 'data', index: 1 } })
    await client.saveBodyImage?.({ emailId: 'email', documentToken: 'document', source: { kind: 'remote', index: 2 } })
    await client.copyBodyImageUrl?.({ emailId: 'email', documentToken: 'document', index: 2 })
    await client.copyText?.('selected')
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ['emails_fetch_body', { emailId: 'email' }],
      ['emails_fetch_body', { emailId: 'email', force: true }],
      ['emails_request_previews', { emailIds: ['email', 'other'] }],
      ['emails_warm_body_session', { emailId: 'email' }],
      ['emails_prepare_body', { emailId: 'email', loadRemoteImages: false }],
      ['emails_body_delivered', { emailId: 'email', documentToken: 'document' }],
      ['emails_image_status', { emailId: 'email', documentToken: 'document' }],
      ['emails_retry_images', { emailId: 'email', documentToken: 'document' }],
      ['emails_body_links', { emailId: 'email', documentToken: 'document' }],
      ['links_request', { emailId: 'email', index: 3, documentToken: 'document' }],
      ['links_open', { emailId: 'email', index: 3, documentToken: 'document', requestId: 'grant' }],
      ['links_copy', { emailId: 'email', index: 3, documentToken: 'document' }],
      ['links_open_context', { emailId: 'email', index: 3, documentToken: 'document' }],
      ['links_kind', { emailId: 'email', index: 3, documentToken: 'document' }],
      ['emails_copy_body_image', { emailId: 'email', documentToken: 'document', source: { kind: 'data', index: 1 } }],
      ['emails_save_body_image', { emailId: 'email', documentToken: 'document', source: { kind: 'remote', index: 2 } }],
      ['emails_copy_body_image_url', { emailId: 'email', documentToken: 'document', index: 2 }],
      ['clipboard_write_text', { text: 'selected' }],
    ])
  })
})

describe('drafts and sending commands', () => {
  const ok = (data: unknown) => ({ ok: true, data, requestId: 'r' })

  it('forwards each command with only its named arguments', async () => {
    vi.mocked(invoke).mockResolvedValue(ok(null))
    const client = createDesktopClient()
    await client.createDraft({ accountId: null, to: [], cc: [], bcc: [], subject: '', bodyHtml: '', clientMutationId: 'm' })
    await client.createDraftFrom({ emailId: 'e', kind: 'reply', clientMutationId: 'm' })
    await client.listDrafts()
    await client.listDrafts('a')
    await client.getDraft('d')
    await client.prepareDraftBody('d', 7)
    await client.deleteDraft('d')
    await client.queueSend({ draftId: 'd', expectedRevision: 2, clientMutationId: 'q' })
    await client.listOutbox()
    await client.listOutbox({ accountId: 'a', includeAll: true })
    await client.getOutbox('o')
    await client.cancelOutbox('o')
    await client.retryOutboxNow('o')
    await client.resolveUnknown({ id: 'o', resolution: 'markSent', clientMutationId: 'c' })
    await client.openComposer('d')
    await client.focusComposer('d')
    await client.setInlineComposer('d')
    await client.setInlineComposer(null)
    await client.closeComposer()
    const calls = vi.mocked(invoke).mock.calls
    expect(calls.map(([command, args]) => [command, args])).toEqual([
      ['drafts_create', { request: { accountId: null, to: [], cc: [], bcc: [], subject: '', bodyHtml: '', clientMutationId: 'm' } }],
      ['drafts_create_from', { request: { emailId: 'e', kind: 'reply', clientMutationId: 'm' } }],
      ['drafts_list', { accountId: null }],
      ['drafts_list', { accountId: 'a' }],
      ['drafts_get', { id: 'd' }],
      ['drafts_prepare_body', { draftId: 'd', expectedRevision: 7 }],
      ['drafts_delete', { id: 'd' }],
      ['outbox_queue_send', { draftId: 'd', expectedRevision: 2, clientMutationId: 'q' }],
      ['outbox_list', { accountId: null, includeAll: false }],
      ['outbox_list', { accountId: 'a', includeAll: true }],
      ['outbox_get', { id: 'o' }],
      ['outbox_cancel', { id: 'o' }],
      ['outbox_retry_now', { id: 'o' }],
      ['outbox_resolve_unknown', { id: 'o', choice: 'markSent', clientMutationId: 'c' }],
      ['composer_open', { draftId: 'd' }],
      ['composer_focus', { draftId: 'd' }],
      ['composer_set_inline', { draftId: 'd' }],
      ['composer_set_inline', { draftId: null }],
      ['composer_close', { force: false, generation: null }],
    ])
  })

  it('reports whether a composer window had the draft', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(ok(true)).mockResolvedValueOnce(ok(false))
    const client = createDesktopClient()
    await expect(client.focusComposer('d')).resolves.toBe(true)
    await expect(client.focusComposer('d')).resolves.toBe(false)
  })

  it('never lets the page pick the principal when queueing', async () => {
    vi.mocked(invoke).mockResolvedValue(ok(null))
    const forged = { draftId: 'd', expectedRevision: 1, clientMutationId: 'q', caller: 'composer' }
    await createDesktopClient().queueSend(forged)
    expect(invoke).toHaveBeenCalledWith('outbox_queue_send', { draftId: 'd', expectedRevision: 1, clientMutationId: 'q' })
  })

  it('binds composer acknowledgements and cancellations to the host close generation', async () => {
    vi.mocked(invoke).mockResolvedValue(ok(null))
    const client = createDesktopClient()
    await client.closeComposer(false, 17)
    await client.cancelComposerClose(18)
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ['composer_close', { force: false, generation: 17 }],
      ['composer_cancel_close', { generation: 18 }],
    ])
  })

  it('reports host-refused calls without raw details', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ ok: false, error: { code: 'validation', message: '请求无效。', field: 'caller' }, requestId: 'r' })
    await expect(createDesktopClient().queueSend({ draftId: 'd', expectedRevision: 1, clientMutationId: 'q' })).rejects.toMatchObject({ failure: { field: 'caller' } })
  })

  it('does nothing without the desktop host', async () => {
    vi.mocked(isTauri).mockReturnValue(false)
    const client = createDesktopClient()
    expect(client.onOutbox(() => undefined)).toBeTypeOf('function')
    expect(client.onSentCopiesChanged(() => undefined)).toBeTypeOf('function')
    expect(client.onAppClosing(() => undefined)).toBeTypeOf('function')
    await expect(client.openComposer('d')).rejects.toMatchObject({ failure: { code: 'hostUnavailable' } })
  })

  it('forwards clipboard file attachment and raw-byte attachment commands without file paths', async () => {
    const added = { draft: { id: 'd', revision: 3 }, inserted: [], folders: 1 }
    vi.mocked(invoke)
      .mockResolvedValueOnce(ok(added))
      .mockResolvedValueOnce(ok(null))
      .mockResolvedValueOnce(ok({ id: 'd', revision: 4 }))
    const client = createDesktopClient()
    await expect(client.addClipboardAttachments('d', 2)).resolves.toEqual(added)
    await expect(client.addClipboardAttachments('d', 3)).resolves.toBeNull()
    const bytes = new Uint8Array([1, 2, 3, 4])
    await expect(client.addAttachmentBytes('d', 3, '报表 a.pdf', bytes)).resolves.toEqual({ id: 'd', revision: 4 })
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ['attachments_add_clipboard', { request: { draftId: 'd', expectedRevision: 2 } }],
      ['attachments_add_clipboard', { request: { draftId: 'd', expectedRevision: 3 } }],
      [
        'attachments_add_bytes',
        bytes,
        {
          headers: {
            'x-mailx-draft-id': 'd',
            'x-mailx-expected-revision': '3',
            'x-mailx-file-name': encodeURIComponent('报表 a.pdf'),
          },
        },
      ],
    ])
  })
})

describe('saved connection verification', () => {
  it('binds cancellation to the unique attempt and removes the abort listener', async () => {
    const report = { accountId: 'account', revision: 3, imap: { status: 'verified', stage: 'complete', code: null }, smtp: { status: 'verified', stage: 'complete', code: null } }
    let complete!: (value: unknown) => void
    vi.mocked(invoke).mockImplementation((command) => command === 'accounts_verify_connection'
      ? new Promise((resolve) => { complete = resolve })
      : Promise.resolve({ ok: true, data: null, requestId: 'cancel' }))
    const controller = new AbortController()
    const pending = createDesktopClient().verifyAccountConnection('account', 3, controller.signal)
    const args = vi.mocked(invoke).mock.calls[0][1] as { request: { verificationId: string } }
    controller.abort()
    expect(invoke).toHaveBeenCalledWith('accounts_cancel_verification', { request: { accountId: 'account', verificationId: args.request.verificationId } })
    complete({ ok: true, data: report, requestId: 'verify' })
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' })
    expect(args.request.verificationId).toMatch(/^[0-9a-f-]{36}$/)
  })

  it('does not begin an already cancelled verification', async () => {
    const controller = new AbortController()
    controller.abort()
    const client = createDesktopClient()
    await expect(client.verifyAccountConnection('account', 2, controller.signal)).rejects.toMatchObject({ name: 'AbortError' })
    expect(invoke).not.toHaveBeenCalled()
  })
})

describe('desktop provider help', () => {
  it('forwards only the provider ID to the fixed-help command', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: null, requestId: 'help' })
    const client = createDesktopClient()
    const providers = ['qq', 'linuxdo', '139', '189', 'sina', 'feishu', 'lark', 'aliyun', 'aliyun-qiye', 'yahoo', 'yandex']
    for (const providerId of providers) await client.openProviderHelp(providerId)
    expect(vi.mocked(invoke).mock.calls).toEqual(providers.map((providerId) => [
      'accounts_open_provider_help', { providerId },
    ]))
  })

  it.each(['fastmail', 'feishu-intl', 'lark-cn', 'https://help.sina.com.cn/comquestiondetail/view/1566/'])(
    'does not fall back to a URL opener when the host rejects %s', async (providerId) => {
      const open = vi.spyOn(window, 'open').mockReturnValue(null)
      try {
        vi.mocked(invoke).mockResolvedValue({ ok: false, error: { code: 'validation', message: '', field: 'providerId' }, requestId: 'help' })
        await expect(createDesktopClient().openProviderHelp(providerId)).rejects.toMatchObject({ failure: { code: 'validation', field: 'providerId' } })
        expect(vi.mocked(invoke).mock.calls).toEqual([['accounts_open_provider_help', { providerId }]])
        expect(open).not.toHaveBeenCalled()
      } finally { open.mockRestore() }
    },
  )
})

describe('unsaved connection verification boundary', () => {
  const connection: ConnectionInput = {
    emailAddress: 'synthetic@163.com', providerId: 'netease163',
    imap: { host: 'imap.163.com', port: 993, tls: 'implicit', username: 'synthetic@163.com' },
    smtp: { host: 'smtp.163.com', port: 465, tls: 'implicit', username: 'synthetic@163.com' },
    authentication: { kind: 'password', mode: 'shared', password: { action: 'replace', value: 'synthetic-authorization-code' } },
    route: { kind: 'custom', proxyKind: 'socks5', host: 'proxy.example.com', port: 1080, dns: 'proxy', imageProxyDns: false, confirmImageProxyDns: false,
      authentication: { username: 'proxy-user', password: { action: 'replace', value: 'synthetic-proxy-secret' } } },
  }
  const protocols = {
    imap: { status: 'verified', stage: 'complete', code: null },
    smtp: { status: 'failed', stage: 'authentication', code: 'authentication' },
  }

  it('tests the complete transient connection and stops listening for cancellation after its bound report completes', async () => {
    vi.mocked(invoke).mockImplementation(async (_command, args) => {
      const { verificationId } = (args as { request: { verificationId: string } }).request
      return { ok: true, data: { verificationId, ...protocols }, requestId: 'test' }
    })
    const controller = new AbortController()
    const result = await createDesktopClient().verifyDraftConnection(connection, controller.signal)
    expect(result).toMatchObject(protocols)
    expect(result.verificationId).toMatch(/^[0-9a-f-]{36}$/)
    expect(invoke).toHaveBeenCalledExactlyOnceWith('accounts_verify_draft_connection', { request: { verificationId: result.verificationId, connection } })
    controller.abort()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('cancels one unique attempt without cancelling a concurrent test or accepting a late success', async () => {
    const complete = new Map<string, (value: unknown) => void>()
    vi.mocked(invoke).mockImplementation((command, args) => {
      if (command !== 'accounts_verify_draft_connection') return Promise.resolve({ ok: true, data: null, requestId: 'cancel' })
      const { verificationId } = (args as { request: { verificationId: string } }).request
      return new Promise((resolve) => { complete.set(verificationId, resolve) })
    })
    const client = createDesktopClient()
    const controller = new AbortController()
    const first = client.verifyDraftConnection(connection, controller.signal).catch((error: unknown) => error)
    const second = client.verifyDraftConnection(connection)
    const [firstId, secondId] = [...complete.keys()]
    expect(firstId).not.toBe(secondId)
    controller.abort()
    expect(invoke).toHaveBeenLastCalledWith('accounts_cancel_draft_verification', { request: { verificationId: firstId } })
    complete.get(secondId)!({ ok: true, data: { verificationId: secondId, ...protocols }, requestId: 'second' })
    await expect(second).resolves.toMatchObject({ verificationId: secondId, ...protocols })
    complete.get(firstId)!({ ok: true, data: { verificationId: firstId, ...protocols }, requestId: 'first' })
    expect(await first).toMatchObject({ name: 'AbortError' })
    expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toEqual([
      'accounts_verify_draft_connection', 'accounts_verify_draft_connection', 'accounts_cancel_draft_verification',
    ])
  })

  it('refuses a report from a different attempt', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: { verificationId: 'different-attempt', ...protocols }, requestId: 'wrong' })
    await expect(createDesktopClient().verifyDraftConnection(connection)).rejects.toBeInstanceOf(MailxClientError)
  })

  it('does not start a test which was already cancelled', async () => {
    const controller = new AbortController()
    controller.abort()
    await expect(createDesktopClient().verifyDraftConnection(connection, controller.signal)).rejects.toMatchObject({ name: 'AbortError' })
    expect(invoke).not.toHaveBeenCalled()
  })
})

describe('desktop assistant commands', () => {
  it('sends only the named arguments and unwraps the results', async () => {
    const consent = { connectionId: 'c', baseUrl: 'https://api.example.test/v1' }
    vi.mocked(invoke).mockResolvedValue({ ok: true, data: consent, requestId: 'request' })
    const client = createDesktopClient()
    await client.assistantStart({ kind: { type: 'chat', message: 'hi' } })
    await client.assistantCancel('run-1')
    await client.assistantSnapshot('run-1')
    await client.assistantRespond('run-1', 'req-1', true)
    await expect(client.assistantGrantConsent()).resolves.toEqual(consent)
    await client.assistantRevokeConsent()
    await client.assistantListConversations({ limit: 20, cursor: 'c|1' })
    await client.assistantListConversations()
    await client.assistantGetConversation('conv-1')
    await client.assistantDeleteConversation('conv-1')
    await client.assistantClearConversations()
    expect(vi.mocked(invoke).mock.calls).toEqual([
      ['assistant_start', { request: { kind: { type: 'chat', message: 'hi' } } }],
      ['assistant_cancel', { runId: 'run-1' }],
      ['assistant_snapshot', { runId: 'run-1' }],
      ['assistant_respond', { runId: 'run-1', requestId: 'req-1', approved: true }],
      ['assistant_grant_consent', undefined],
      ['assistant_revoke_consent', undefined],
      ['assistant_list_conversations', { limit: 20, cursor: 'c|1' }],
      ['assistant_list_conversations', { limit: undefined, cursor: undefined }],
      ['assistant_get_conversation', { conversationId: 'conv-1' }],
      ['assistant_delete_conversation', { conversationId: 'conv-1' }],
      ['assistant_clear_conversations', undefined],
    ])
  })

  it('maps a refused answer to its stable code', async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: false, error: { code: 'conflict', message: 'x', field: null }, requestId: 'request' })
    await expect(createDesktopClient().assistantRespond('run', 'old', false)).rejects.toMatchObject({ failure: { code: 'conflict' } })
  })
})

describe('http client clipboard confirmations', () => {
  const status = { emailId: 'email', recognitionId: 'current', state: 'ready', code: '123456' }
  const task = {
    emailId: 'email', itemId: 'item', kind: 'task' as const, title: 'Review',
    startAt: null, endAt: null, allDay: false, rrule: null, location: null, url: null, notes: null,
  }
  const request = vi.fn<typeof fetch>()
  function respond(data: unknown) {
    request.mockResolvedValueOnce(Response.json({ ok: true, data, requestId: 'test' }))
  }

  beforeEach(() => {
    setActiveCsrfToken('csrf-copy-test')
    vi.stubGlobal('fetch', request)
    vi.spyOn(clipboard, 'writeClipboardText').mockResolvedValue(true)
  })

  afterEach(() => {
    request.mockReset()
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    setActiveCsrfToken(null)
  })

  it.each([{ code: null }, { state: 'unavailable' }, { recognitionId: 'new' }, { emailId: 'other' }])(
    'skips copying and confirmation for an unavailable or stale code (%o)', async (patch) => {
      respond({ ...status, ...patch })
      await expect(createHttpClient().copyVerificationCode('email', 'current')).rejects.toMatchObject({
        failure: { code: 'notFound' },
      })
      expect(clipboard.writeClipboardText).not.toHaveBeenCalled()
      expect(request).toHaveBeenCalledTimes(1)
    },
  )

  it('skips both confirmations if the browser cannot copy', async () => {
    vi.mocked(clipboard.writeClipboardText).mockResolvedValue(false)
    const client = createHttpClient()
    respond(status)
    respond('- [ ] Review')
    const failure = { failure: { field: 'clipboard.write' } }
    await expect(client.copyVerificationCode('email', 'current')).rejects.toMatchObject(failure)
    await expect(client.copyActionItemText(task)).rejects.toMatchObject(failure)
    expect(request.mock.calls.map(([url]) => url)).toEqual([
      '/api/v1/rpc/emails_verification_code_status', '/api/v1/rpc/mail_format_action_item_text',
    ])
  })

  it('copies the current code and formatted task before confirming each operation', async () => {
    const client = createHttpClient()
    respond(status)
    respond({ emailId: 'email' })
    respond('- [ ] Review')
    respond(null)
    await client.copyVerificationCode('email', 'current')
    await expect(client.copyActionItemText(task)).resolves.toBe('added')
    const write = vi.mocked(clipboard.writeClipboardText)
    expect(write.mock.calls).toEqual([['123456'], ['- [ ] Review']])
    expect(request.mock.calls.map(([url, init]) => [url, JSON.parse(String(init?.body))])).toEqual([
      ['/api/v1/rpc/emails_verification_code_status', { emailId: 'email', allowFetch: false }],
      ['/api/v1/rpc/emails_copy_verification_code', { emailId: 'email', recognitionId: 'current' }],
      ['/api/v1/rpc/mail_format_action_item_text', { request: task }],
      ['/api/v1/rpc/mail_set_action_item_status', { emailId: 'email', itemId: 'item', status: 'added' }],
    ])
    expect(write.mock.invocationCallOrder[0]).toBeLessThan(request.mock.invocationCallOrder[1]!)
    expect(write.mock.invocationCallOrder[1]).toBeLessThan(request.mock.invocationCallOrder[3]!)
  })
})

describe('http client link handling', () => {
  it('returns mailto outcomes without opening an external tab while still opening http/https links', async () => {
    setActiveCsrfToken('csrf-link-test')
    const windowOpen = vi.spyOn(window, 'open').mockImplementation(() => null)
    const fetchMock = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({ ok: true, data: { url: 'mailto:alice@example.com?subject=Hi' }, requestId: 'r1' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({ ok: true, data: { url: 'https://example.com/docs' }, requestId: 'r2' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
    vi.stubGlobal('fetch', fetchMock)

    try {
      const client = createHttpClient()
      await expect(
        client.openLink({ emailId: 'e1', index: 0, documentToken: 't1', requestId: 'req-1' }),
      ).resolves.toEqual({ mailto: 'mailto:alice@example.com?subject=Hi' })
      expect(windowOpen).not.toHaveBeenCalled()

      await expect(
        client.openLink({ emailId: 'e1', index: 1, documentToken: 't1', requestId: 'req-2' }),
      ).resolves.toEqual({ mailto: null })
      expect(windowOpen).toHaveBeenCalledWith('https://example.com/docs', '_blank', 'noopener,noreferrer')
    } finally {
      windowOpen.mockRestore()
      vi.unstubAllGlobals()
      setActiveCsrfToken(null)
    }
  })
})

describe('http client attachment downloads', () => {
  it('reports that a download started instead of claiming the file was saved', async () => {
    const createObjectURL = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:attachment')
    const revokeObjectURL = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => undefined)
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined)
    const fetchMock = vi
      .fn<typeof fetch>()
      // A string body, not a `Blob`: this file runs under jsdom, where `Blob` and
      // the runtime's `Response` can come from different realms and constructing
      // one with the other throws on some Node versions.
      .mockImplementation(async () => new Response('bytes', {
        status: 200,
        headers: { 'Content-Type': 'application/octet-stream', 'Content-Disposition': 'attachment; filename="notes.txt"' },
      }))
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      await expect(client.saveAttachment('e1', 'e1:2')).resolves.toEqual({ status: 'downloaded' })
      await expect(client.saveAttachmentArchive('e1', ['e1:2'])).resolves.toEqual({ status: 'downloaded' })
      expect(fetchMock).toHaveBeenCalledTimes(2)
      expect(click).toHaveBeenCalledTimes(2)
      expect(createObjectURL).toHaveBeenCalledTimes(2)
      expect(revokeObjectURL).not.toHaveBeenCalled()
    } finally {
      click.mockRestore()
      createObjectURL.mockRestore()
      revokeObjectURL.mockRestore()
      vi.unstubAllGlobals()
    }
  })

  it('rejects OS clipboard file attachment in web mode and uploads pasted bytes as multipart', async () => {
    setActiveCsrfToken('csrf-attach-bytes')
    const draft = { id: 'd1', revision: 2 }
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(JSON.stringify({ ok: true, data: draft, requestId: 'r1' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    )
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      await expect(client.addClipboardAttachments('d1', 1)).rejects.toMatchObject({
        failure: { code: 'unsupported' },
      })
      await expect(client.addAttachmentBytes('d1', 1, 'report.pdf', new Uint8Array([37, 80, 68, 70]))).resolves.toEqual(draft)
      expect(fetchMock).toHaveBeenCalledTimes(1)
      const [url, init] = fetchMock.mock.calls[0]!
      expect(url).toBe('/api/v1/drafts/d1/attachments?expectedRevision=1')
      expect(init?.method).toBe('POST')
      expect(init?.body).toBeInstanceOf(FormData)
      const uploaded = (init?.body as FormData).get('files')
      expect(uploaded).toBeInstanceOf(File)
      expect((uploaded as File).name).toBe('report.pdf')
    } finally {
      vi.unstubAllGlobals()
      setActiveCsrfToken(null)
    }
  })
})

describe('http client local folders', () => {
  it('sends folder management through the shared RPC dispatcher instead of rejecting', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockImplementation(async () =>
      new Response(JSON.stringify({ ok: true, data: null, requestId: 'r1' }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    )
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      await client.createLocalFolder('Receipts')
      await client.renameLocalFolder('f1', 'Invoices')
      await client.deleteLocalFolder('f1')
      await client.saveEmailsToLocal(['e1'], 'f1', false)
      await client.undoLocalImport('b1')

      expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
        '/api/v1/rpc/folders_create_local',
        '/api/v1/rpc/folders_rename_local',
        '/api/v1/rpc/folders_delete_local',
        '/api/v1/rpc/emails_save_to_local',
        '/api/v1/rpc/local_import_undo',
      ])
    } finally {
      vi.unstubAllGlobals()
    }
  })

  it('imports local files via multipart POST and exports messages and folders as downloads', async () => {
    setActiveCsrfToken('csrf-local')
    const createObjectURL = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:local')
    const revokeObjectURL = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => undefined)
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined)
    const file = new File(['Subject: Local\r\n\r\nhi'], 'mail.eml', { type: 'message/rfc822' })
    const inputClick = vi.spyOn(HTMLInputElement.prototype, 'click').mockImplementation(function (this: HTMLInputElement) {
      Object.defineProperty(this, 'files', { configurable: true, value: [file] })
      this.dispatchEvent(new Event('change'))
    })
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(new Response(JSON.stringify({
        ok: true,
        data: { batchId: 'b1', folderId: 'f1', imported: 1, duplicates: 0, failed: 0 },
        requestId: 'r1',
      }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
      .mockResolvedValueOnce(new Response('raw-eml', {
        status: 200,
        headers: { 'Content-Type': 'message/rfc822', 'Content-Disposition': 'attachment; filename="mail.eml"' },
      }))
      .mockResolvedValueOnce(new Response('From a@b\n', {
        status: 200,
        headers: { 'Content-Type': 'application/mbox', 'Content-Disposition': 'attachment; filename="folder.mbox"' },
      }))
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      await expect(client.importLocalMessages('f1')).resolves.toEqual({
        batchId: 'b1', folderId: 'f1', imported: 1, duplicates: 0, failed: 0,
      })
      await expect(client.exportLocalMessage('e1')).resolves.toBe('saved')
      await expect(client.exportLocalFolder('f1')).resolves.toBe('saved')
      expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
        '/api/v1/folders/f1/import',
        '/api/v1/emails/e1/export',
        '/api/v1/folders/f1/export',
      ])
      expect(click).toHaveBeenCalledTimes(2)
      expect(revokeObjectURL).not.toHaveBeenCalled()
    } finally {
      inputClick.mockRestore()
      click.mockRestore()
      createObjectURL.mockRestore()
      revokeObjectURL.mockRestore()
      vi.unstubAllGlobals()
    }
  })

  it('routes exportFolderMbox through RPC then streaming download only when ready', async () => {
    const clicked: Array<{ href: string; download: string }> = []
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      clicked.push({ href: this.getAttribute('href') ?? '', download: this.download })
    })
    const fetchMock = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(new Response(JSON.stringify({
        ok: true,
        requestId: 'req-1',
        data: { status: 'ready', filename: 'Archive.mbox', totalCount: 2, exportedCount: 2, skippedCount: 0, bytesWritten: 512 },
      }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
      .mockResolvedValueOnce(new Response(JSON.stringify({
        ok: true,
        requestId: 'req-2',
        data: { status: 'cancelled', filename: 'Archive.mbox', totalCount: 2, exportedCount: 0, skippedCount: 0, bytesWritten: 0 },
      }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
      .mockResolvedValueOnce(new Response(JSON.stringify({
        ok: true,
        requestId: 'req-3',
        data: true,
      }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      await expect(client.exportFolderMbox('f-remote', 'job-1')).resolves.toMatchObject({ status: 'ready', exportedCount: 2 })
      await expect(client.exportFolderMbox('f-remote', 'job-2')).resolves.toMatchObject({ status: 'cancelled' })
      await expect(client.cancelFolderTransfer('job-2')).resolves.toBe(true)
      expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
        '/api/v1/rpc/folders_export_mbox',
        '/api/v1/rpc/folders_export_mbox',
        '/api/v1/rpc/folders_transfer_cancel',
      ])
      expect(clicked).toEqual([
        { href: '/api/v1/folders/f-remote/export', download: 'Archive.mbox' },
      ])
    } finally {
      click.mockRestore()
      vi.unstubAllGlobals()
    }
  })
})

describe('http client self-hosted updates', () => {
  const jsonResponse = (data: unknown) => new Response(
    JSON.stringify({ ok: true, data, requestId: 'r' }),
    { status: 200, headers: { 'Content-Type': 'application/json' } },
  )
  const idle = { canInstall: false, phase: 'idle' }
  const available = {
    canInstall: false,
    phase: 'available',
    version: '0.10.0',
    current: '0.9.7',
    notes: '- Faster sync',
    date: 1767254400,
  }

  it('reads and triggers update checks through the server RPC commands', async () => {
    setActiveCsrfToken('csrf-update-test')
    const fetchMock = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(jsonResponse(idle))
      .mockResolvedValueOnce(jsonResponse(available))
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      await expect(client.getUpdateState()).resolves.toEqual(idle)
      await expect(client.checkForUpdates()).resolves.toEqual(available)
      expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
        '/api/v1/rpc/updater_get_state',
        '/api/v1/rpc/updater_check',
      ])
      const headers = new Headers(fetchMock.mock.calls[0]?.[1]?.headers)
      expect(headers.get('X-CSRF-Token')).toBe('csrf-update-test')

      // The Web edition never downloads or installs; these stay local no-ops.
      await expect(client.downloadUpdate()).resolves.toEqual({ canInstall: false, phase: 'idle' })
      await expect(client.cancelUpdate()).resolves.toEqual({ canInstall: false, phase: 'idle' })
      await expect(client.restartToUpdate()).resolves.toEqual({ canInstall: false, phase: 'idle' })
      await client.acknowledgeUpdateInstalled('0.10.0')
      expect(fetchMock).toHaveBeenCalledTimes(2)
    } finally {
      vi.unstubAllGlobals()
      setActiveCsrfToken(null)
    }
  })

  it('polls updater_get_state while subscribed and stops after unsubscribing', async () => {
    vi.useFakeTimers()
    try {
      const fetchMock = vi.fn<typeof fetch>()
        .mockResolvedValueOnce(jsonResponse(idle))
        .mockResolvedValueOnce(jsonResponse(available))
      vi.stubGlobal('fetch', fetchMock)
      const client = createHttpClient()
      const listener = vi.fn()
      const stop = client.onUpdateState(listener)
      await client.getUpdateState()

      await vi.advanceTimersByTimeAsync(5 * 60 * 1000)
      expect(listener).toHaveBeenCalledWith(available)
      expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
        '/api/v1/rpc/updater_get_state',
        '/api/v1/rpc/updater_get_state',
      ])

      stop()
      await vi.advanceTimersByTimeAsync(15 * 60 * 1000)
      expect(fetchMock).toHaveBeenCalledTimes(2)
    } finally {
      vi.useRealTimers()
      vi.unstubAllGlobals()
    }
  })

  it('polls on focus and visibility only while subscribed', async () => {
    vi.useFakeTimers()
    try {
      const fetchMock = vi.fn<typeof fetch>()
        .mockResolvedValueOnce(jsonResponse(idle))
        .mockResolvedValueOnce(jsonResponse(available))
        .mockResolvedValueOnce(jsonResponse(idle))
      vi.stubGlobal('fetch', fetchMock)
      const client = createHttpClient()
      // Nothing polls while no listener is attached.
      await vi.advanceTimersByTimeAsync(15 * 60 * 1000)
      expect(fetchMock).not.toHaveBeenCalled()

      const listener = vi.fn()
      const stop = client.onUpdateState(listener)
      await client.getUpdateState()

      // Focusing after the minimum gap refreshes the snapshot.
      await vi.advanceTimersByTimeAsync(31 * 1000)
      window.dispatchEvent(new Event('focus'))
      await vi.advanceTimersByTimeAsync(0)
      expect(listener).toHaveBeenCalledWith(available)

      // Becoming visible refreshes immediately.
      document.dispatchEvent(new Event('visibilitychange'))
      await vi.advanceTimersByTimeAsync(0)
      expect(listener).toHaveBeenCalledWith(idle)
      expect(fetchMock).toHaveBeenCalledTimes(3)

      stop()
      await vi.advanceTimersByTimeAsync(15 * 60 * 1000)
      expect(fetchMock).toHaveBeenCalledTimes(3)
    } finally {
      vi.useRealTimers()
      vi.unstubAllGlobals()
    }
  })

  it('announces the in-progress phase and the result to update listeners', async () => {
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(jsonResponse(available))
    vi.stubGlobal('fetch', fetchMock)
    try {
      const client = createHttpClient()
      const seen: unknown[] = []
      const stop = client.onUpdateState((snapshot) => seen.push(snapshot))
      await expect(client.checkForUpdates()).resolves.toEqual(available)
      expect(seen).toEqual([{ canInstall: false, phase: 'checking' }, available])
      stop()
    } finally {
      vi.unstubAllGlobals()
    }
  })
})
