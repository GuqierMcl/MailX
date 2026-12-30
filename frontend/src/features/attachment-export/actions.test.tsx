import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import * as http from '@/lib/http-client'
import { toast } from '@/components/ui/toast'
import { act, render, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import { AttachmentList } from '@/features/mail/attachment-list'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { WebSessionContext, type WebSession } from '@/features/web-auth/web-instance-security-context'
import { TitleBarSlotsProvider } from '@/features/window-chrome/title-bar'
import { Files } from './files'
import { Removal } from './removal'
import { ExportHost } from './actions'
import * as folders from './folders'
import { filters } from './history'

function fileReply(page: { accounts: unknown[]; items: { id: number }[] }, url: RequestInfo | URL, init?: RequestInit) {
  if (String(url).endsWith('/files/verify')) {
    const { id } = JSON.parse(String(init?.body))
    const entry = page.items.find(item => item.id === id)
    return Response.json({ ok: true, data: { folder: 'a', problem: null, shared: false, ...entry } })
  }
  const items = page.items.map(item => ({ ...item, folder: 'a', checked: false, problem: null, shared: null, recovery: undefined }))
  return Response.json({ ok: true, data: { accounts: page.accounts, hasMore: false, items } })
}

function reader(mode: 'enabled' | 'offline' | 'malformed' | 'error' | 'decrypted' | 'more') {
  const client = testClient()
  const files = ['one.txt', 'two.pdf', 'inline.png', ...(mode === 'more' ? ['three.txt'] : [])].map((filename, i) => ({
    filename, id: 'mail:' + i, size: 1024, mimeType: 'application/octet-stream', isInline: i === 2,
  }))
  const session: WebSession = {
    instanceId: 'test', sessionGeneration: 1, loginMethod: 'local',
    owner: { email: 'user@example.test', displayName: 'Test', totpEnabled: false },
    onLoggedOut: vi.fn(), notifyOtherTabs: vi.fn(), updateSession: vi.fn(),
  }
  const jobs = vi.fn()
  const settings = { revision: 2, enabled: true, independent: false, folder: { id: 'default', path: 'Default' } }
  setActiveCsrfToken('token')
  const fetch = vi.fn<typeof window.fetch>(async (url, init) => {
    const path = String(url).split('/attachment-exports/')[1]
    if (mode === 'malformed' && path === 'settings') return Response.json({ ok: true, data: {
      mounted: true, problem: null, settings: { ...settings, enabled: 'false', folder: { id: '', path: 'Invalid' } },
    } })
    if (mode === 'error') throw new Error('storage')
    if (path === 'jobs') jobs(JSON.parse(String(init?.body)), new Headers(init?.headers).get('X-CSRF-Token'))
    const data = path === 'jobs' ? { id: JSON.parse(String(init?.body)).requestId } : path === 'settings' ? { settings, mounted: mode !== 'offline', problem: null }
      : path === 'jobs/summary' ? { active: 0, attention: 0, latest: null }
      : path?.startsWith('directories?') ? { items: [{ id: 'a', path: 'A' }, { id: 'b', path: 'B' }], trail: [], hasMore: false } : []
    return Response.json({ ok: true, data })
  })
  vi.stubGlobal('fetch', fetch)
  const ui = (value: WebSession) => <WebSessionContext.Provider value={value}><TitleBarSlotsProvider><ExportHost client={client}>
    <AttachmentList client={client} emailId="mail" attachments={files} saveOne={mode === 'decrypted' ? vi.fn() : undefined} />
  </ExportHost></TitleBarSlotsProvider></WebSessionContext.Provider>
  const view = render(ui(session))
  const rotate = () => {
    setActiveCsrfToken('another-session')
    view.rerender(ui({ ...session, sessionGeneration: 2 }))
  }
  return { jobs, fetch, settings, client, rotate }
}
afterEach(() => { setActiveCsrfToken(null); vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe('server attachment exports', () => {
  it('keeps the reader and export events working if the destination dialog fails', async () => {
    const unsubscribe = vi.fn()
    const events = vi.spyOn(http, 'subscribeWebExports').mockReturnValue(unsubscribe)
    vi.spyOn(folders, 'FolderPicker').mockImplementation(() => { throw new Error('picker failed') })
    const { client, settings } = reader('enabled')
    await userEvent.click(await screen.findByText('转存到…'))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(unsubscribe).not.toHaveBeenCalled()
    settings.enabled = false
    act(() => events.mock.calls.at(-1)![1]({ settings: true }))
    await waitFor(() => expect(screen.queryByText('全部转存到服务器')).toBeNull())
    await userEvent.click(screen.getByRole('button', { name: '保存附件 one.txt' }))
    expect(client.saveAttachment).toHaveBeenCalledWith('mail', 'mail:0')
  })
  it('omits blank filters and trims search terms', () => {
    const form = document.createElement('form')
    form.innerHTML = '<input name="folder" value="   "><input name="name" value="  file  ">'
    expect(filters(form)).toBe('name=file')
  })
  it('blocks whitespace-only proof before submission and trims both fields', async () => {
    setActiveCsrfToken('token')
    const send = vi.fn<typeof window.fetch>(async () => Response.json({ ok: true, data: [{ id: 1, error: null }] }))
    vi.stubGlobal('fetch', send)
    const session: WebSession = {
      instanceId: 'test', sessionGeneration: 1, loginMethod: 'local',
      owner: { email: 'user@example.test', displayName: 'Test', totpEnabled: true },
      onLoggedOut: vi.fn(), notifyOtherTabs: vi.fn(), updateSession: vi.fn(),
    }
    render(<WebSessionContext.Provider value={session}>
      <Removal path="files/1/restore" targets={[{ id: 1, label: 'A/a' }]} close={vi.fn()} />
    </WebSessionContext.Provider>)
    const password = screen.getByLabelText(/密码/)
    const code = screen.getByLabelText(/动态验证码/)
    const submit = screen.getByRole('button', { name: '还原文件' })
    await userEvent.type(password, ' \u0085 ')
    await userEvent.type(code, '   ')
    await userEvent.click(submit)
    expect(password).toHaveValue('')
    await userEvent.type(password, ' \u0085local test\ufeff ')
    await userEvent.click(submit)
    expect(code).toHaveValue('')
    expect(send).not.toHaveBeenCalled()
    await userEvent.type(code, ' 123456 ')
    await userEvent.click(submit)
    expect(send).toHaveBeenCalledOnce()
    const proof = JSON.parse(String(send.mock.calls[0][1]?.body)).proof
    expect(proof.password).toBe('local test')
    expect(proof.totpCode).toBe('123456')
  })
  it('never offers a transfer for malformed settings, even with a truthy enabled flag', async () => {
    const { fetch, jobs, client } = reader('malformed')
    await waitFor(() => expect(fetch).toHaveBeenCalled())
    await userEvent.click(screen.getByRole('button', { name: '保存附件 one.txt' }))
    expect(client.saveAttachment).toHaveBeenCalledWith('mail', 'mail:0')
    expect(screen.queryByText('全部转存到服务器')).toBeNull()
    expect(jobs).not.toHaveBeenCalled()
  })
  it('submits the default action without a folder override or inline files', async () => {
    const { jobs } = reader('enabled')
    await userEvent.click(await screen.findByRole('button', { name: '全部转存到服务器' }))
    await waitFor(() => expect(jobs).toHaveBeenCalledWith({ requestId: expect.any(String), revision: 2, emailId: 'mail', attachmentIds: ['mail:0', 'mail:1'] }, 'token'))
  })
  it.each([true, false])('checks a lost reply by the original id without automatically resubmitting (known %s)', async known => {
    const { fetch, settings } = reader('enabled')
    const direct = await screen.findByRole('button', { name: '全部转存到服务器' })
    const writes: { requestId: string }[] = []
    const checked = vi.fn()
    fetch.mockImplementation(async (url, init) => {
      const path = String(url).split('/attachment-exports/')[1]
      if (path === 'jobs') {
        writes.push(JSON.parse(String(init?.body)))
        if (writes.length === 1) throw new Error('reply lost')
        return Response.json({ ok: true, data: { id: writes.at(-1)!.requestId } })
      }
      if (path === 'settings') return Response.json({ ok: true, data: { settings, mounted: true, problem: null } })
      if (path === 'jobs/summary') return Response.json({ ok: true, data: { active: 0, attention: 0, latest: null } })
      checked(path)
      return known ? Response.json({ ok: true, data: { job: { id: writes[0].requestId } } })
        : Response.json({ ok: false, error: { code: 'attachment_export', field: 'missing' } }, { status: 404 })
    })
    await userEvent.click(direct)
    await waitFor(() => expect(checked).toHaveBeenCalledWith('jobs/' + writes[0].requestId))
    expect(writes).toHaveLength(1)
    if (!known) {
      await userEvent.click(await screen.findByText('稍后处理'))
      await userEvent.click(direct)
      expect(writes).toHaveLength(1)
      await userEvent.click(await screen.findByText('按原请求重试'))
      await waitFor(() => expect(writes).toHaveLength(2))
      expect(writes[1]).toEqual(writes[0])
    }
    await waitFor(() => expect(direct).toBeEnabled())
    await userEvent.click(direct)
    await waitFor(() => expect(writes).toHaveLength(known ? 2 : 3))
    expect(writes.at(-1)!.requestId).not.toBe(writes[0].requestId)
  })
  it.each(['open', 'later', 'picker'])('forgets an old %s dialog on same-instance rotation without remounting the reader', async mode => {
    const { fetch, rotate, jobs } = reader('enabled')
    const direct = await screen.findByRole('button', { name: '全部转存到服务器' })
    const save = screen.getByRole('button', { name: '保存附件 one.txt' })
    if (mode === 'picker') {
      await userEvent.click(screen.getByText('转存到…'))
      await userEvent.click(await screen.findByLabelText('A'))
    } else {
      fetch.mockRejectedValueOnce(new Error('reply lost'))
      await userEvent.click(direct)
      const later = await screen.findByText('稍后处理')
      if (mode === 'later') await userEvent.click(later)
    }
    const count = fetch.mock.calls.length
    rotate()
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(screen.getByRole('button', { name: '保存附件 one.txt' })).toBe(save)
    await userEvent.click(await screen.findByRole('button', { name: '全部转存到服务器' }))
    await waitFor(() => expect(jobs).toHaveBeenCalledTimes(1))
    expect(jobs).toHaveBeenCalledWith(expect.objectContaining({ revision: 2 }), 'another-session')
    expect(fetch.mock.calls.slice(count).filter(([url]) => /jobs\/(?!summary)/.test(String(url)))).toHaveLength(0)
    expect(screen.queryByRole('dialog')).toBeNull()
  })
  it('retains the original request after a settings revision that leaves policy and destination unchanged', async () => {
    const events = vi.spyOn(http, 'subscribeWebExports')
    const { fetch, jobs, settings } = reader('enabled')
    const direct = await screen.findByRole('button', { name: '全部转存到服务器' })
    fetch.mockRejectedValueOnce(new Error('reply lost'))
    await userEvent.click(direct)
    const id = (await screen.findByRole('dialog')).querySelector('code')!.textContent
    await userEvent.click(screen.getByText('稍后处理'))
    settings.revision += 2
    settings.folder.path = 'Default renamed'
    act(() => { events.mock.calls.at(-1)![1]({ settings: true }) })
    await waitFor(() => expect(direct.title).toContain('Default renamed'))
    await userEvent.click(direct)
    expect(jobs).not.toHaveBeenCalled()
    await userEvent.click(await screen.findByText('按原请求重试'))
    await waitFor(() => expect(jobs).toHaveBeenCalledWith(expect.objectContaining({ requestId: id, revision: 2 }), 'token'))
  })
  it.each([['conflict', '名称已存在或设置已更改，请刷新后重试。'], ['missing', '文件或来源已不存在。'], ['source', '无法读取原附件，请确认邮件仍可用。']])('reports the direct submission error %s', async (field, message) => {
    const { fetch } = reader('enabled')
    const error = vi.spyOn(toast, 'error')
    const direct = await screen.findByRole('button', { name: '全部转存到服务器' })
    fetch.mockResolvedValueOnce(Response.json({ ok: false, error: { code: 'attachment_export', field } }, { status: field === 'conflict' ? 409 : 404 }))
    await userEvent.click(direct)
    await waitFor(() => expect(error).toHaveBeenCalledWith(message))
  })
  it('keeps the new session pending when the old submission settles late', async () => {
    const { fetch, rotate } = reader('enabled')
    const first = await screen.findByRole('button', { name: '全部转存到服务器' })
    let lose!: () => void
    fetch.mockImplementationOnce(() => new Promise((_resolve, reject) => { lose = () => reject(new Error('lost')) }))
    await userEvent.click(first)
    rotate()
    const next = await screen.findByRole('button', { name: '全部转存到服务器' })
    expect(next).toBeEnabled()
    let confirm!: () => void
    fetch.mockImplementationOnce((_url, init) => new Promise(resolve => {
      const { requestId } = JSON.parse(String(init?.body))
      confirm = () => resolve(Response.json({ ok: true, data: { id: requestId } }))
    }))
    await userEvent.click(next)
    await act(async () => lose())
    expect(next).toBeDisabled()
    expect(screen.queryByRole('dialog')).toBeNull()
    await act(async () => confirm())
    await waitFor(() => expect(next).toBeEnabled())
  })
  it.each(['policy', 'target'])('treats a changed %s as a separate request', async change => {
    const events = vi.spyOn(http, 'subscribeWebExports')
    const { fetch, jobs, settings } = reader('enabled')
    const direct = await screen.findByRole('button', { name: '全部转存到服务器' })
    fetch.mockRejectedValueOnce(new Error('reply lost'))
    await userEvent.click(direct)
    await userEvent.click(await screen.findByText('稍后处理'))
    settings.revision++
    if (change === 'target') settings.folder.id = 'next'
    else settings.independent = true
    settings.folder.path = 'Current'
    act(() => { events.mock.calls.at(-1)![1]({ settings: true }) })
    await waitFor(() => expect(direct.title).toContain('Current'))
    await userEvent.click(direct)
    await waitFor(() => expect(jobs).toHaveBeenCalledWith(expect.objectContaining({ revision: 3 }), 'token'))
    expect(screen.queryByRole('dialog')).toBeNull()
  })
  it('never checks or retries a lost request in the next session', async () => {
    const { fetch } = reader('enabled')
    const direct = await screen.findByRole('button', { name: '全部转存到服务器' })
    let fail!: () => void
    fetch.mockImplementationOnce(() => new Promise((_resolve, reject) => { fail = () => reject(new Error('lost')) }))
    await userEvent.click(direct)
    expect(direct).toBeDisabled()
    setActiveCsrfToken('another-session')
    await act(async () => fail())
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(fetch.mock.calls.filter(([url]) => /jobs\/(?!summary)/.test(String(url)))).toHaveLength(0)
    expect(fetch.mock.calls.filter(([url]) => String(url).endsWith('/jobs'))).toHaveLength(1)
  })
  it('names only the checked attachments when exporting part of a message', async () => {
    const { jobs } = reader('more')
    await userEvent.click(await screen.findByRole('button', { name: '选择下载…' }))
    await userEvent.click(await screen.findByRole('checkbox', { name: 'one.txt' }))
    await userEvent.click(screen.getByRole('checkbox', { name: 'three.txt' }))
    await userEvent.click(screen.getByRole('button', { name: '转存所选（2）' }))
    await waitFor(() => expect(jobs).toHaveBeenCalledWith(expect.objectContaining({ attachmentIds: ['mail:0', 'mail:3'] }), 'token'))
  })
  it('only submits checked attachments and explicit folders', async () => {
    const { jobs } = reader('enabled')
    await userEvent.click(await screen.findByText('转存到…'))
    const modal = within(await screen.findByRole('dialog'))
    expect(modal.getByText('开始转存')).toBeDisabled()
    for (const label of ['two.pdf', 'A', 'B']) await userEvent.click(await modal.findByLabelText(label))
    expect(modal.getByText(/1 个附件 × 2 个目录/)).toBeVisible()
    await userEvent.click(modal.getByText('开始转存'))
    await waitFor(() => expect(jobs).toHaveBeenCalledWith(expect.objectContaining({ attachmentIds: ['mail:0'], folders: ['a', 'b'] }), 'token'))
  })
  it('waits for the newly created folder before accepting a multi-folder export', async () => {
    const { jobs, fetch } = reader('enabled')
    await userEvent.click(await screen.findByText('转存到…'))
    const modal = within(await screen.findByRole('dialog'))
    await userEvent.click(await modal.findByLabelText('A'))
    await userEvent.type(modal.getByRole('textbox'), 'C')
    let finish!: (response: Response) => void
    fetch.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    await userEvent.click(modal.getByText('新建目录'))
    expect(modal.getByText('开始转存')).toBeDisabled()
    expect(jobs).not.toHaveBeenCalled()
    finish(Response.json({ ok: true, data: { id: 'c', path: 'C' } }))
    await modal.findByText(/2 个附件 × 2 个目录/)
    await userEvent.click(modal.getByText('开始转存'))
    await waitFor(() => expect(jobs).toHaveBeenCalledWith(expect.objectContaining({ folders: ['a', 'c'] }), 'token'))
  })
  it('requires a fresh selection when another session changed the destination', async () => {
    const events = vi.spyOn(http, 'subscribeWebExports')
    const { settings, jobs } = reader('enabled')
    await userEvent.click(await screen.findByText('转存到…'))
    const modal = within(await screen.findByRole('dialog'))
    await userEvent.click(await modal.findByLabelText('A'))
    settings.revision++
    act(() => { events.mock.calls.at(-1)![1]({ settings: true }) })
    expect(await modal.findByText(/转存设置或挂载已变化/)).toBeVisible()
    expect(modal.getByText('开始转存')).toBeDisabled()
    expect(jobs).not.toHaveBeenCalled()
  })
  it('labels local folders in both the filter and file rows', async () => {
    setActiveCsrfToken('token')
    const data = { accounts: [{ id: 'local-id', name: '', local: true }], items: [
      { id: 1, path: 'A', name: 'one.txt', account: 'local-id', created: 100, checked: true, shared: false, kind: 'copy', size: 42 },
    ] }
    vi.stubGlobal('fetch', vi.fn<typeof window.fetch>(async (url, init) => fileReply(data, url, init)))
    render(<Files />)
    expect(await screen.findByRole('option', { name: '本地文件夹' })).toHaveValue('local-id')
    expect(screen.getByRole('checkbox', { name: /本地文件夹/ })).toBeVisible()
    expect(screen.queryByText(/local-id/)).toBeNull()
  })
  it('checks for surviving copies before confirming removal and keeps the mailbox filter', async () => {
    setActiveCsrfToken('token')
    const page = { accounts: [{ id: 'm', name: 'My mailbox', local: false }], items: [
      { id: 3, path: 'A', name: 'one.txt', account: 'm', created: 100, checked: true, shared: true, kind: 'copy', size: 42 },
    ] }
    const calls = vi.fn<typeof window.fetch>(async (url, init) => {
      if (String(url).endsWith('/preview-delete')) {
        expect(JSON.parse(String(init?.body))).toEqual({ ids: [3] })
        return Response.json({ ok: true, data: { last: [3], interrupted: [] } })
      }
      return fileReply(page, url, init)
    })
    vi.stubGlobal('fetch', calls)
    render(<Files />)
    await userEvent.selectOptions(screen.getByRole('combobox'), await screen.findByText('My mailbox'))
    await userEvent.click(screen.getByText('筛选'))
    await userEvent.click(await screen.findByText(/硬链接，修改会影响其他位置/))
    expect(screen.getByRole('combobox')).toHaveValue('m')
    await userEvent.click(screen.getByText('删除选中位置 (1)'))
    expect(await screen.findByText(/最后一个已知位置/)).toBeVisible()
    expect(calls.mock.calls.some(([url]) => String(url).endsWith('/files/delete'))).toBe(false)
  })
  it.each([{ last: [] }, { last: [4], interrupted: [] }])('keeps removal disabled for an incomplete or unrelated preview %j', async preview => {
    setActiveCsrfToken('token')
    const calls = vi.fn(async () => Response.json({ ok: true, data: preview }))
    vi.stubGlobal('fetch', calls)
    render(<Removal path="files/delete" targets={[{ id: 3, label: 'A/one.txt' }]} close={vi.fn()} />)
    expect(await screen.findByText(/请求失败/)).toBeVisible()
    await userEvent.type(screen.getByLabelText(/密码/), 'local-test{Enter}')
    expect(screen.getByRole('button', { name: '删除选中位置' })).toBeDisabled()
    expect(calls).toHaveBeenCalledOnce()
  })
  it('refreshes a stale deletion preview and requires another confirmation', async () => {
    setActiveCsrfToken('token')
    let previews = 0
    const remove = vi.fn()
    const close = vi.fn()
    vi.stubGlobal('fetch', vi.fn<typeof window.fetch>(async (url, init) => {
      if (String(url).endsWith('/preview-delete')) {
        return Response.json({ ok: true, data: { last: previews++ ? [3] : [], interrupted: [] } })
      }
      remove(JSON.parse(String(init?.body)))
      if (remove.mock.calls.length === 1) {
        return Response.json({ ok: false, error: { code: 'attachment_export', field: 'review' } }, { status: 409 })
      }
      return Response.json({ ok: true, data: [{ id: 3, error: null }] })
    }))
    render(<Removal path="files/delete" targets={[{ id: 3, label: 'A/one.txt' }]} close={close} />)
    const password = screen.getByLabelText(/密码/)
    const submit = screen.getByRole('button', { name: '删除选中位置' })
    await userEvent.type(password, 'local-test')
    await userEvent.click(submit)
    expect(await screen.findByText(/最后一个已知位置/)).toBeVisible()
    expect(screen.getByText('新增风险 · 最后位置').closest('li')).toHaveTextContent('A/one.txt')
    expect(remove).toHaveBeenCalledTimes(1)
    expect(remove).toHaveBeenCalledWith(expect.objectContaining({ ids: [3], last: [] }))
    expect(password).toHaveValue('')
    expect(close).not.toHaveBeenCalled()
    const fresh = screen.getByLabelText(/密码/)
    expect(fresh).toHaveValue('')
    await userEvent.type(fresh, 'local-test')
    await userEvent.click(screen.getByRole('button', { name: '删除选中位置' }))
    await waitFor(() => expect(close).toHaveBeenCalledWith(true))
    expect(remove).toHaveBeenLastCalledWith(expect.objectContaining({ ids: [3], last: [3] }))
  })
  it.each(['还原文件', '继续删除'])('requires fresh proof for interrupted removal via %s', async action => {
    setActiveCsrfToken('token')
    const submitted = vi.fn()
    const data = { accounts: [], items: ['staged', 'blocked', 'missing'].map((recovery, i) => ({
      id: i + 1, path: 'A', name: i + '.txt', account: 'm', created: 100, checked: true, kind: 'copy', size: 42, recovery,
    })) }
    vi.stubGlobal('fetch', vi.fn<typeof window.fetch>(async (url, init) => {
      if (String(url).endsWith('/preview-delete')) return Response.json({ ok: true, data: { last: [1], interrupted: [1] } })
      if (init?.method !== 'POST' || String(url).endsWith('/files/verify')) return fileReply(data, url, init)
      submitted(String(url).split('/attachment-exports/')[1], JSON.parse(String(init.body)))
      return Response.json({ ok: true, data: [{ id: 1, error: null }] })
    }))
    render(<Files />)
    for (const box of await screen.findAllByRole('checkbox')) expect(box).toBeDisabled()
    await waitFor(() => expect(screen.getAllByText('继续删除')).toHaveLength(2))
    expect(screen.getAllByText('还原文件')).toHaveLength(1)
    await userEvent.click(screen.getAllByText(action)[0])
    const modal = within(await screen.findByRole('dialog'))
    if (action === '继续删除') expect(await modal.findByText('上次删除中断')).toBeVisible()
    expect(submitted).not.toHaveBeenCalled()
    await userEvent.type(modal.getByLabelText(/密码/), 'local-test')
    await userEvent.click(modal.getByRole('button', { name: action }))
    const proof = { password: 'local-test', totpCode: null }
    if (action === '还原文件') expect(submitted).toHaveBeenCalledWith('files/1/restore', { proof })
    else expect(submitted).toHaveBeenCalledWith('files/delete', { ids: [1], interrupted: [1], last: [1], proof })
  })
  it.each(['offline', 'error', 'decrypted'] as const)('keeps reading and saving available when %s', async mode => {
    const { fetch } = reader(mode)
    await waitFor(() => expect(fetch).toHaveBeenCalled())
    expect(screen.queryByText('全部转存到服务器')).toBeNull()
    expect(screen.getByRole('button', { name: '保存附件 one.txt' })).toBeEnabled()
    expect(screen.getByText('two.pdf')).toBeVisible()
  })
})
