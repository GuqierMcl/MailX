import { QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@/test/render'
import { mockResync } from '@/test/resync'
import { afterEach, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { CONFIRM_GUARD_MS } from '@/features/composer/send-button'
import { untouchedFingerprint } from '@/features/composer/draft-html'
import { AUTOSAVE_DELAY_MS, useDraftEditor, type DraftEditor } from '@/features/composer/use-draft-editor'
import type { Draft, DraftChanged, OutboxItem, Template } from '@/generated/accounts'
import { createHttpClient } from '@/lib/http-client'
import { MailxClientError } from '@/lib/mailx-client'
import { createQueryClient } from '@/lib/query-client'
import { mockMissingRandomUUID, uuidV4Pattern } from '@/test/crypto'
import { FloatingComposer } from './floating-composer'
import { InlineComposerPane } from './inline-composer'
import { useComposeActions } from './use-compose'
import { useInlineComposer, type InlineComposerSurface } from './use-inline-composer'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  transport: 'http',
  supports: () => false,
}))

const draft = '11111111-1111-4111-8111-111111111111'
const otherDraft = '22222222-2222-4222-8222-222222222222'

function openTab() {
  const client = createHttpClient()
  const cache = createQueryClient()
  const resync = vi.spyOn(client, 'onResync')
  const hook = renderHook(() => useInlineComposer(client, { onShow: vi.fn(), onContinue: vi.fn() }), {
    wrapper: ({ children }) => <QueryClientProvider client={cache}>{children}</QueryClientProvider>,
  })
  return {
    show: (id: string) => act(() => hook.result.current.show(id, true, 'floating')),
    close: () => act(() => hook.result.current.close()),
    reconnect: () => act(() => resync.mock.lastCall![0]()),
    unmount: hook.unmount,
  }
}

function recordReports() {
  vi.useFakeTimers()
  const fetch = vi.spyOn(window, 'fetch').mockImplementation(async () => Response.json({ ok: true, data: null }))
  return () => fetch.mock.calls.map(([url, init]) => {
    expect(url).toBe('/api/v1/rpc/composer_set_inline')
    expect(init?.method).toBe('POST')
    const report = JSON.parse(String(init?.body))
    if (report.draftId === null) expect(init?.keepalive).toBe(true)
    return report
  })
}

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
})

function pendingDraft<T = Draft>() {
  let resolve!: (value: T) => void
  let reject!: (cause: unknown) => void
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail })
  return { promise, resolve, reject }
}

const initialDraft: Draft = {
  id: draft, accountId: otherDraft, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null,
  to: [], cc: [], bcc: [], subject: 'Original', bodyHtml: '<p>Original</p>', bodyText: 'Original',
  inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z', revision: 1, attachments: [],
}

async function showEditor(surface: InlineComposerSurface = 'inline', initial = initialDraft, { withSignature, templates }: { withSignature?: boolean; templates?: Template[] } = {}) {
  const account = exampleAccount({ id: initialDraft.accountId })
  const client = testClient([account])
  client.getDraft.mockResolvedValue(initial)
  if (templates) client.listTemplates.mockResolvedValue({ templates, defaults: [], accountDefaults: [] })
  if (withSignature) client.listSignatures.mockResolvedValue({
    signatures: [{ id: 'team', name: 'Team', bodyHtml: '<p>Team</p>', bodyText: 'Team', editorMode: 'visual', images: [], isDefault: false, createdAt: '', updatedAt: '' }],
    accountDefaults: [], replyDefault: { mode: 'followNew' }, accountReplyDefaults: [],
  })
  const resync = mockResync(client)
  const listeners = new Set<(event: DraftChanged) => void>()
  client.onDrafts.mockImplementation((listener) => {
    listeners.add(listener)
    return () => { listeners.delete(listener) }
  })
  const emit = (change: DraftChanged['change'], reverse = false) => act(() => {
    const handlers = [...listeners]
    if (reverse) handlers.reverse()
    for (const listener of handlers) listener({ draftId: draft, accountId: otherDraft, change })
  })
  function Host() {
    const inline = useInlineComposer(client, { onShow: vi.fn(), onContinue: vi.fn() })
    const actions = useComposeActions(client, [account], null, { mode: 'floating', inline })
    if (!inline.current) return <button onClick={() => inline.show(draft, false, surface)}>Open</button>
    return <>
      <button onClick={() => void actions.openDraft(draft)}>Float</button>
      <button onClick={() => void actions.openDraft(otherDraft)}>Other draft</button>
      <InlineComposerPane client={client} inline={inline} accounts={[account]} />
      <FloatingComposer client={client} inline={inline} accounts={[account]} />
    </>
  }
  render(<Host />)
  fireEvent.click(screen.getByText('Open'))
  const subject = await screen.findByRole('textbox', { name: '主题' })
  const close = () => fireEvent.click(screen.getByRole('button', { name: '关闭' }))
  const reconnect = () => act(async () => resync())
  return { client, subject, close, reconnect, emit }
}

const missing = new MailxClientError({ code: 'notFound', message: 'missing', field: null })
const locked = new MailxClientError({ code: 'draftLocked', message: 'queued', field: null })

function unloadPrevented() {
  const unload = new Event('beforeunload', { cancelable: true })
  window.dispatchEvent(unload)
  return unload.defaultPrevented
}

it.each(['unload', 'close', 'Float', 'Other draft'])('guards pending Web edits while the draft is queued (%s)', async (action) => {
  const { client, subject, close, emit } = await showEditor()
  fireEvent.change(subject, { target: { value: 'Local edit' } })
  emit('locked')
  expect(subject).toBeDisabled()
  if (action === 'unload') expect(unloadPrevented()).toBe(true)
  else if (action === 'close') await act(async () => { close() })
  else await act(async () => { fireEvent.click(screen.getByText(action)) })
  expect(subject).toBeInTheDocument()
  expect(subject).toHaveValue('Local edit')
  expect(client.getDraft).toHaveBeenCalledOnce()
  expect(client.updateDraft).not.toHaveBeenCalled()
  emit('unlocked')
  client.updateDraft.mockResolvedValue({ ...initialDraft, subject: 'Local edit', revision: 2 })
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ subject: 'Local edit', expectedRevision: 1 }))
})

it.each([false, true])('keeps a deleted floating draft with pending edits for copying (reversed listeners: %s)', async (reverse) => {
  const { client, subject, close, emit } = await showEditor('floating')
  fireEvent.change(subject, { target: { value: 'Copy this' } })
  emit('deleted', reverse)
  expect(subject).toBeInTheDocument()
  expect(subject).toHaveAttribute('readonly')
  expect(subject).toHaveValue('Copy this')
  expect(screen.getByText('这份草稿已不存在')).toBeVisible()
  expect(unloadPrevented()).toBe(true)
  await act(async () => { fireEvent.click(screen.getByText('Other draft')) })
  expect(subject).toBeInTheDocument()
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(unloadPrevented()).toBe(false)
  expect(client.updateDraft).not.toHaveBeenCalled()
})

it.each(['Float', 'Other draft'])('protects removed input from navigation until explicitly closed (%s)', async (action) => {
  const { client, subject, close, emit } = await showEditor()
  fireEvent.change(subject, { target: { value: 'Copy before closing' } })
  emit('deleted')
  await act(async () => { fireEvent.click(screen.getByText(action)) })
  expect(subject).toBeInTheDocument()
  expect(subject).toHaveValue('Copy before closing')
  expect(unloadPrevented()).toBe(true)
  expect(client.getDraft).toHaveBeenCalledOnce()
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.updateDraft).not.toHaveBeenCalled()
})

