import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { onlineManager, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { exampleAccount, examplePop3Account, testClient } from '@/features/accounts/test-fixtures'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import type { NotificationTarget } from '@/features/web-auth/notification-api'
import { WebInstanceSecurityContext, WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { applyLanguage } from '@/i18n/locale'
import { createQueryClient } from '@/lib/query-client'
import { WebNotificationTargets } from './web-notification-targets'

const account = exampleAccount()
const source = { accountId: account.id, mailboxSourceId: account.mailboxSourceId }
const target: NotificationTarget = {
  id: 'target', revision: 1, name: 'Mailbox alerts', state: 'disabled', pauseReason: null,
  destination: { kind: 'webhook', origin: 'https://example.test', tokenSet: true },
  sources: [source], template: { title: 'MailX', text: 'New: {{count}}' }, lastResult: null, dropped: 0,
}
const session = {
  instanceId: 'example', sessionGeneration: 1, owner: { email: 'user@example.test', displayName: 'User', totpEnabled: false },
  loginMethod: 'oidc' as const, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), onLoggedOut: vi.fn(),
}
const security = { csrfToken: 'current' }
const list = '/api/v1/rpc/instance_list_notification_targets'
const success = (data: unknown) => Response.json({ ok: true, data })
const enter = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
const dialog = () => within(screen.getByRole('dialog'))

async function selectChannel(name: string) {
  const user = userEvent.setup()
  await user.click(dialog().getByRole('combobox', { name: 'Channel' }))
  await user.click(await screen.findByRole('option', { name }))
}

async function setup(targets: NotificationTarget[] = [], available = true, totpEnabled = false) {
  applyLanguage('en')
  setActiveCsrfToken(security.csrfToken)
  const client = testClient([account, examplePop3Account()])
  const cache = createQueryClient()
  const reply = vi.fn(() => success({ id: target.id, revision: 2 }))
  const fetch = vi.fn<typeof window.fetch>(async (url) => url === list ? success({ targets, available }) : reply())
  vi.stubGlobal('fetch', fetch)
  const messages = vi.fn()
  const listeners = new Set<(event: MessageEvent) => void>()
  class Channel {
    onmessage?: (event: MessageEvent) => void
    postMessage = messages
    constructor() { listeners.add(this.receive) }
    receive = (event: MessageEvent) => this.onmessage?.(event)
    close() { listeners.delete(this.receive) }
  }
  vi.stubGlobal('BroadcastChannel', Channel)
  render(<QueryClientProvider client={cache}>
    <WebSessionContext.Provider value={{ ...session, owner: { ...session.owner, totpEnabled } }}>
      <WebInstanceSecurityContext.Provider value={security}>
        <WebNotificationTargets client={client} />
      </WebInstanceSecurityContext.Provider>
    </WebSessionContext.Provider>
  </QueryClientProvider>)
  click('External notifications')
  await screen.findByText('Manage targets')
  await waitFor(() => expect(fetch).toHaveBeenCalledWith(list, expect.objectContaining({ body: '{}', cache: 'no-store' })))
  await waitFor(() => expect(cache.isFetching()).toBe(0))
  function broadcast() {
    act(() => listeners.forEach(listener => listener(new MessageEvent('message', { data: 2 }))))
  }
  function input(command: string) {
    const call = fetch.mock.calls.find(([url]) => url === '/api/v1/rpc/instance_' + command + '_notification_target')
    expect(new Headers(call?.[1]?.headers).get('x-csrf-token')).toBe(security.csrfToken)
    return JSON.parse(String(call?.[1]?.body))
  }
  return { reply, fetch, input, messages, cache, broadcast }
}

afterEach(() => {
  setActiveCsrfToken(null)
  vi.unstubAllGlobals()
  applyLanguage('zh-CN')
})

describe('external notification targets', () => {
  it('offers only proof-protected deletion for unsupported channel records', async () => {
    const { input } = await setup([{ ...target, state: 'paused', template: null, pauseReason: 'configuration',
      destination: { kind: 'future', origin: '' } }])
    expect(screen.getByText(/Unsupported notification channel/)).toBeVisible()
    for (const name of ['Edit target', 'Reconfirm', 'Send test']) {
      expect(screen.queryByRole('button', { name })).toBeNull()
    }
    click('Delete target')
    enter('Current local password', 'sample')
    fireEvent.click(dialog().getByRole('button', { name: 'Delete target' }))
    expect(input('delete')).toEqual({ id: target.id, revision: 1, proof: { password: 'sample' } })
  })

  it('requires approval of each HTTP destination and sends the proof only in the save request', async () => {
    const { input, reply, cache, messages } = await setup([], true, true)
    click('Add target')
    enter('Local name', target.name)
    enter('Webhook URL', 'http://example.test:8080/secret-path')
    enter('Bearer token (optional)', 'sample-token')
    fireEvent.click(await screen.findByRole('checkbox', { name: /work@example.com/ }))
    expect(screen.getByRole('checkbox', { name: /me@pop3.example.com/ })).toHaveAttribute('aria-disabled', 'true')
    expect(screen.getByText('New messages: 2')).toBeVisible()
    enter('Current local password', '  local-password  ')
    enter('6-digit TOTP code or recovery code', '123456')
    click('Save target')
    expect(reply).not.toHaveBeenCalled()
    const consent = screen.getByRole('checkbox', { name: /I agree/ })
    fireEvent.click(consent)
    enter('Webhook URL', 'http://receiver.test/hook')
    expect(consent).not.toBeChecked()
    expect(screen.getByLabelText('Bearer token (optional)')).toHaveValue('')
    enter('Bearer token (optional)', 'new-token')
    fireEvent.click(consent)
    click('Save target')
    await waitFor(() => expect(messages).toHaveBeenCalledWith(2))
    expect(input('save')).toEqual({
      name: target.name, sources: [source], template: { title: 'MailX', text: 'New messages: {{count}}' },
      destination: { kind: 'webhook', url: { action: 'replace', value: 'http://receiver.test/hook' }, token: { action: 'replace', value: 'new-token' } },
      confirmHttp: true, proof: { password: 'local-password', totpCode: '123456' },
    })
    expect(reply).toHaveBeenCalledTimes(1)
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
    expect(JSON.stringify(cache.getQueryCache().getAll().map(query => [query.queryKey, query.state.data]))).not.toMatch(/new-token|local-password|receiver.test/)
  })

  it('tests only the saved revision with synthetic data and displays a localized receipt', async () => {
    const { reply, input } = await setup([target])
    reply.mockReturnValueOnce(success({ result: 'rateLimited' }))
    click('Send test')
    expect(dialog().getByText('[Test] MailX')).toBeVisible()
    expect(dialog().getByText('New: 2')).toBeVisible()
    enter('Current local password', 'test-proof')
    fireEvent.click(dialog().getByRole('button', { name: 'Send test' }))
    expect(await screen.findByText(/Test result · Rate limited/)).toBeVisible()
    expect(input('test')).toEqual({ id: target.id, revision: 1, proof: { password: 'test-proof' } })
  })

  it('bounds test delivery and reads back even if the browser goes offline while the body stalls', async () => {
    const { reply, fetch } = await setup([target])
    const response = success({ result: 'accepted' })
    vi.spyOn(response, 'json').mockReturnValue(new Promise(() => {}))
    reply.mockReturnValueOnce(response)
    click('Send test')
    enter('Current local password', 'test-proof')
    const reads = () => fetch.mock.calls.filter(([url]) => url === list).length
    const initial = reads()
    vi.useFakeTimers()
    try {
      fireEvent.click(dialog().getByRole('button', { name: 'Send test' }))
      await act(async () => { await vi.advanceTimersByTimeAsync(34_999) })
      expect(dialog().getByRole('button', { name: 'Cancel' })).toBeDisabled()
      onlineManager.setOnline(false)
      await act(async () => { await vi.advanceTimersByTimeAsync(1) })
      expect(dialog().getByRole('button', { name: 'Reload' })).toBeEnabled()
      expect(reads()).toBe(initial + 1)
    } finally {
      await act(async () => { onlineManager.setOnline(true) })
      vi.useRealTimers()
    }
    expect(reads()).toBe(initial + 2)
    expect(dialog().getByRole('button', { name: 'Send test' })).toBeDisabled()
    expect(dialog().queryByLabelText('Current local password')).toBeNull()
    expect(reply).toHaveBeenCalledOnce()
  })

  it('requires new credentials after a Feishu bot change and can explicitly remove signing', async () => {
    const destination = { kind: 'feishu', origin: 'https://open.feishu.cn', signingKeySet: true } as const
    const { reply, input } = await setup([{ ...target, destination, lastResult: 'feishuKeyword' }])
    expect(screen.getByText(/Signing enabled/)).toBeVisible()
    expect(screen.getByText(/keyword required by the Feishu bot/)).toBeVisible()
    click('Edit target')
    const url = 'https://open.feishu.cn/open-apis/bot/v2/hook/another'
    enter('Feishu webhook URL', url)
    expect(screen.getByLabelText('Signing key (optional)')).toBeRequired()
    click('Remove signing key')
    enter('Current local password', 'proof')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save').destination).toEqual({ kind: 'feishu', url: { action: 'replace', value: url }, signingKey: { action: 'clear' } })
  })

  it('discards other channel credentials on switch and checks WeCom message limits before saving', async () => {
    const { input, reply } = await setup([target])
    click('Edit target')
    enter('Bearer token (optional)', 'sample')
    await selectChannel('WeCom group bot')
    expect(dialog().queryByLabelText('Bearer token (optional)')).toBeNull()
    const url = 'https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=example'
    enter('WeCom webhook URL', url)
    enter('Notification text', 'a'.repeat(2048))
    expect(screen.getByText(/WeCom allows up to 2048 bytes/)).toBeVisible()
    expect(screen.getByRole('button', { name: 'Save target' })).toBeDisabled()
    enter('Notification text', 'New: {{count}}')
    enter('Current local password', 'proof')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save').destination).toEqual({ kind: 'wecom', url: { action: 'replace', value: url } })
  })

  it('preserves a negative Telegram chat ID exactly and requires a fresh token for a changed chat', async () => {
    const destination = { kind: 'telegram', origin: 'https://api.telegram.org', tokenSet: true } as const
    const { input, reply } = await setup([{ ...target, destination, state: 'paused', pauseReason: 'telegramMigration' }])
    expect(screen.getByText(/Telegram chat migrated/)).toBeVisible()
    click('Edit target')
    enter('Chat ID', '-4503599627370495')
    expect(screen.getByLabelText('Bot token')).toBeRequired()
    enter('Bot token', '123:example')
    enter('Current local password', 'proof')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save').destination).toEqual({ kind: 'telegram', chatId: { action: 'replace', value: '-4503599627370495' }, token: { action: 'replace', value: '123:example' } })
  })

  it('warns about device key exposure only for HTTP and binds approval to the chosen Bark gateway', async () => {
    const { input, reply } = await setup([{ ...target, destination: { kind: 'bark', origin: 'https://api.day.app' } }])
    click('Edit target')
    expect(dialog().queryByRole('checkbox', { name: /I agree/ })).toBeNull()
    enter('Bark server URL', 'http://gateway.example.test')
    expect(screen.getByLabelText('Device key')).toBeRequired()
    expect(screen.getByText(/Others on the network may see the device key/)).toBeVisible()
    enter('Device key', 'device-example')
    fireEvent.click(screen.getByRole('checkbox', { name: /I agree/ }))
    enter('Current local password', 'proof')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save')).toMatchObject({ confirmHttp: true, destination: { kind: 'bark', url: { action: 'replace', value: 'http://gateway.example.test' }, deviceKey: { action: 'replace', value: 'device-example' } } })
  })

  it('lets a paused Bark target keep its credentials while shortening a legacy alert', async () => {
    const { input, reply } = await setup([{
      ...target, state: 'paused', pauseReason: 'payloadTooLarge',
      destination: { kind: 'bark', origin: 'https://api.day.app' },
      template: { title: 'MailX', text: 'x'.repeat(4096) },
    }])
    expect(screen.getByText(/Shorten and save the template/)).toBeVisible()
    click('Edit target')
    expect(dialog().getByText(/A Bark notification can use up to 4096 bytes/)).toBeVisible()
    expect(dialog().getByRole('button', { name: 'Save target' })).toBeDisabled()
    enter('Notification text', 'Shorter')
    enter('Current local password', 'proof')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save').destination).toEqual({ kind: 'bark', url: { action: 'keep' }, deviceKey: { action: 'keep' } })
  })

  it('saves one ntfy topic anonymously and keeps topic values out of client caches', async () => {
    const { cache, input, reply } = await setup()
    click('Add target')
    await selectChannel('ntfy topic')
    expect(screen.getByText(/Publishing anonymously/)).toBeVisible()
    expect(screen.getByText(/All subscribers/)).toBeVisible()
    expect(screen.getByLabelText('Topic name')).toHaveValue('')
    enter('Local name', 'Mobile')
    enter('ntfy server URL', 'https://ntfy.sh')
    enter('Topic name', 'one,two')
    fireEvent.click(await screen.findByRole('checkbox', { name: /work@example.com/ }))
    enter('Current local password', 'sample')
    click('Save target')
    expect(screen.getByText(/Enter one non-reserved topic/)).toBeVisible()
    expect(reply).not.toHaveBeenCalled()
    enter('Topic name', 'work_mail-1')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save').destination).toEqual({
      kind: 'ntfy', url: { action: 'replace', value: 'https://ntfy.sh' },
      topic: { action: 'replace', value: 'work_mail-1' }, token: { action: 'clear' },
    })
    expect(JSON.stringify(cache.getQueryCache().getAll().map(query => [query.queryKey, query.state.data]))).not.toContain('work_mail-1')
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
  })

  it('requires new publishing credentials after a topic change and clears both fields on a service change', async () => {
    const destination = { kind: 'ntfy', origin: 'https://ntfy.sh', tokenSet: true } as const
    const { input, reply } = await setup([{ ...target, destination, lastResult: 'forbidden' }])
    expect(screen.getByText(/ntfy rejected the request/)).toBeVisible()
    click('Edit target')
    const token = screen.getByLabelText('Publishing token (optional)')
    const topic = screen.getByLabelText('Topic name')
    expect(topic).toHaveValue('')
    expect(token).not.toBeRequired()
    enter('Topic name', 'sample')
    expect(token).toBeRequired()
    enter('Publishing token (optional)', 'old-token')
    enter('ntfy server URL', 'http://ntfy:8080')
    expect(topic).toHaveValue('')
    expect(token).toHaveValue('')
    expect(topic).toBeRequired()
    expect(token).toBeRequired()
    expect(screen.getByText(/may see the topic, publishing token/)).toBeVisible()
    enter('Topic name', 'new-topic')
    enter('Publishing token (optional)', 'new-token')
    fireEvent.click(screen.getByRole('checkbox', { name: /I agree/ }))
    enter('Current local password', 'sample')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save')).toMatchObject({ confirmHttp: true, destination: {
      kind: 'ntfy', url: { action: 'replace', value: 'http://ntfy:8080' },
      topic: { action: 'replace', value: 'new-topic' }, token: { action: 'replace', value: 'new-token' },
    } })
  })

  it('explains visibility before a test and reports ntfy acceptance in Chinese', async () => {
    const destination = { kind: 'ntfy', origin: 'https://ntfy.sh', tokenSet: false } as const
    const { reply } = await setup([{ ...target, destination }])
    await act(async () => { await applyLanguage('zh-CN') })
    reply.mockReturnValueOnce(success({ result: 'accepted' }))
    click('发送测试通知')
    expect(dialog().getByText(/当前使用匿名发布/)).toBeVisible()
    expect(dialog().getByText(/服务也可能缓存历史消息/)).toBeVisible()
    enter('当前本地密码', 'sample')
    fireEvent.click(dialog().getByRole('button', { name: '发送测试通知' }))
    expect(await screen.findByText('测试结果 · ntfy 已接受')).toBeVisible()
  })

  it('preserves the non-sensitive draft on a cross-tab deletion and blocks stale writes', async () => {
    const targets = [target]
    const { reply, broadcast } = await setup(targets)
    click('Edit target')
    enter('Local name', 'Edited name')
    targets.length = 0
    broadcast()
    expect(await screen.findByText(/changed elsewhere/)).toBeVisible()
    expect(screen.getByLabelText('Local name')).toHaveValue('Edited name')
    expect(screen.getByRole('button', { name: 'Save target' })).toBeDisabled()
    click('Reload')
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByText(/Mailbox alerts/)).toBeNull()
    expect(reply).not.toHaveBeenCalled()
  })

  it('requires confirmation of a saved target before enabling, and clears the proof after a conflict', async () => {
    const { input, reply } = await setup([target])
    reply.mockReturnValueOnce(Response.json({ ok: false, error: { code: 'revision_conflict', message: 'server details' } }, { status: 409 }))
    click('Enable')
    expect(await dialog().findByText(account.emailAddress)).toBeVisible()
    expect(dialog().getByText(/Server → https:\/\/example.test/)).toBeVisible()
    enter('Current local password', 'proof')
    fireEvent.click(dialog().getByRole('button', { name: 'Enable' }))
    expect(await dialog().findByText(/changed elsewhere/)).toBeVisible()
    expect(input('enable')).toEqual({ id: target.id, revision: 1, proof: { password: 'proof' } })
    expect(screen.queryByText('server details')).toBeNull()
    expect(dialog().queryByLabelText('Current local password')).toBeNull()
    expect(dialog().getByRole('button', { name: 'Enable' })).toBeDisabled()
  })

  it('keeps stored secrets private and requires separate reconfirmation for a paused target', async () => {
    const { input, reply } = await setup([{ ...target, state: 'paused', pauseReason: 'settings' }])
    expect(screen.queryByRole('button', { name: 'Enable' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Send test' })).toBeNull()
    expect(screen.getByText(/Notification preferences were restored/)).toBeVisible()
    click('Edit target')
    expect(screen.getByLabelText('Webhook URL')).toHaveValue('')
    enter('Current local password', 'sample')
    enter('Local name', 'Updated')
    click('Save target')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('save').destination).toEqual({ kind: 'webhook', url: { action: 'keep' }, token: { action: 'keep' } })
    await waitFor(() => expect(screen.getByRole('button', { name: 'Reconfirm' })).toBeEnabled())
    click('Reconfirm')
    enter('Current local password', 'sample')
    fireEvent.click(dialog().getByRole('button', { name: 'Reconfirm' }))
    expect(input('reconfirm')).toEqual({ id: target.id, revision: 1, proof: { password: 'sample' } })
  })

  it('allows disabling just one target while mail is unavailable and requires proof for deletion', async () => {
    const { input, reply } = await setup([{ ...target, state: 'enabled' }], false)
    expect(screen.getByRole('button', { name: 'Add target' })).toBeDisabled()
    click('Disable')
    await waitFor(() => expect(reply).toHaveBeenCalledOnce())
    expect(input('disable')).toEqual({ id: target.id, revision: 1 })
    await waitFor(() => expect(screen.getByRole('button', { name: 'Delete target' })).toBeEnabled())
    click('Delete target')
    enter('Current local password', 'sample')
    fireEvent.click(dialog().getByRole('button', { name: 'Delete target' }))
    expect(input('delete')).toEqual({ id: target.id, revision: 1, proof: { password: 'sample' } })
  })
})