it('keeps the current draft when navigation first discovers the deletion during flush', async () => {
  const { client, subject, close } = await showEditor()
  client.updateDraft.mockRejectedValue(missing)
  fireEvent.change(subject, { target: { value: 'My last edit' } })
  await act(async () => { fireEvent.click(screen.getByText('Other draft')) })
  expect(subject).toBeInTheDocument()
  expect(subject).toHaveValue('My last edit')
  expect(subject).toHaveAttribute('readonly')
  expect(client.getDraft).toHaveBeenCalledOnce()
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.updateDraft).toHaveBeenCalledOnce()
})

it('closes a deleted floating draft with no pending edits', async () => {
  const { emit } = await showEditor('floating')
  emit('deleted')
  expect(screen.getByText('Open')).toBeVisible()
})

it('keeps a deleted floating draft visible through a late save response', async () => {
  const { client, subject, emit } = await showEditor('floating')
  const write = pendingDraft()
  client.updateDraft.mockReturnValueOnce(write.promise)
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.change(subject, { target: { value: 'Pending write' } })
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledOnce()
  emit('deleted')
  await act(async () => write.resolve({ ...initialDraft, revision: 2 }))
  expect(subject).toBeInTheDocument()
  expect(subject).toHaveValue('Pending write')
  expect(subject).toHaveAttribute('readonly')
})

it('ignores a stale draftLocked save response after the queue released the draft', async () => {
  const client = testClient()
  const notice = vi.fn()
  const write = pendingDraft()
  client.getDraft.mockResolvedValue(initialDraft)
  client.updateDraft.mockReturnValueOnce(write.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft, notice))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  const emit = client.onDrafts.mock.lastCall![0]
  await act(async () => {
    result.current.update({ subject: 'Keep editing' })
    const saving = result.current.flush()
    emit({ draftId: draft, accountId: otherDraft, change: 'locked' })
    emit({ draftId: draft, accountId: otherDraft, change: 'unlocked' })
    write.reject(locked)
    expect(await saving).toEqual({ ok: false })
  })
  expect(result.current.readOnly).toBe(false)
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(result.current.fields?.subject).toBe('Keep editing')
  expect(notice).not.toHaveBeenCalled()
  client.updateDraft.mockResolvedValue({ ...initialDraft, subject: 'Keep editing', revision: 2 })
  await act(async () => result.current.retry())
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 1, subject: 'Keep editing' }))
  expect(result.current.hasUnsavedChanges()).toBe(false)
})

it.each([
  { method: 'removeAttachment', run: (editor: DraftEditor) => editor.removeAttachment('file') },
  { method: 'applyDraftSignature', run: (editor: DraftEditor) => editor.applySignature('signature') },
  { method: 'applyDraftTemplate', run: (editor: DraftEditor) => editor.applyTemplate('template') },
  { method: 'deleteDraft', run: (editor: DraftEditor) => editor.remove() },
] as const)('ignores stale draftLocked from $method while respecting a current rejection', async ({ method, run }) => {
  const client = testClient()
  const response = pendingDraft<never>()
  client.getDraft.mockResolvedValue(initialDraft)
  const command = client[method]
  command.mockReturnValueOnce(response.promise).mockRejectedValueOnce(locked)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  const emit = client.onDrafts.mock.lastCall![0]
  if (method === 'deleteDraft') act(() => result.current.update({ subject: 'Unsaved before discard' }))
  let writing!: Promise<unknown>
  act(() => { writing = run(result.current) })
  await waitFor(() => expect(command).toHaveBeenCalledOnce())
  await act(async () => {
    emit({ draftId: draft, accountId: otherDraft, change: 'locked' })
    emit({ draftId: draft, accountId: otherDraft, change: 'unlocked' })
    response.reject(locked)
    await expect(writing).rejects.toBe(locked)
  })
  expect(result.current.readOnly).toBe(false)
  if (method === 'deleteDraft') {
    expect(result.current.fields?.subject).toBe('Unsaved before discard')
    expect(result.current.hasUnsavedChanges()).toBe(true)
  }
  await act(async () => { await expect(run(result.current)).rejects.toBe(locked) })
  expect(result.current.readOnly).toBe(true)
})

it.each([false, true])('keeps edits unlocked when a discard returns draftLocked after reconnect (saw lock: %s)', async (sawLock) => {
  const client = testClient()
  const reconnect = mockResync(client)
  const discard = pendingDraft<void>()
  client.getDraft.mockResolvedValue(initialDraft)
  client.deleteDraft.mockReturnValueOnce(discard.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  act(() => result.current.update({ subject: 'Local edit' }))
  let removing!: Promise<void>
  act(() => { removing = result.current.remove() })
  if (sawLock) act(() => client.onDrafts.mock.lastCall![0]({ draftId: draft, accountId: otherDraft, change: 'locked' }))
  await act(async () => reconnect())
  expect(result.current.readOnly).toBe(true)
  act(() => result.current.update({ subject: 'Late edit' }))
  await act(async () => {
    discard.reject(locked)
    await expect(removing).rejects.toBe(locked)
  })
  expect(result.current.readOnly).toBe(false)
  expect(result.current.fields?.subject).toBe('Local edit')
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(result.current.revision()).toBe(initialDraft.revision)
  expect(client.listOutbox).toHaveBeenCalledOnce()
  expect(client.getDraft).toHaveBeenCalledOnce()
})

it('checks a clean draft for missed deletion after a discard fails across reconnect', async () => {
  const client = testClient()
  const reconnect = mockResync(client)
  const discard = pendingDraft<void>()
  client.getDraft.mockResolvedValueOnce(initialDraft).mockRejectedValueOnce(missing)
  client.deleteDraft.mockReturnValueOnce(discard.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let removing!: Promise<void>
  act(() => { removing = result.current.remove() })
  await act(async () => reconnect())
  expect(client.getDraft).toHaveBeenCalledOnce()
  await act(async () => {
    discard.reject(new Error('Disconnected'))
    await expect(removing).rejects.toThrow('Disconnected')
  })
  expect(result.current.gone).toBe(true)
})

it('ignores stale draftLocked from a queue request after an unlock', async () => {
  const { client, subject, emit } = await showEditor('inline', {
    ...initialDraft, to: [{ name: null, address: 'recipient@example.org' }],
  })
  const response = pendingDraft<OutboxItem>()
  client.queueSend.mockReturnValueOnce(response.promise)
  fireEvent.click(screen.getByRole('button', { name: '发送' }))
  const confirm = await screen.findByRole('button', { name: '确认发送' })
  vi.spyOn(Date, 'now').mockReturnValue(Date.now() + CONFIRM_GUARD_MS + 1)
  fireEvent.click(confirm)
  expect(client.queueSend).toHaveBeenCalledOnce()
  emit('locked')
  emit('unlocked')
  await act(async () => response.reject(locked))
  expect(subject).toBeEnabled()
  expect(screen.queryByText('这封邮件已经在发送队列中。')).not.toBeInTheDocument()
})

it('keeps unsaved text available to copy after a missed deletion and allows closing without another save', async () => {
  const { client, subject, close } = await showEditor()
  client.updateDraft.mockRejectedValue(missing)
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.change(subject, { target: { value: 'Keep this input' } })
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(screen.getByText('这份草稿已不存在')).toBeVisible()
  expect(subject).toHaveValue('Keep this input')
  expect(subject).toHaveAttribute('readonly')
  expect(unloadPrevented()).toBe(true)
  vi.useRealTimers()
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.updateDraft).toHaveBeenCalledOnce()
  expect(client.deleteDraft).not.toHaveBeenCalled()
})

it('leaves when the closing flush itself discovers deletion', async () => {
  const { client, subject, close } = await showEditor()
  client.updateDraft.mockRejectedValue(missing)
  fireEvent.change(subject, { target: { value: 'Last edit' } })
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.updateDraft).toHaveBeenCalledOnce()
  expect(client.deleteDraft).not.toHaveBeenCalled()
})

it('keeps a close action when reconnect discovers that the clean draft was deleted', async () => {
  const { client, close, reconnect } = await showEditor()
  client.getDraft.mockRejectedValue(missing)
  await reconnect()
  expect(screen.getByText('这份草稿已不存在')).toBeVisible()
  expect(unloadPrevented()).toBe(false)
  close()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.updateDraft).not.toHaveBeenCalled()
  expect(client.deleteDraft).not.toHaveBeenCalled()
})

async function confirmDiscard() {
  fireEvent.click(screen.getByRole('button', { name: '丢弃' }))
  const dialog = await screen.findByRole('alertdialog')
  fireEvent.click(within(dialog).getByRole('button', { name: '丢弃' }))
  await waitFor(() => expect(dialog).not.toBeInTheDocument())
}

it.each(['success', 'notFound', 'failure'])('freezes Web editing across reconnect until a confirmed discard settles (%s)', async (outcome) => {
  const { client, subject, reconnect, emit } = await showEditor()
  const discard = pendingDraft<void>()
  client.deleteDraft.mockReturnValueOnce(discard.promise)
  fireEvent.change(subject, { target: { value: 'Before discard' } })
  await confirmDiscard()
  expect(client.deleteDraft).toHaveBeenCalledExactlyOnceWith(draft, 1)
  expect(subject).toBeDisabled()
  emit('locked')
  await reconnect()
  expect(subject).toBeDisabled()
  expect(screen.queryByText('已在发送队列中')).not.toBeInTheDocument()
  emit('unlocked')
  expect(subject).toBeDisabled()
  fireEvent.change(subject, { target: { value: 'Late edit' } })
  expect(subject).toHaveValue('Before discard')
  await act(async () => {
    if (outcome === 'success') discard.resolve()
    else discard.reject(outcome === 'notFound' ? missing : new Error('Disconnected'))
  })
  expect(client.updateDraft).not.toHaveBeenCalled()
  if (outcome === 'failure') {
    expect(subject).toBeEnabled()
    expect(subject).toHaveValue('Before discard')
    expect(unloadPrevented()).toBe(true)
    fireEvent.change(subject, { target: { value: 'After failure' } })
    expect(subject).toHaveValue('After failure')
  } else {
    expect(await screen.findByText('Open')).toBeVisible()
  }
})

it('shows the conflicting draft before a second manual discard can name its revision', async () => {
  const { client } = await showEditor()
  client.deleteDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
  client.getDraft.mockResolvedValue({ ...initialDraft, revision: 4, subject: 'Review before deleting' })
  await confirmDiscard()
  expect(await screen.findByDisplayValue('Review before deleting')).toBeVisible()
  expect(client.deleteDraft).toHaveBeenCalledExactlyOnceWith(draft, 1)
  await confirmDiscard()
  expect(await screen.findByText('Open')).toBeVisible()
  expect(client.deleteDraft.mock.calls).toEqual([[draft, 1], [draft, 4]])
})

it('restores a missed lock and unlock, but ignores queue reads predating a new lock event', async () => {
  const client = testClient()
  const reconnect = mockResync(client)
  client.getDraft.mockResolvedValue(initialDraft)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  const entry = { draftId: draft, state: 'unknown', resolution: null } as OutboxItem
  client.listOutbox.mockResolvedValueOnce([entry])
  await act(async () => reconnect())
  expect(result.current.readOnly).toBe(true)
  client.getDraft.mockResolvedValue({ ...initialDraft, subject: 'Released', revision: 2 })
  client.listOutbox.mockResolvedValueOnce([{ ...entry, state: 'failed' }])
  await act(async () => reconnect())
  expect(result.current.readOnly).toBe(false)
  expect(result.current.fields?.subject).toBe('Released')
  let finish!: (items: OutboxItem[]) => void
  client.listOutbox.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
  act(reconnect)
  act(() => client.onDrafts.mock.lastCall![0]({ draftId: draft, accountId: otherDraft, change: 'locked' }))
  await act(async () => finish([]))
  expect(result.current.readOnly).toBe(true)
})

it('keeps edits and their original revision across a late resync, a failed write and a missed unlock', async () => {
  const client = testClient()
  const reconnect = mockResync(client)
  client.getDraft.mockResolvedValue(initialDraft)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  const late = pendingDraft()
  client.getDraft.mockReturnValueOnce(late.promise)
  act(reconnect)
  act(() => result.current.update({ subject: 'My input' }))
  await act(async () => late.resolve({ ...initialDraft, subject: 'Remote', revision: 2 }))
  client.updateDraft.mockRejectedValueOnce(locked)
  await act(async () => { expect(await result.current.flush()).toEqual({ ok: false }) })
  expect(result.current.readOnly).toBe(true)
  await act(async () => { expect(await result.current.flush()).toEqual({ ok: false }) })
  await act(async () => reconnect())
  expect(result.current.readOnly).toBe(false)
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(result.current.fields?.subject).toBe('My input')
  expect(client.getDraft).toHaveBeenCalledTimes(2)
  expect(client.updateDraft).toHaveBeenCalledOnce()
  client.updateDraft.mockResolvedValue({ ...initialDraft, subject: 'My input', revision: 2 })
  await act(async () => result.current.retry())
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 1, subject: 'My input' }))
  expect(result.current.hasUnsavedChanges()).toBe(false)
})

it.each(['autosave', 'close', 'send'])('keeps edits after a lost Web save response on %s', async (action) => {
  const initial = { ...initialDraft, to: [{ name: null, address: 'recipient@example.org' }] }
  const { client, subject, close } = await showEditor('inline', initial)
  const saved = { ...initial, subject: 'First', revision: 2 }
  client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'transport', message: 'response lost', field: null }))
    .mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'stale revision', field: null }))
  client.getDraft.mockResolvedValue(saved)
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.change(subject, { target: { value: 'First' } })
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledOnce()
  fireEvent.change(subject, { target: { value: 'First and second' } })
  await act(async () => {
    if (action === 'close') close()
    else if (action === 'send') fireEvent.click(screen.getByRole('button', { name: '发送' }))
    else await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS)
  })
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 1, subject: 'First and second' }))
  expect(subject).toBeVisible()
  expect(subject).toHaveValue('First and second')
  expect(unloadPrevented()).toBe(true)
  expect(screen.queryByRole('button', { name: '确认发送' })).not.toBeInTheDocument()
  expect(client.queueSend).not.toHaveBeenCalled()
  if (action === 'send') expect(screen.getByText(/草稿尚未保存成功/)).toBeVisible()
  fireEvent.click(screen.getByRole('button', { name: '重试' }))
  const dialog = within(screen.getByRole('alertdialog'))
  await act(async () => { fireEvent.click(dialog.getByRole('button', { name: '重新加载' })) })
  expect(subject).toHaveValue('First')
  expect(screen.queryByText(/草稿尚未保存成功/)).not.toBeInTheDocument()
  expect(client.updateDraft).toHaveBeenCalledTimes(2)
})

it.each(['during', 'after'])('autosaves edits made %s a Web save that never reached the server', async (timing) => {
  const client = testClient()
  const first = pendingDraft()
  client.getDraft.mockResolvedValue(initialDraft)
  client.updateDraft.mockReturnValueOnce(first.promise)
    .mockResolvedValueOnce({ ...initialDraft, subject: 'Latest', revision: 2 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  vi.useFakeTimers()
  act(() => result.current.update({ subject: 'First' }))
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledOnce()
  const edit = () => act(() => result.current.update({ subject: 'Latest' }))
  if (timing === 'during') edit()
  await act(async () => first.reject(new MailxClientError({ code: 'transport', message: 'offline', field: null })))
  expect(result.current.hasUnsavedChanges()).toBe(true)
  if (timing === 'after') edit()
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledTimes(2)
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 1, subject: 'Latest' }))
  expect(result.current.status).toBe('saved')
  expect(result.current.revision()).toBe(2)
  expect(result.current.hasUnsavedChanges()).toBe(false)
  expect(result.current.hasSaveConflict()).toBe(false)
})

it.each(['saved', 'offline', 'conflict'])('runs an overdue Web autosave once after a slow write loses its response (%s)', async (outcome) => {
  const client = testClient()
  const first = pendingDraft()
  const offline = new MailxClientError({ code: 'transport', message: 'offline', field: null })
  client.getDraft.mockResolvedValue(initialDraft)
  client.updateDraft.mockReturnValueOnce(first.promise)
  if (outcome === 'saved') client.updateDraft.mockResolvedValue({ ...initialDraft, subject: 'Latest', revision: 2 })
  else if (outcome === 'offline') client.updateDraft.mockRejectedValue(offline)
  else client.updateDraft.mockRejectedValue(new MailxClientError({ code: 'conflict', message: 'stale revision', field: null }))
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  vi.useFakeTimers()
  act(() => result.current.update({ subject: 'First' }))
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  act(() => result.current.update({ subject: 'Latest' }))
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledOnce()
  await act(async () => {
    first.reject(offline)
    await vi.advanceTimersByTimeAsync(10 * AUTOSAVE_DELAY_MS)
  })
  expect(client.updateDraft).toHaveBeenCalledTimes(2)
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 1, subject: 'Latest' }))
  expect(result.current.fields?.subject).toBe('Latest')
  expect(result.current.status).toBe(outcome === 'saved' ? 'saved' : 'failed')
  expect(result.current.hasUnsavedChanges()).toBe(outcome !== 'saved')
  expect(result.current.hasSaveConflict()).toBe(outcome === 'conflict')
})

it.each(['retry', 'edit'])('clears the Web send warning only after a successful save (%s)', async (action) => {
  const initial = { ...initialDraft, to: [{ name: null, address: 'recipient@example.org' }] }
  const { client, subject } = await showEditor('inline', initial)
  const next = pendingDraft()
  client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'transport', message: 'offline', field: null }))
    .mockReturnValueOnce(next.promise)
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.change(subject, { target: { value: 'First' } })
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '发送' })) })
  expect(screen.getByText(/草稿尚未保存成功/)).toBeVisible()
  if (action === 'retry') fireEvent.click(screen.getByRole('button', { name: '重试' }))
  else {
    fireEvent.change(subject, { target: { value: 'Latest' } })
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  }
  expect(client.updateDraft).toHaveBeenCalledTimes(2)
  expect(screen.getByText(/草稿尚未保存成功/)).toBeVisible()
  await act(async () => { next.resolve({ ...initial, subject: action === 'retry' ? 'First' : 'Latest', revision: 2 }) })
  expect(screen.getByText('已保存')).toBeVisible()
  expect(screen.queryByText(/草稿尚未保存成功/)).not.toBeInTheDocument()
  expect(unloadPrevented()).toBe(false)
  expect(client.queueSend).not.toHaveBeenCalled()
})

it('keeps the missing recipient warning after Web autosave succeeds', async () => {
  const { client, subject } = await showEditor()
  client.updateDraft.mockResolvedValue({ ...initialDraft, subject: 'Latest', revision: 2 })
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.change(subject, { target: { value: 'Latest' } })
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '发送' })) })
  expect(screen.getByText(/请至少填写一个收件人/)).toBeVisible()
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(screen.getByText('已保存')).toBeVisible()
  expect(screen.getByText(/请至少填写一个收件人/)).toBeVisible()
})

it.each(['close', 'send'])('flushes new Web input on %s before the timer fires even if an older write fails', async (action) => {
  const initial = { ...initialDraft, to: [{ name: null, address: 'recipient@example.org' }] }
  const { client, subject, close } = await showEditor('inline', initial)
  const first = pendingDraft()
  client.updateDraft.mockReturnValueOnce(first.promise).mockResolvedValue({ ...initial, subject: 'Latest', revision: 2 })
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  fireEvent.change(subject, { target: { value: 'First' } })
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  fireEvent.change(subject, { target: { value: 'Latest' } })
  await act(async () => {
    await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS - 1)
    if (action === 'close') close()
    else fireEvent.click(screen.getByRole('button', { name: '发送' }))
  })
  expect(client.updateDraft).toHaveBeenCalledOnce()
  await act(async () => first.reject(new MailxClientError({ code: 'transport', message: 'offline', field: null })))
  expect(client.updateDraft).toHaveBeenCalledTimes(2)
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 1, subject: 'Latest' }))
  expect(client.queueSend).not.toHaveBeenCalled()
  if (action === 'close') expect(screen.getByText('Open')).toBeVisible()
  else expect(screen.getByText('已保存')).toBeVisible()
})

it.each(['applyDraftSignature', 'applyDraftTemplate'] as const)('keeps new Web edits after losing the response to %s', async (method) => {
  const client = testClient()
  client.getDraft.mockResolvedValueOnce(initialDraft).mockResolvedValue({ ...initialDraft, revision: 2 })
  const lost = new MailxClientError({ code: 'transport', message: 'response lost', field: null })
  client[method].mockRejectedValueOnce(lost)
  client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'stale revision', field: null }))
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  await act(async () => {
    const rewrite = method === 'applyDraftSignature' ? result.current.applySignature('signature') : result.current.applyTemplate('template')
    await expect(rewrite).rejects.toBe(lost)
    result.current.update({ subject: 'Latest' })
    expect(await result.current.flush()).toEqual({ ok: false })
  })
  expect(client.getDraft).toHaveBeenCalledOnce()
  expect(result.current.fields?.subject).toBe('Latest')
  expect(result.current.hasSaveConflict()).toBe(true)
  expect(result.current.hasUnsavedChanges()).toBe(true)
})

it.each(['reload', 'reconnect'])('clears the Web signature warning after a successful %s', async (recovery) => {
  const { client, subject, close, reconnect } = await showEditor('inline', initialDraft, { withSignature: true })
  client.applyDraftSignature.mockRejectedValueOnce(new MailxClientError({ code: 'transport', message: 'response lost', field: null }))
  client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'stale revision', field: null }))
  client.getDraft.mockResolvedValue({ ...initialDraft, revision: 2 })
  fireEvent.click(screen.getByRole('button', { name: '选择签名' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Team' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('无法确认草稿是否已更新')
  if (recovery === 'reconnect') {
    client.getDraft.mockResolvedValue({ ...initialDraft, subject: 'Recovered', revision: 2 })
    await reconnect()
    await waitFor(() => expect(subject).toHaveValue('Recovered'))
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    return
  }
  fireEvent.change(subject, { target: { value: 'Latest' } })
  await act(async () => { close() })
  expect(subject).toHaveValue('Latest')
  expect(unloadPrevented()).toBe(true)
  fireEvent.click(screen.getByRole('button', { name: '重试' }))
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重新加载' })) })
  expect(subject).toHaveValue('Original')
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
})

it.each(['success', 'conflict'])('keeps Web typing while a template switch is pending (%s)', async (outcome) => {
  const client = testClient()
  const response = pendingDraft()
  const recipient = { name: null, address: 'new@example.org', valid: true }
  const cc = { name: null, address: 'copy@example.org' }
  const template = { ...initialDraft, cc: [cc], subject: 'Template', bodyHtml: '<p>Template</p>', revision: 2 }
  client.getDraft.mockResolvedValueOnce(initialDraft).mockResolvedValue(template)
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let changing!: ReturnType<DraftEditor['applyTemplate']>
  await act(async () => { changing = result.current.applyTemplate('template') })
  expect(client.applyDraftTemplate).toHaveBeenCalledOnce()
  act(() => result.current.update({ subject: 'Latest', to: [recipient] }))
  await act(async () => {
    if (outcome === 'success') {
      response.resolve(template)
      await changing
    } else {
      const conflict = new MailxClientError({ code: 'conflict', message: 'stale revision', field: null })
      response.reject(conflict)
      await expect(changing).rejects.toBe(conflict)
    }
  })
  expect(result.current.fields?.subject).toBe('Latest')
  expect(result.current.fields?.bodyHtml).toBe(outcome === 'success' ? template.bodyHtml : initialDraft.bodyHtml)
  expect(result.current.fields?.to).toEqual([recipient])
  expect(result.current.fields?.cc).toEqual(outcome === 'success' ? [{ ...cc, valid: true }] : [])
  expect(result.current.hasSaveConflict()).toBe(outcome === 'conflict')
  expect(result.current.hasUnsavedChanges()).toBe(true)
  if (outcome === 'success') {
    client.updateDraft.mockResolvedValue({ ...template, subject: 'Latest', to: [recipient], revision: 3 })
    await act(async () => { expect(await result.current.flush()).toEqual({ ok: true }) })
    expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      expectedRevision: 2, subject: 'Latest', bodyHtml: template.bodyHtml, to: [{ name: null, address: recipient.address }], cc: [cc],
    }))
  }
})

it.each(['to', 'cc', 'bcc'] as const)('applies only Web recipient edits made during a template switch in %s', async (row) => {
  const previous = { name: null, address: 'old@example.org' }
  const replacement = { name: null, address: 'next@example.org' }
  const added = { name: null, address: 'added@example.org' }
  const removed = { name: null, address: 'removed@example.org' }
  const source = row === 'bcc' ? 'to' : 'bcc'
  const moved = { name: null, address: 'Moved@example.org' }
  const initial = { ...initialDraft, [row]: [previous, removed], [source]: [moved] }
  const template = { ...initialDraft, [row]: [removed, replacement], [source]: [moved, { ...added, address: 'Added@example.org' }], revision: 2 }
  const client = testClient()
  const response = pendingDraft()
  client.getDraft.mockResolvedValue(initial)
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  const expected = [replacement, added, moved]
  client.updateDraft.mockResolvedValue({ ...template, [row]: expected, [source]: [], revision: 3 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let changing!: ReturnType<DraftEditor['applyTemplate']>
  await act(async () => { changing = result.current.applyTemplate('template') })
  await act(async () => {
    result.current.update({ [row]: [previous, added, moved].map((item) => ({ ...item, valid: true })), [source]: [] })
    response.resolve(template)
    await changing
    expect(await result.current.flush()).toEqual({ ok: true })
  })
  expect(result.current.fields?.[row].map((item) => item.address)).toEqual(expected.map((item) => item.address))
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ expectedRevision: 2, [row]: expected, [source]: [] }))
})

it.each(['manual', 'automatic'])('keeps a renamed user recipient and replaces template recipients on Web (%s)', async (mode) => {
  const previous = { name: null, address: 'old@example.org' }
  const preset = { name: null, address: 'next@example.org' }
  const original = { name: 'Old', address: 'client@example.org' }
  const renamed = { ...original, name: 'New' }
  const added = { name: null, address: 'added@example.org' }
  const initial = {
    ...initialDraft, to: [original, previous], templateRecipients: { to: [previous.address], cc: [], bcc: [] },
    untouchedFingerprint: untouchedFingerprint(initialDraft.subject, initialDraft.bodyHtml, 0, 1),
  }
  const client = testClient()
  const response = pendingDraft()
  client.getDraft.mockResolvedValue(initial)
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let changing!: Promise<unknown>
  await act(async () => {
    changing = mode === 'manual' ? result.current.applyTemplate('next') : result.current.followTemplate('next')
  })
  expect(client.applyDraftTemplate).toHaveBeenCalledOnce()
  await act(async () => {
    result.current.update({ to: [renamed, previous, added].map((item) => ({ ...item, valid: true })) })
    response.resolve({ ...initial, to: [original, preset], templateRecipients: { to: [preset.address], cc: [], bcc: [] }, revision: 2 })
    await changing
  })
  expect(result.current.fields?.to).toEqual([renamed, preset, added].map((item) => ({ ...item, valid: true })))
})

it.each([{ accountId: 'other' }, { senderAddress: 'alias@example.org' }])('ignores recipients from a late automatic Web template after changing sender to %o', async (sender) => {
  const initial = { ...initialDraft, untouchedFingerprint: untouchedFingerprint(initialDraft.subject, initialDraft.bodyHtml) }
  const client = testClient()
  const response = pendingDraft()
  client.getDraft.mockResolvedValue(initial)
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  client.updateDraft.mockResolvedValue({ ...initial, ...sender, subject: 'Latest', revision: 3 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let changing!: Promise<unknown>
  await act(async () => { changing = result.current.followTemplate('previous-sender') })
  expect(client.applyDraftTemplate).toHaveBeenCalledOnce()
  await act(async () => {
    result.current.update({ ...sender, subject: 'Latest' })
    response.resolve({ ...initial, bcc: [{ name: null, address: 'extra@example.org' }], revision: 2 })
    await changing
    expect(await result.current.flush()).toEqual({ ok: true })
  })
  expect(result.current.fields?.bcc).toEqual([])
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ ...sender, subject: 'Latest', bcc: [], expectedRevision: 2 }))
})

it('keeps a recipient added to Bcc out of the previous template’s public To row', async () => {
  const old = { name: null, address: 'old@example.org' }
  const other = { name: null, address: 'other@example.org' }
  const initial = {
    ...initialDraft, to: [old], templateId: 'old', templateRecipients: { to: [old.address], cc: [], bcc: [] },
    untouchedFingerprint: untouchedFingerprint(initialDraft.subject, initialDraft.bodyHtml, 0, 1),
  }
  const template: Template = {
    id: 'next', name: 'Next', subject: 'New', to: [other], cc: [], bcc: [], bodyHtml: '<p>New</p>', bodyText: 'New',
    images: [], attachments: [], variables: [], createdAt: 't', updatedAt: 't',
  }
  const { client } = await showEditor('inline', initial, { templates: [template] })
  const response = pendingDraft()
  const switched = { ...initial, templateId: template.id, templateRecipients: { to: [other.address], cc: [], bcc: [] }, to: [other], revision: 2 }
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  client.updateDraft.mockResolvedValue({ ...switched, bcc: [old], revision: 3 })
  fireEvent.click(screen.getByRole('button', { name: '选择模板' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Next' }))
  await waitFor(() => expect(client.applyDraftTemplate).toHaveBeenCalledOnce())
  fireEvent.click(screen.getByRole('button', { name: '密送' }))
  const bcc = screen.getByRole('combobox', { name: '密送' })
  fireEvent.change(bcc, { target: { value: old.address } })
  fireEvent.keyDown(bcc, { key: 'Enter' })
  await act(async () => { response.resolve(switched) })
  fireEvent.click(screen.getByRole('button', { name: '发送' }))
  const confirm = await screen.findByRole('button', { name: '确认发送' })
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ to: [other], cc: [], bcc: [old], expectedRevision: 2 }))
  client.queueSend.mockReturnValueOnce(pendingDraft<OutboxItem>().promise)
  vi.spyOn(Date, 'now').mockReturnValue(Date.now() + CONFIRM_GUARD_MS + 1)
  fireEvent.click(confirm)
  expect(client.queueSend).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ expectedRevision: 3 }))
})

it('keeps an existing Bcc when the same address is removed from To during a template switch', async () => {
  const old = { name: null, address: 'old@example.org' }
  const other = { name: null, address: 'other@example.org' }
  const initial = { ...initialDraft, to: [old], bcc: [old] }
  const client = testClient()
  const response = pendingDraft()
  client.getDraft.mockResolvedValue(initial)
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  client.updateDraft.mockResolvedValue({ ...initial, to: [other], revision: 3 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let changing!: ReturnType<DraftEditor['applyTemplate']>
  await act(async () => { changing = result.current.applyTemplate('next') })
  await act(async () => {
    result.current.update({ to: [] })
    response.resolve({ ...initial, to: [old, other], revision: 2 })
    await changing
    expect(await result.current.flush()).toEqual({ ok: true })
  })
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ to: [other], cc: [], bcc: [old] }))
})

it('requires review when a late Web sender template changes the attachments', async () => {
  const initial = { ...initialDraft, untouchedFingerprint: untouchedFingerprint(initialDraft.subject, initialDraft.bodyHtml) }
  const client = testClient()
  const response = pendingDraft()
  client.getDraft.mockResolvedValue(initial)
  client.applyDraftTemplate.mockReturnValueOnce(response.promise)
  client.updateDraft.mockResolvedValue({ ...initial, revision: 3 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let changing!: Promise<unknown>
  await act(async () => { changing = result.current.followTemplate('previous-sender') })
  await act(async () => {
    result.current.update({ accountId: 'other', subject: 'Latest' })
    response.resolve({ ...initial, attachments: [{ ...attachment, fromTemplate: true }], revision: 2 })
    await changing
    expect(await result.current.flush()).toEqual({ ok: false })
  })
  expect(result.current.fields?.subject).toBe('Latest')
  expect(result.current.hasSaveConflict()).toBe(true)
  expect(client.updateDraft).not.toHaveBeenCalled()
})

it.each([{ bodyHtml: '<p>Latest</p>' }, { subject: 'Latest' }])('keeps edits made while a manual Web template waits for a save (%o)', async (edit) => {
  const client = testClient()
  const first = pendingDraft()
  const to = [{ name: null, address: 'user@example.org' }]
  const saved = { ...initialDraft, to, revision: 2 }
  client.getDraft.mockResolvedValue(initialDraft)
  client.updateDraft.mockReturnValueOnce(first.promise).mockResolvedValueOnce({ ...saved, ...edit, revision: 3 })
  client.applyDraftTemplate.mockResolvedValue({ ...saved, ...edit, bodyHtml: '<p>Template</p>', revision: 4 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  await act(async () => {
    result.current.update({ to: [{ ...to[0], valid: true }] })
    const changing = result.current.applyTemplate('next')
    expect(client.updateDraft).toHaveBeenCalledOnce()
    result.current.update(edit)
    first.resolve(saved)
    await changing
  })
  expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ ...edit, to, expectedRevision: 2 }))
  expect(result.current.fields).toMatchObject(edit)
  expect(result.current.revision()).toBe(3)
  expect(result.current.hasUnsavedChanges()).toBe(false)
  expect(client.applyDraftTemplate).not.toHaveBeenCalled()
})

it('applies a manual Web template when only the saved HTML was normalized', async () => {
  const client = testClient()
  client.getDraft.mockResolvedValue(initialDraft)
  client.updateDraft.mockResolvedValue({ ...initialDraft, bodyHtml: '<p>Text</p>', revision: 2 })
  client.applyDraftTemplate.mockResolvedValue({ ...initialDraft, bodyHtml: '<p>Template</p>', revision: 3 })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  await act(async () => {
    result.current.update({ bodyHtml: '<p>Text</p><p></p>' })
    await result.current.applyTemplate('next')
  })
  expect(client.applyDraftTemplate).toHaveBeenCalledExactlyOnceWith({ draftId: draft, templateId: 'next', expectedRevision: 2 })
  expect(result.current.fields?.bodyHtml).toBe('<p>Template</p>')
})

it('keeps typing made during a write when both the reconnect and a late conflict arrive', async () => {
  const client = testClient()
  const notice = vi.fn()
  const reconnect = mockResync(client)
  const write = pendingDraft()
  client.getDraft.mockResolvedValue(initialDraft)
  client.updateDraft.mockReturnValue(write.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft, notice))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  vi.useFakeTimers()
  await act(async () => {
    result.current.update({ subject: 'Sent for saving' })
    const flushing = result.current.flush()
    reconnect()
    result.current.update({ subject: 'New typing' })
    write.reject(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
    expect(await flushing).toEqual({ ok: false })
    await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS)
  })
  expect(result.current.fields?.subject).toBe('New typing')
  expect(notice).toHaveBeenCalledExactlyOnceWith({ kind: 'conflictKept' })
  expect(result.current.status).toBe('failed')
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(client.getDraft).toHaveBeenCalledOnce()
  expect(client.updateDraft).toHaveBeenCalledOnce()
})

it.each(['inline', 'floating'] as const)('confirms a Web conflict reload after reconnect (%s)', async (surface) => {
  const { client, subject, close } = await showEditor(surface)
  client.updateDraft.mockRejectedValue(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
  client.getDraft.mockRejectedValueOnce(new Error('offline'))
  fireEvent.change(subject, { target: { value: 'Keep this text' } })
  await act(async () => { close() })
  const retry = await screen.findByRole('button', { name: '重试' })
  const askReload = async () => {
    fireEvent.click(retry)
    return within(await screen.findByRole('alertdialog'))
  }
  const dialog = await askReload()
  fireEvent.click(dialog.getByRole('button', { name: '继续编辑' }))
  expect(subject).toHaveValue('Keep this text')
  expect(client.getDraft).toHaveBeenCalledTimes(2)
  const confirm = async () => {
    const open = await askReload()
    await act(async () => { fireEvent.click(open.getByRole('button', { name: '重新加载' })) })
  }
  client.getDraft.mockRejectedValueOnce(new Error('still offline'))
  await confirm()
  expect(subject).toHaveValue('Keep this text')
  expect(unloadPrevented()).toBe(true)
  const delayed = pendingDraft()
  client.getDraft.mockReturnValueOnce(delayed.promise)
  await confirm()
  fireEvent.change(subject, { target: { value: 'Typing during reload' } })
  await act(async () => delayed.resolve({ ...initialDraft, revision: 2, subject: 'Late reply' }))
  expect(subject).toHaveValue('Typing during reload')
  const readingAddress = pendingDraft()
  client.getDraft.mockReturnValueOnce(readingAddress.promise)
  await confirm()
  const recipient = screen.getByRole('combobox', { name: '收件人' })
  fireEvent.change(recipient, { target: { value: 'partial@' } })
  await act(async () => readingAddress.resolve({ ...initialDraft, revision: 2, subject: 'Late address reply' }))
  expect(subject).toHaveValue('Typing during reload')
  expect(recipient).toHaveValue('partial@')
  fireEvent.change(recipient, { target: { value: '' } })
  client.getDraft.mockResolvedValue({ ...initialDraft, revision: 2, subject: 'New remote version' })
  await confirm()
  expect(await screen.findByDisplayValue('New remote version')).toBeVisible()
  expect(client.updateDraft).toHaveBeenCalledOnce()
  expect(client.deleteDraft).not.toHaveBeenCalled()
  expect(unloadPrevented()).toBe(false)
  close()
  expect(await screen.findByText('Open')).toBeVisible()
})

it('keeps a new reply thread selection and the retry action when a Web reload is late', async () => {
  const client = testClient()
  const reply = { ...initialDraft, kind: 'reply' as const, threadDetached: false }
  const pending = pendingDraft()
  client.getDraft.mockResolvedValueOnce(reply).mockRejectedValueOnce(new Error('offline')).mockReturnValueOnce(pending.promise)
  client.updateDraft.mockRejectedValue(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  await act(async () => {
    result.current.update({ subject: 'My reply' })
    expect(await result.current.flush()).toEqual({ ok: false })
  })
  const read = result.current.reload('saveConflict')
  act(() => result.current.setReplyThreadDetached(true))
  await act(async () => {
    pending.resolve({ ...reply, revision: 2 })
    expect(await read).toBe(false)
  })
  expect(result.current.threadDetached).toBe(true)
  await act(async () => {
    result.current.update({ subject: '', bodyHtml: '' })
    expect(await result.current.flush()).toEqual({ ok: false })
  })
  expect(result.current.status).toBe('failed')
  expect(result.current.hasSaveConflict()).toBe(true)
  expect(client.updateDraft).toHaveBeenCalledOnce()
})

it.each(['network', 'notFound'] as const)('keeps the submitted text when the conflict read fails (%s)', async (code) => {
  const client = testClient()
  const notice = vi.fn()
  client.getDraft.mockResolvedValueOnce(initialDraft).mockRejectedValueOnce(new MailxClientError({ code, message: 'read failed', field: null }))
  client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
  const { result } = renderHook(() => useDraftEditor(client, draft, notice))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  await act(async () => {
    result.current.update({ subject: 'Submitted' })
    expect(await result.current.flush()).toEqual({ ok: false })
  })
  expect(result.current.fields?.subject).toBe('Submitted')
  expect(result.current.problem).toBeNull()
  expect(result.current.revision()).toBe(initialDraft.revision)
  if (code === 'notFound') {
    expect(result.current.showRemovedInput).toBe(true)
    expect(notice).not.toHaveBeenCalled()
  } else {
    expect(result.current.status).toBe('failed')
    expect(result.current.hasUnsavedChanges()).toBe(true)
    expect(notice).toHaveBeenCalledExactlyOnceWith({ kind: 'conflictKept' })
  }
})

it.each([true, false])('reports the actual outcome of a Web conflict reload (typing during read: %s)', async (typing) => {
  const client = testClient()
  const notice = vi.fn()
  const reread = pendingDraft()
  client.getDraft.mockResolvedValueOnce(initialDraft).mockReturnValueOnce(reread.promise)
  client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
  const { result } = renderHook(() => useDraftEditor(client, draft, notice))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let saving!: ReturnType<DraftEditor['flush']>
  await act(async () => {
    result.current.update({ subject: 'Submitted' })
    saving = result.current.flush()
  })
  expect(client.getDraft).toHaveBeenCalledTimes(2)
  if (typing) act(() => result.current.update({ subject: 'New edit' }))
  await act(async () => {
    reread.resolve({ ...initialDraft, revision: 2, subject: 'Remote' })
    expect(await saving).toEqual({ ok: !typing })
  })
  expect(result.current.fields?.subject).toBe(typing ? 'New edit' : 'Remote')
  expect(notice).toHaveBeenCalledExactlyOnceWith({ kind: typing ? 'conflictKept' : 'conflict' })
})

const attachment: Draft['attachments'][number] = {
  id: 'first', fileName: 'first.txt', mediaType: 'text/plain', size: 10, origin: 'user', inline: false, contentId: null, fromTemplate: false,
}

it.each(['pending', 'waiting'])('protects Web typing when both the upload response and reread are lost (autosave %s)', async (timing) => {
  const client = testClient()
  const notice = vi.fn()
  const reread = pendingDraft()
  const lost = new Error('response lost')
  client.addAttachments.mockRejectedValueOnce(lost)
  client.getDraft.mockResolvedValueOnce(initialDraft).mockReturnValueOnce(reread.promise)
    .mockResolvedValue({ ...initialDraft, revision: 2, attachments: [attachment] })
  client.updateDraft.mockRejectedValue(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
  const { result } = renderHook(() => useDraftEditor(client, draft, notice))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  vi.useFakeTimers()
  let adding!: Promise<unknown>
  await act(async () => { adding = result.current.addAttachments() })
  expect(client.getDraft).toHaveBeenCalledTimes(2)
  act(() => result.current.update({ subject: 'During reread' }))
  if (timing === 'waiting') await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  await act(async () => {
    reread.reject(new Error('offline'))
    await expect(adding).rejects.toBe(lost)
    await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS)
  })
  expect(result.current.fields?.subject).toBe('During reread')
  expect(result.current.status).toBe('failed')
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(client.updateDraft).not.toHaveBeenCalled()
  expect(notice).not.toHaveBeenCalled()
  act(() => result.current.update({ subject: 'After reconnect' }))
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ expectedRevision: 1, subject: 'After reconnect' }))
  expect(client.getDraft).toHaveBeenCalledTimes(2)
  expect(result.current.fields?.subject).toBe('After reconnect')
  expect(result.current.revision()).toBe(1)
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(notice).toHaveBeenCalledExactlyOnceWith({ kind: 'conflictKept' })
})

it.each([
  { method: 'addAttachments', outcome: 'network', typing: 'reread' },
  { method: 'removeAttachment', outcome: 'network', typing: 'reread' },
  { method: 'removeAttachment', outcome: 'conflict', typing: 'command' },
  { method: 'addAttachments', outcome: 'conflict', typing: 'reread' },
  { method: 'addAttachments', outcome: 'success', typing: 'command' },
] as const)('preserves local edits against another tab during $method ($outcome, typing during $typing)', async ({ method, outcome, typing }) => {
  const client = testClient()
  const notice = vi.fn()
  const command = pendingDraft()
  const reread = pendingDraft()
  const original = { ...initialDraft, attachments: method === 'removeAttachment' ? [attachment] : [] }
  const remote = { ...initialDraft, subject: 'Other tab', revision: 3, attachments: method === 'addAttachments' ? [attachment] : [] }
  client.getDraft.mockResolvedValueOnce(original).mockReturnValueOnce(reread.promise)
  client[method].mockReturnValueOnce(command.promise)
  const { result } = renderHook(() => useDraftEditor(client, draft, notice))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  vi.useFakeTimers()
  let operation!: Promise<unknown>
  await act(async () => {
    operation = method === 'addAttachments' ? result.current.addAttachments() : result.current.removeAttachment(attachment.id)
  })
  expect(client[method]).toHaveBeenCalledOnce()
  const conflict = new MailxClientError({ code: 'conflict', message: 'changed', field: null })
  const failure = outcome === 'conflict' ? conflict : new MailxClientError({ code: 'network', message: 'offline', field: null })
  if (typing === 'reread') {
    await act(async () => command.reject(failure))
    expect(client.getDraft).toHaveBeenCalledTimes(2)
  }
  act(() => result.current.update({ subject: 'Still typing' }))
  if (method === 'addAttachments') {
    // Autosave is already waiting for the command when the other tab's content arrives.
    await act(async () => { await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS) })
  }
  await act(async () => {
    if (outcome === 'success') {
      command.resolve(remote)
      await operation
    } else {
      if (typing === 'command') command.reject(failure)
      reread.resolve(remote)
      await expect(operation).rejects.toBe(failure)
    }
    await vi.advanceTimersByTimeAsync(AUTOSAVE_DELAY_MS)
  })
  expect(result.current.fields?.subject).toBe('Still typing')
  expect(result.current.revision()).toBe(original.revision)
  expect(result.current.attachments).toEqual(original.attachments)
  expect(result.current.hasUnsavedChanges()).toBe(true)
  expect(result.current.status).toBe('failed')
  expect(notice).toHaveBeenCalledExactlyOnceWith({ kind: 'conflictKept' })
  expect(client.updateDraft).not.toHaveBeenCalled()
  client.updateDraft.mockRejectedValueOnce(conflict)
  await act(async () => result.current.retry())
  expect(client.updateDraft).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ expectedRevision: 1, subject: 'Still typing' }))
  expect(notice).toHaveBeenCalledOnce()
  expect(result.current.fields?.subject).toBe('Still typing')
  expect(result.current.hasUnsavedChanges()).toBe(true)
})

it.each(['success', 'partial failure'])('saves typing against the new revision when only Web attachments changed (%s)', async (outcome) => {
  const client = createHttpClient()
  const uploaded = { ...initialDraft, revision: 2, attachments: [attachment] }
  vi.spyOn(client, 'getDraft').mockResolvedValueOnce(initialDraft).mockResolvedValueOnce(uploaded)
  const pending = pendingDraft()
  const upload = vi.spyOn(client, 'addAttachments').mockReturnValue(pending.promise)
  const save = vi.spyOn(client, 'updateDraft').mockResolvedValue({ ...initialDraft, revision: 3, bodyHtml: '<p>Still typing</p>' })
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  let adding!: ReturnType<typeof result.current.addAttachments>
  act(() => { adding = result.current.addAttachments() })
  await waitFor(() => expect(upload).toHaveBeenCalledOnce())
  act(() => result.current.update({ bodyHtml: '<p>Still typing</p>' }))
  await act(async () => {
    if (outcome === 'success') {
      pending.resolve(uploaded)
      await adding
    } else {
      pending.reject(new Error('second file exceeds the limit'))
      await expect(adding).rejects.toThrow('second file')
    }
    await result.current.flush()
  })
  expect(save).toHaveBeenCalledWith(expect.objectContaining({ expectedRevision: 2, bodyHtml: '<p>Still typing</p>' }))
  expect(result.current.fields?.bodyHtml).toBe('<p>Still typing</p>')
  expect(result.current.attachments[0]?.fileName).toBe('first.txt')
})

it.each(['saved', 'conflict'])('discards only this editor’s revision after a pending save (%s)', async (outcome) => {
  const client = createHttpClient()
  const pending = pendingDraft()
  vi.spyOn(client, 'getDraft').mockResolvedValueOnce(initialDraft).mockResolvedValueOnce({ ...initialDraft, revision: 2, subject: 'Other tab' })
  const save = vi.spyOn(client, 'updateDraft').mockReturnValue(pending.promise)
  const remove = vi.spyOn(client, 'deleteDraft').mockResolvedValue(undefined)
  const { result } = renderHook(() => useDraftEditor(client, draft))
  await waitFor(() => expect(result.current.fields).not.toBeNull())
  act(() => result.current.update({ subject: 'My change' }))
  await act(async () => {
    const flushing = result.current.flush()
    expect(save).toHaveBeenCalledOnce()
    const discarding = result.current.remove()
    expect(remove).not.toHaveBeenCalled()
    if (outcome === 'saved') pending.resolve({ ...initialDraft, revision: 2, subject: 'My change' })
    else pending.reject(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
    await Promise.all([flushing, discarding])
  })
  expect(remove).toHaveBeenCalledWith(draft, outcome === 'saved' ? 2 : 1)
})

it('closes a stale empty editor using only its own saved revision', async () => {
  const client = createHttpClient()
  const queryClient = createQueryClient()
  const deletes: unknown[] = []
  vi.spyOn(window, 'fetch').mockImplementation(async (path, init) => {
    if (path === '/api/v1/rpc/drafts_get') {
      return Response.json({ ok: true, data: {
        id: draft, kind: 'new', revision: 3, to: [], cc: [], bcc: [], attachments: [],
        subject: '', bodyHtml: '', templateId: null, untouchedFingerprint: null,
      } })
    }
    if (path === '/api/v1/rpc/drafts_delete') {
      deletes.push(JSON.parse(String(init?.body)))
      return Response.json({ ok: false, error: { code: 'conflict', message: 'changed', field: null } })
    }
    return Response.json({ ok: true, data: null })
  })
  const { result } = renderHook(() => ({
    editor: useDraftEditor(client, draft),
    inline: useInlineComposer(client, { onShow: vi.fn(), onContinue: vi.fn() }),
  }), { wrapper: ({ children }) => <QueryClientProvider client={queryClient}>{children}</QueryClientProvider> })
  act(() => result.current.inline.show(draft, false))
  await waitFor(() => expect(result.current.editor.isEmpty()).toBe(true))
  const { editor, inline } = result.current
  inline.controllerRef.current = {
    flush: editor.flush, isEmpty: editor.isEmpty, isLoaded: () => true, isReadOnly: editor.isLocked,
    hasChanges: editor.changed, discard: editor.remove, restoreBaseline: editor.restoreBaseline,
    getScheduledAt: () => null,
  }
  await act(async () => { await expect(inline.leave()).resolves.toBe(true) })
  expect(deletes).toEqual([{ id: draft, expectedRevision: 3 }])
  expect(result.current.inline.current).toBeNull()
})

it('uses independent HTTP editor IDs and monotonic sequences even when two tabs edit the same draft', () => {
  mockMissingRandomUUID()
  const reports = recordReports()
  const first = openTab()
  const second = openTab()
  expect(reports()).toEqual([])
  first.show(draft)
  second.show(draft)
  const [a, b] = reports().map((entry) => entry.editorId)
  expect(a).toMatch(uuidV4Pattern)
  expect(b).toMatch(uuidV4Pattern)
  expect(a).not.toBe(b)
  first.close()
  vi.advanceTimersByTime(44_999)
  expect(reports()).toHaveLength(3)
  vi.advanceTimersByTime(1)
  first.show(otherDraft)
  second.reconnect()
  first.unmount()
  second.unmount()
  vi.advanceTimersByTime(90_000)
  expect(reports()).toEqual([
    { editorId: a, sequence: 1, draftId: draft },
    { editorId: b, sequence: 1, draftId: draft },
    { editorId: a, sequence: 2, draftId: null },
    { editorId: b, sequence: 2, draftId: draft },
    { editorId: a, sequence: 3, draftId: otherDraft },
    { editorId: b, sequence: 3, draftId: draft },
    { editorId: a, sequence: 4, draftId: null },
    { editorId: b, sequence: 4, draftId: null },
  ])
})

it('renews while hidden, reports on becoming visible and releases on pagehide until restored', () => {
  const reports = recordReports()
  const tab = openTab()
  tab.show(draft)
  const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
  document.dispatchEvent(new Event('visibilitychange'))
  expect(reports()).toHaveLength(1)
  vi.advanceTimersByTime(45_000)
  expect(reports()).toHaveLength(2)
  visibility.mockReturnValue('visible')
  document.dispatchEvent(new Event('visibilitychange'))
  window.dispatchEvent(new Event('pagehide'))
  vi.advanceTimersByTime(90_000)
  tab.reconnect()
  expect(reports().map((entry) => entry.draftId)).toEqual([draft, draft, draft, null])
  window.dispatchEvent(new Event('pageshow'))
  tab.close()
  document.dispatchEvent(new Event('visibilitychange'))
  tab.unmount()
  expect(reports().slice(4)).toEqual([
    { editorId: reports()[0].editorId, sequence: 5, draftId: draft },
    { editorId: reports()[0].editorId, sequence: 6, draftId: null },
  ])
})
