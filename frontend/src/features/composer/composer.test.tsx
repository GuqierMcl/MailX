import { act, cleanup, createEvent, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, AppSettings, Draft, SenderIdentity, Signature } from '@/generated/accounts'
import { MailxClientError, type FileDragEvent } from '@/lib/mailx-client'
import { MOD_KEY } from '@/features/mail/shortcuts'
import { mockMissingRandomUUID, uuidV4Pattern } from '@/test/crypto'
import { Composer } from './composer'
import { invokeAppMenuCommand } from '@/features/app-menu/commands'
import { AUTOSAVE_DELAY_MS, SAVING_INDICATOR_DELAY_MS } from './use-draft-editor'
import { untouchedFingerprint } from './draft-html'


// The real editing engine is covered by mail-body-editor and composer-rich-text tests.
const bodyHandle = vi.hoisted(() => ({
  insertInlineImages: vi.fn(),
  dropTargetAt: vi.fn<(point: { x: number; y: number }) => unknown>(() => null),
}))
vi.mock('./mail-body-editor', async () => {
  const { useImperativeHandle } = await import('react')
  const { clipboardMayContainFiles } = await import('./mail-body-editor-schema')
  return {
    default: function MockBodyEditor({ value, onChange, readOnly, editorRef, onPasteClipboard }: { value: string; onChange: (html: string) => void; readOnly?: boolean; editorRef?: React.Ref<unknown>; onPasteClipboard?: (files: File[]) => void }) {
      useImperativeHandle(editorRef, () => ({ focus: () => undefined, getSelection: () => null, setSelection: () => undefined, ...bodyHandle }), [])
      return (
        <textarea
          aria-label="正文"
          value={value}
          disabled={readOnly}
          onChange={(event) => onChange(event.target.value)}
          onPaste={(event) => {
            if (readOnly || !onPasteClipboard) return
            if (!clipboardMayContainFiles(event.clipboardData, true)) return
            event.preventDefault()
            onPasteClipboard(Array.from(event.clipboardData?.files ?? []))
          }}
        />
      )
    },
  }
})

const DRAFT_ID = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'
const account = exampleAccount({ senderName: '林薇' })

function draft(overrides: Partial<Draft> = {}): Draft {
  return {
    id: DRAFT_ID, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null, to: [], cc: [], bcc: [], subject: '', bodyText: overrides.bodyHtml?.replace(/<[^>]+>/g, '') ?? '', bodyHtml: '',
    inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z', revision: 1, attachments: [], ...overrides,
  }
}

function setup(initial: Draft = draft(), accounts: Account[] = [account], { identities, signatures, compose, ...extra }: { headerActions?: React.ReactNode; dropAnywhere?: boolean; identities?: SenderIdentity[]; signatures?: Signature[]; compose?: Partial<AppSettings['compose']> } = {}) {
  const client = testClient(accounts)
  if (identities) client.listIdentities.mockResolvedValue(identities)
  if (compose) void client.updateSettings({ compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window', ...compose } })
  if (signatures) client.listSignatures.mockResolvedValue({ signatures, accountDefaults: [], replyDefault: { mode: 'followNew' }, accountReplyDefaults: [] })
  let current = initial
  client.getDraft.mockImplementation(async () => structuredClone(current))
  client.updateDraft.mockImplementation(async (request) => {
    current = { ...current, to: request.to, cc: request.cc, bcc: request.bcc, subject: request.subject, bodyHtml: request.bodyHtml, bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''), revision: current.revision + 1 }
    return structuredClone(current)
  })
  const onSent = vi.fn()
  const onDiscarded = vi.fn()
  const controller = { current: null as import('./composer').ComposerController | null }
  const view = render(
    <>
      <Toaster />
      <Composer client={client} draftId={DRAFT_ID} accounts={accounts} onSent={onSent} onDiscarded={onDiscarded} controllerRef={controller} {...extra} />
    </>,
  )
  return { client, onSent, onDiscarded, controller, view, setCurrent: (next: Draft) => { current = next } }
}

const body = () => screen.findByRole('textbox', { name: '正文' })
const status = () => document.querySelector('[data-status]') as HTMLElement
/** The expanded sender and recipient rows (the collapsed summary repeats some of their text). */
const headerRows = () => document.querySelector('[data-slot="composer-header-rows"]') as HTMLElement

afterEach(() => vi.useRealTimers())

describe('composer layout', () => {
  it.each(['new', 'reply', 'replyAll', 'forward'] as const)('keeps empty Cc visible for %s when enabled', async (kind) => {
    setup(draft({ kind }), [account], { compose: { showCcByDefault: true } })
    await body()
    const cc = await screen.findByRole('combobox', { name: '抄送' })
    await userEvent.click(cc)
    await userEvent.click(screen.getByRole('textbox', { name: '主题' }))
    expect(cc).toBeVisible()
    expect(screen.queryByRole('combobox', { name: '密送' })).not.toBeInTheDocument()
  })

  it('shows sender, recipients, subject, body and the bottom bar, with Cc and Bcc collapsed', async () => {
    setup()
    await body()
    const rows = headerRows()
    expect(within(rows).getByText('发件人')).toBeInTheDocument()
    // A single account is plain text: its name, then the address in small type.
    expect(within(rows).getByRole('group', { name: '发件人：工作邮箱' })).toHaveTextContent('工作邮箱work@example.com')
    expect(screen.queryByRole('combobox', { name: '发件人' })).not.toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '收件人' })).toBeInTheDocument()
    expect(screen.queryByRole('combobox', { name: '抄送' })).not.toBeInTheDocument()
    expect(screen.queryByRole('combobox', { name: '密送' })).not.toBeInTheDocument()
    expect(screen.getByRole('textbox', { name: '主题' })).toBeInTheDocument()
    for (const name of ['发送', '丢弃']) expect(screen.getByRole('button', { name })).toBeInTheDocument()
    expect(status()).toHaveTextContent(/^$/)
    await userEvent.click(screen.getByRole('button', { name: '抄送' }))
    expect(screen.getByRole('combobox', { name: '抄送' })).toBeInTheDocument()
  })

  it('labels the draft 由 MCP 创建 only when MCP created it', async () => {
    const first = setup()
    await body()
    expect(screen.queryByText('由 MCP 创建')).not.toBeInTheDocument()
    first.view.unmount()
    setup(draft({ origin: 'mcp' }))
    await body()
    expect(within(headerRows()).getByText('由 MCP 创建')).toBeInTheDocument()
    expect(screen.queryByText('由 AI 创建')).not.toBeInTheDocument()
  })

  it('labels the draft 由 AI 创建 only when the built-in AI created it', async () => {
    const first = setup()
    await body()
    expect(screen.queryByText('由 AI 创建')).not.toBeInTheDocument()
    first.view.unmount()
    setup(draft({ origin: 'ai' }))
    await body()
    expect(within(headerRows()).getByText('由 AI 创建')).toBeInTheDocument()
    expect(screen.queryByText('由 MCP 创建')).not.toBeInTheDocument()
  })

  it('opens Cc and Bcc rows when the draft already has those recipients', async () => {
    setup(draft({ cc: [{ name: null, address: 'c@x.com' }], bcc: [{ name: null, address: 'b@x.com' }] }))
    expect(await screen.findByRole('combobox', { name: '抄送' })).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '密送' })).toBeInTheDocument()
  })
})

describe('autosave', () => {
  it('saves once after typing stops for a second, naming the last saved revision', async () => {
    const { client } = setup()
    const text = await body()
    vi.useFakeTimers()
    fireEvent.change(text, { target: { value: 'a' } })
    fireEvent.change(text, { target: { value: 'ab' } })
    expect(status()).toHaveTextContent(/^$/)
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS - 10) })
    expect(client.updateDraft).not.toHaveBeenCalled()
    await act(async () => { vi.advanceTimersByTime(20) })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    expect(client.updateDraft).toHaveBeenCalledWith(expect.objectContaining({ id: DRAFT_ID, expectedRevision: 1, bodyHtml: 'ab', accountId: account.id }))
    expect(status()).toHaveTextContent('已保存')
  })

  it('never has two saves in flight; edits made meanwhile go out afterwards at the new revision', async () => {
    const { client } = setup()
    const text = await body()
    let finish: (value: Draft) => void = () => undefined
    const first = new Promise<Draft>((resolve) => { finish = resolve })
    client.updateDraft.mockReset()
    client.updateDraft.mockReturnValueOnce(first).mockImplementation(async (request) => draft({ bodyHtml: request.bodyHtml, bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''), revision: 3 }))
    vi.useFakeTimers()
    fireEvent.change(text, { target: { value: 'one' } })
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 1) })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    fireEvent.change(text, { target: { value: 'two' } })
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 1) })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    await act(async () => { finish(draft({ bodyHtml: 'one', revision: 2 })) })
    expect(client.updateDraft).toHaveBeenCalledTimes(2)
    expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ expectedRevision: 2, bodyHtml: 'two' }))
  })

  it('reloads the latest draft and says so when the core reports a conflict', async () => {
    const { client, setCurrent } = setup()
    const text = await body()
    client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'x', field: null }))
    setCurrent(draft({ bodyHtml: 'from elsewhere', revision: 5 }))
    fireEvent.change(text, { target: { value: 'mine' } })
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalled(), { timeout: 3000 })
    await waitFor(() => expect(screen.getByRole('textbox', { name: '正文' })).toHaveValue('from elsewhere'))
    expect(await screen.findByText('草稿已在别处修改，已加载最新版本')).toBeInTheDocument()
    expect(status()).toHaveTextContent(/^$/)
  })

  it('turns read-only when the draft is locked by the send queue', async () => {
    const { client } = setup()
    const text = await body()
    client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'draftLocked', message: 'x', field: null }))
    fireEvent.change(text, { target: { value: 'late' } })
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalled(), { timeout: 3000 })
    await waitFor(() => expect(screen.getByRole('textbox', { name: '正文' })).toBeDisabled())
    expect(screen.getByText(/已进入发送队列，不能再修改/)).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled()
  })

  it('follows the queue: a lock event makes it read-only, an unlock reloads it', async () => {
    const client = testClient([account])
    client.getDraft.mockResolvedValue(draft())
    let emit: (change: { draftId: string; accountId: string; change: 'locked' | 'unlocked' | 'deleted' }) => void = () => undefined
    client.onDrafts.mockImplementation((listener) => { emit = listener; return () => undefined })
    render(<Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={vi.fn()} onDiscarded={vi.fn()} />)
    const text = await body()
    act(() => emit({ draftId: DRAFT_ID, accountId: account.id, change: 'locked' }))
    expect(text).toBeDisabled()
    act(() => emit({ draftId: DRAFT_ID, accountId: account.id, change: 'unlocked' }))
    await waitFor(() => expect(screen.getByRole('textbox', { name: '正文' })).toBeEnabled())
  })

  it('shows a failed save and lets the user retry', async () => {
    const { client } = setup()
    const text = await body()
    client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'storageUnavailable', message: 'x', field: null }))
    fireEvent.change(text, { target: { value: 'x' } })
    await waitFor(() => expect(status()).toHaveTextContent('保存失败'), { timeout: 3000 })
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    await waitFor(() => expect(status()).toHaveTextContent('已保存'))
  })
})

describe('sending', () => {
  it('keeps confirmation when the core canonicalizes HTML during the preparation save', async () => {
    const { client } = setup(draft({ to: [{ name: null, address: 'li@example.org' }] }))
    const text = await body()
    client.updateDraft.mockResolvedValueOnce(draft({ to: [{ name: null, address: 'li@example.org' }], bodyHtml: '<p>&quot;quoted&quot;</p>', bodyText: '"quoted"', revision: 2 }))
    fireEvent.change(text, { target: { value: '<p>"quoted"</p>' } })
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await screen.findByRole('button', { name: '无主题，确认发送' })
    await waitFor(() => expect(text).toHaveValue('<p>&quot;quoted&quot;</p>'))
    expect(screen.getByRole('button', { name: '无主题，确认发送' })).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()
  })

  async function fillAndPrepare(client: ReturnType<typeof testClient>) {
    await body()
    await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), 'li@example.org{Enter}')
    await userEvent.type(screen.getByRole('textbox', { name: '主题' }), '你好')
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '确认发送' })).toBeInTheDocument())
    expect(client.updateDraft).toHaveBeenCalled()
  }

  it('refuses without a recipient or with an invalid one, and explains', async () => {
    const { client } = setup()
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('请至少填写一个收件人')
    await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), 'nope{Enter}')
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByRole('alert')).toHaveTextContent(/地址无效/)
    expect(screen.getByRole('button', { name: '发送' })).toBeInTheDocument()
    expect(client.queueSend).not.toHaveBeenCalled()
  })

  it('saves first, then queues the saved revision with a fresh mutation id and closes', async () => {
    mockMissingRandomUUID()
    const { client, onSent } = setup()
    client.queueSend.mockResolvedValue({} as never)
    await fillAndPrepare(client)
    const saved = (await client.updateDraft.mock.results.at(-1)!.value as Draft).revision
    await new Promise((resolve) => setTimeout(resolve, 450))
    await userEvent.click(screen.getByRole('button', { name: '确认发送' }))
    await waitFor(() => expect(onSent).toHaveBeenCalled())
    expect(client.queueSend).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: saved, clientMutationId: expect.stringMatching(uuidV4Pattern) })
  })

  it('reloads and reverts on a revision conflict instead of sending', async () => {
    mockMissingRandomUUID()
    const { client, onSent } = setup()
    client.queueSend.mockRejectedValue(new MailxClientError({ code: 'conflict', message: 'x', field: null }))
    await fillAndPrepare(client)
    await new Promise((resolve) => setTimeout(resolve, 450))
    await userEvent.click(screen.getByRole('button', { name: '确认发送' }))
    await waitFor(() => expect(client.getDraft.mock.calls.length).toBeGreaterThan(1))
    expect(onSent).not.toHaveBeenCalled()
    expect(await screen.findByRole('button', { name: '发送' })).toBeInTheDocument()
  })

  it('does not prepare when the account needs its sending credential confirmed', async () => {
    const client = testClient([exampleAccount({ authentication: { ...exampleAccount().authentication, smtp: { ...exampleAccount().authentication.smtp, trust: 'needsConfirmation' } } })])
    client.getDraft.mockResolvedValue(draft({ to: [{ name: null, address: 'a@b.co' }] }))
    render(<Composer client={client} draftId={DRAFT_ID} accounts={[exampleAccount({ authentication: { ...exampleAccount().authentication, smtp: { ...exampleAccount().authentication.smtp, trust: 'needsConfirmation' } } })]} onSent={vi.fn()} onDiscarded={vi.fn()} />)
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('凭证需要重新确认')
  })
})

describe('discard', () => {
  it('deletes an empty draft at once', async () => {
    const { client, onDiscarded } = setup()
    await body()
    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    await waitFor(() => expect(onDiscarded).toHaveBeenCalled())
    expect(client.deleteDraft).toHaveBeenCalledWith(DRAFT_ID)
  })

  it.each(['before', 'after'])('expires a pending discard %s rendering a conflicting revision', async (timing) => {
    const { client, setCurrent, onDiscarded, controller } = setup(draft({ subject: 'Original' }))
    const text = await body()
    client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'conflict', message: 'changed', field: null }))
    setCurrent(draft({ subject: 'Second editor', revision: 2 }))
    fireEvent.change(text, { target: { value: 'Unsaved' } })
    fireEvent.click(screen.getByRole('button', { name: '丢弃' }))
    const dialog = await screen.findByRole('alertdialog')
    const confirm = within(dialog).getByRole('button', { name: '丢弃' })
    await act(async () => {
      await controller.current!.flush()
      if (timing === 'before') {
        // React is still batching the state changes from the reload.
        expect(confirm).toBeInTheDocument()
        confirm.click()
      }
    })
    await waitFor(() => expect(dialog).not.toBeInTheDocument())
    expect(screen.getByRole('textbox', { name: '主题' })).toHaveValue('Second editor')
    expect(client.deleteDraft).not.toHaveBeenCalled()
    expect(onDiscarded).not.toHaveBeenCalled()
  })

  it('asks before discarding a draft with content', async () => {
    const { client, onDiscarded } = setup(draft({ subject: '重要' }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(client.deleteDraft).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '继续编辑' }))
    await waitFor(() => expect(dialog).not.toBeInTheDocument())
    await userEvent.click(screen.getByRole('button', { name: '丢弃' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '丢弃' }))
    await waitFor(() => expect(onDiscarded).toHaveBeenCalled())
    expect(client.deleteDraft).toHaveBeenCalledWith(DRAFT_ID)
  })
})

describe('save status', () => {
  it('shows nothing when a fresh or a reopened draft opens', async () => {
    setup()
    await body()
    expect(status()).toHaveTextContent(/^$/)
    expect(status()).toHaveAttribute('data-status', 'idle')
    expect(screen.queryByText('已保存')).not.toBeInTheDocument()
    cleanup()
    setup(draft({ subject: 'Hi', bodyHtml: 'text', revision: 4 }))
    await body()
    expect(status()).toHaveAttribute('data-status', 'idle')
    expect(screen.queryByText('已保存')).not.toBeInTheDocument()
  })

  it('keeps the live region polite', async () => {
    setup()
    await body()
    expect(status()).toHaveAttribute('role', 'status')
    expect(status()).toHaveAttribute('aria-live', 'polite')
  })

  it('goes straight to 已保存 when the save is fast, never showing 正在保存…', async () => {
    setup()
    const text = await body()
    vi.useFakeTimers()
    fireEvent.change(text, { target: { value: 'hello' } })
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 1) })
    expect(status()).toHaveTextContent('已保存')
    expect(screen.queryByText('正在保存…')).not.toBeInTheDocument()
  })

  it('shows 正在保存… only once a save has taken longer than the delay', async () => {
    const { client } = setup()
    const text = await body()
    let finish: (value: Draft) => void = () => undefined
    client.updateDraft.mockReset()
    client.updateDraft.mockReturnValueOnce(new Promise<Draft>((resolve) => { finish = resolve }))
    vi.useFakeTimers()
    fireEvent.change(text, { target: { value: 'slow' } })
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 1) })
    expect(client.updateDraft).toHaveBeenCalledTimes(1)
    await act(async () => { vi.advanceTimersByTime(SAVING_INDICATOR_DELAY_MS - 50) })
    expect(status()).toHaveTextContent(/^$/)
    await act(async () => { vi.advanceTimersByTime(100) })
    expect(status()).toHaveTextContent('正在保存…')
    await act(async () => { finish(draft({ bodyHtml: 'slow', revision: 2 })) })
    expect(status()).toHaveTextContent('已保存')
  })

  it('goes back to showing nothing when the content is cleared to blank', async () => {
    setup()
    const text = await body()
    vi.useFakeTimers()
    fireEvent.change(text, { target: { value: 'x' } })
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 1) })
    expect(status()).toHaveTextContent('已保存')
    fireEvent.change(text, { target: { value: '' } })
    await act(async () => { vi.advanceTimersByTime(AUTOSAVE_DELAY_MS + 1) })
    expect(status()).toHaveAttribute('data-status', 'idle')
    expect(status()).toHaveTextContent(/^$/)
  })

  it('says the draft is in the send queue instead of a save status when read-only', async () => {
    const client = testClient([account])
    client.getDraft.mockResolvedValue(draft({ bodyHtml: 'x' }))
    let emit: (change: { draftId: string; accountId: string; change: 'locked' | 'unlocked' | 'deleted' }) => void = () => undefined
    client.onDrafts.mockImplementation((listener) => { emit = listener; return () => undefined })
    render(<Composer client={client} draftId={DRAFT_ID} accounts={[account]} onSent={vi.fn()} onDiscarded={vi.fn()} />)
    await body()
    act(() => emit({ draftId: DRAFT_ID, accountId: account.id, change: 'locked' }))
    expect(status()).toHaveTextContent('已在发送队列中')
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })

  it('shows 保存失败 with a 重试 button that saves again', async () => {
    const { client } = setup()
    const text = await body()
    client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'storageUnavailable', message: 'x', field: null }))
    fireEvent.change(text, { target: { value: 'x' } })
    await waitFor(() => expect(status()).toHaveTextContent('保存失败'), { timeout: 3000 })
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    await waitFor(() => expect(status()).toHaveTextContent('已保存'))
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })
})

describe('attachments', () => {
  const file = { id: 'a1', fileName: '报表.pdf', mediaType: 'application/pdf', size: 2048, origin: 'user' as const, inline: false, contentId: null, fromTemplate: false }

  it('dispatches the attachment menu action through the draft revision and host picker', async () => {
    const { client } = setup()
    await body()
    client.addAttachments.mockResolvedValue(draft({ revision: 2, attachments: [file] }))
    await act(async () => { expect(invokeAppMenuCommand('attach')).toBe(true) })
    expect(client.addAttachments).toHaveBeenCalledWith(DRAFT_ID, 1)
    expect(await screen.findByText(file.fileName)).toBeInTheDocument()
  })

  it('attaches through the host picker at the saved revision and lists the file', async () => {
    const { client } = setup()
    await body()
    client.addAttachments.mockResolvedValue(draft({ revision: 2, attachments: [file] }))
    await userEvent.click(screen.getByRole('button', { name: '添加附件' }))
    expect(client.addAttachments).toHaveBeenCalledWith(DRAFT_ID, 1)
    const list = await screen.findByRole('list', { name: '附件' })
    expect(within(list).getByText('报表.pdf')).toBeInTheDocument()
    expect(within(list).getByText('2 KB')).toBeInTheDocument()
  })

  it('writes pending text first and keeps it: only the revision advances after an attachment command', async () => {
    const { client } = setup()
    const text = await body()
    fireEvent.change(text, { target: { value: '<p>新内容</p>' } })
    client.addAttachments.mockResolvedValue(draft({ revision: 3, attachments: [file] }))
    await userEvent.click(screen.getByRole('button', { name: '添加附件' }))
    expect(client.updateDraft).toHaveBeenCalled()
    expect(client.addAttachments).toHaveBeenCalledWith(DRAFT_ID, 2)
    expect(await body()).toHaveValue('<p>新内容</p>')
    fireEvent.change(text, { target: { value: '<p>再改</p>' } })
    await waitFor(() => expect(client.updateDraft).toHaveBeenCalledTimes(2), { timeout: 3000 })
    expect(client.updateDraft.mock.calls[1][0].expectedRevision).toBe(3)
  })

  it('removes an attachment by id', async () => {
    const { client } = setup(draft({ attachments: [file] }))
    await body()
    client.removeAttachment.mockResolvedValue(draft({ revision: 2 }))
    await userEvent.click(await screen.findByRole('button', { name: '移除 报表.pdf' }))
    expect(client.removeAttachment).toHaveBeenCalledWith({ draftId: DRAFT_ID, attachmentId: 'a1', expectedRevision: 1 })
    await waitFor(() => expect(screen.queryByText('报表.pdf')).not.toBeInTheDocument())
  })

  describe('files dragged from the OS', () => {
    const inside = { x: 50, y: 50 }
    const drag = (overrides: Partial<FileDragEvent> = {}): FileDragEvent => ({ dropId: 'd1', phase: 'drop', position: inside, files: 1, folders: 0, images: false, ...overrides })
    // jsdom lays nothing out; the composer occupies 0..100 on both axes.
    const placeComposer = () => {
      const region = document.querySelector('[data-slot="composer"]') as HTMLElement
      region.getBoundingClientRect = () => ({ left: 0, top: 0, right: 100, bottom: 100, width: 100, height: 100, x: 0, y: 0, toJSON: () => ({}) })
    }
    const ready = async () => {
      const result = setup()
      await body()
      placeComposer()
      const listener = result.client.onFilesDropped.mock.calls.at(-1)![0]
      return { ...result, listener }
    }
    afterEach(() => { bodyHandle.insertInlineImages.mockClear(); bodyHandle.dropTargetAt.mockReset(); bodyHandle.dropTargetAt.mockReturnValue(null) })

    it('attaches a drop on the composer, claiming it by its id', async () => {
      const { client, listener } = await ready()
      client.addDroppedAttachments.mockResolvedValue({ draft: draft({ revision: 2, attachments: [file] }), inserted: [], attachedInstead: 0 })
      act(() => listener(drag()))
      await waitFor(() => expect(client.addDroppedAttachments).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 1, dropId: 'd1', placement: 'attachment' }))
      expect(await screen.findByText('报表.pdf')).toBeInTheDocument()
    })

    it('ignores a drop outside the composer', async () => {
      const { client, listener } = await ready()
      act(() => listener(drag({ position: { x: 300, y: 50 } })))
      await act(async () => {})
      expect(client.addDroppedAttachments).not.toHaveBeenCalled()
    })

    it('takes a drop anywhere on a composer window', async () => {
      const { client } = setup(draft(), [account], { dropAnywhere: true })
      await body()
      const listener = client.onFilesDropped.mock.calls.at(-1)![0]
      client.addDroppedAttachments.mockResolvedValue({ draft: draft({ revision: 2 }), inserted: [], attachedInstead: 0 })
      act(() => listener(drag({ position: { x: 300, y: 50 } })))
      await waitFor(() => expect(client.addDroppedAttachments).toHaveBeenCalledWith(expect.objectContaining({ placement: 'attachment' })))
    })

    it('highlights the composer while files are over it, and stops when they leave', async () => {
      const { listener } = await ready()
      act(() => listener(drag({ phase: 'enter' })))
      expect(await screen.findByText('松开以添加附件')).toBeInTheDocument()
      act(() => listener(drag({ phase: 'over', position: { x: 300, y: 50 } })))
      await waitFor(() => expect(screen.queryByText('松开以添加附件')).not.toBeInTheDocument())
      act(() => listener(drag({ phase: 'over' })))
      expect(await screen.findByText('松开以添加附件')).toBeInTheDocument()
      act(() => listener(drag({ phase: 'leave', position: null })))
      await waitFor(() => expect(screen.queryByText('松开以添加附件')).not.toBeInTheDocument())
    })

    it('puts images dropped on the body where they were dropped, and says when one had to be attached', async () => {
      const { client, listener } = await ready()
      bodyHandle.dropTargetAt.mockReturnValue({ position: 7, caret: { left: 40, top: 40, height: 18 } })
      act(() => listener(drag({ phase: 'enter', images: true, files: 2 })))
      expect(await screen.findByText('松开以插入到正文')).toBeInTheDocument()
      const inserted = [{ attachmentId: 'i1', contentId: 'c1@example.com', fileName: 'a.png' }]
      client.addDroppedAttachments.mockResolvedValue({ draft: draft({ revision: 3 }), inserted, attachedInstead: 1 })
      act(() => listener(drag({ images: true, files: 2 })))
      await waitFor(() => expect(client.addDroppedAttachments).toHaveBeenCalledWith(expect.objectContaining({ placement: 'inline' })))
      await waitFor(() => expect(bodyHandle.insertInlineImages).toHaveBeenCalledWith(inserted, 7))
      expect(await screen.findByText('1 张图片无法放进正文，已作为附件添加')).toBeInTheDocument()
      expect(screen.queryByText('松开以插入到正文')).not.toBeInTheDocument()
    })

    it('attaches images dropped outside the body, and attaches them if finding the spot fails', async () => {
      const { client, listener } = await ready()
      client.addDroppedAttachments.mockResolvedValue({ draft: draft({ revision: 2 }), inserted: [], attachedInstead: 0 })
      act(() => listener(drag({ images: true })))
      await waitFor(() => expect(client.addDroppedAttachments).toHaveBeenLastCalledWith(expect.objectContaining({ placement: 'attachment' })))
      bodyHandle.dropTargetAt.mockImplementation(() => { throw new Error('layout') })
      act(() => listener(drag({ dropId: 'd2', images: true })))
      await waitFor(() => expect(client.addDroppedAttachments).toHaveBeenLastCalledWith(expect.objectContaining({ dropId: 'd2', placement: 'attachment' })))
      expect(bodyHandle.insertInlineImages).not.toHaveBeenCalled()
    })

    it('says folders were left out, and adds nothing when there was nothing else', async () => {
      const { client, listener } = await ready()
      act(() => listener(drag({ phase: 'enter', files: 0, folders: 2 })))
      await act(async () => {})
      expect(screen.queryByText('松开以添加附件')).not.toBeInTheDocument()
      act(() => listener(drag({ files: 0, folders: 2 })))
      expect(await screen.findByText('文件夹不能作为附件，已跳过 2 个')).toBeInTheDocument()
      expect(client.addDroppedAttachments).not.toHaveBeenCalled()
    })

    it('shows a failed drop in the bottom bar', async () => {
      const { client, listener } = await ready()
      client.addDroppedAttachments.mockRejectedValue(new MailxClientError({ code: 'attachmentTooLarge', message: 'x', field: null }))
      act(() => listener(drag()))
      expect(await screen.findByText('附件总大小超过上限。')).toBeInTheDocument()
    })
  })

  describe('pasting files from the OS clipboard', () => {
    const pngFile = { id: 'a2', fileName: 'photo.png', mediaType: 'image/png', size: 2048, origin: 'user' as const, inline: true, contentId: 'photo@x.test', fromTemplate: false }
    const dispatchPaste = (target: Element, { files = [] as File[], types = [] as string[], html = '', text = '' } = {}) => {
      const event = createEvent.paste(target)
      Object.defineProperty(event, 'clipboardData', {
        value: {
          files,
          types,
          getData: (mime: string) => (mime === 'text/html' ? html : mime === 'text/plain' ? text : ''),
        },
      })
      fireEvent(target, event)
      return event
    }

    afterEach(() => { bodyHandle.insertInlineImages.mockClear() })

    it('inserts copied OS image files inline, keeps other OS files as attachments, and shows foldersSkipped toast', async () => {
      const { client } = setup()
      const text = await body()
      const inserted = [{ attachmentId: 'a2', contentId: 'photo@x.test', fileName: 'photo.png' }]
      client.addClipboardAttachments.mockResolvedValue({
        draft: draft({ revision: 2, attachments: [file, pngFile] }),
        inserted,
        folders: 1,
      })
      const png = new File([new Uint8Array([1, 2, 3])], 'photo.png', { type: 'image/png' })
      const event = dispatchPaste(text, { files: [png], types: ['Files'] })
      expect(event.defaultPrevented).toBe(true)
      await waitFor(() => expect(client.addClipboardAttachments).toHaveBeenCalledWith(DRAFT_ID, 1))
      expect(await screen.findByText('报表.pdf')).toBeInTheDocument()
      expect(screen.queryByText('photo.png')).not.toBeInTheDocument()
      expect(await screen.findByText('文件夹不能作为附件，已跳过 1 个')).toBeInTheDocument()
      expect(client.addInlineImageBytes).not.toHaveBeenCalled()
      expect(client.addAttachmentBytes).not.toHaveBeenCalled()
      expect(bodyHandle.insertInlineImages).toHaveBeenCalledWith(inserted)
    })

    it('shows foldersSkipped toast without falling back when OS clipboard holds only folders', async () => {
      const { client } = setup()
      const text = await body()
      client.addClipboardAttachments.mockResolvedValue({ draft: null, inserted: [], folders: 2 })
      dispatchPaste(text, { types: ['Files'] })
      await waitFor(() => expect(client.addClipboardAttachments).toHaveBeenCalledWith(DRAFT_ID, 1))
      expect(await screen.findByText('文件夹不能作为附件，已跳过 2 个')).toBeInTheDocument()
      expect(client.addAttachmentBytes).not.toHaveBeenCalled()
      expect(client.addInlineImageBytes).not.toHaveBeenCalled()
    })

    it('falls back to inline image insertion for in-memory screenshot bitmaps when OS file clipboard is empty', async () => {
      const { client } = setup()
      const text = await body()
      client.addClipboardAttachments.mockResolvedValue(null)
      const inserted = [{ attachmentId: 'i1', contentId: 'shot@example.com', fileName: 'shot.png' }]
      client.addInlineImageBytes.mockResolvedValue({ draft: draft({ revision: 2 }), inserted })
      const shot = new File([new Uint8Array([1, 2, 3])], 'shot.png', { type: 'image/png' })
      dispatchPaste(text, { files: [shot], types: ['Files'] })
      await waitFor(() => expect(client.addClipboardAttachments).toHaveBeenCalledWith(DRAFT_ID, 1))
      await waitFor(() => expect(client.addInlineImageBytes).toHaveBeenCalledWith(DRAFT_ID, 1, 'shot.png', expect.any(Uint8Array)))
      expect(bodyHandle.insertInlineImages).toHaveBeenCalledWith(inserted)
      expect(client.addAttachmentBytes).not.toHaveBeenCalled()
    })

    it('falls back to addAttachmentBytes for non-image virtual files and adds them before inline images', async () => {
      const { client } = setup()
      const text = await body()
      client.addClipboardAttachments.mockResolvedValue(null)
      const order: string[] = []
      client.addAttachmentBytes.mockImplementation(async (_id, expectedRevision, fileName) => {
        order.push(`attach:${fileName}:${expectedRevision}`)
        return draft({ revision: expectedRevision + 1, attachments: [file] })
      })
      const inserted = [{ attachmentId: 'i1', contentId: 'shot@example.com', fileName: 'shot.png' }]
      client.addInlineImageBytes.mockImplementation(async (_id, expectedRevision, fileName) => {
        order.push(`inline:${fileName}:${expectedRevision}`)
        return { draft: draft({ revision: expectedRevision + 1, attachments: [file] }), inserted }
      })
      const pdf = new File([new Uint8Array([37, 80, 68, 70])], 'report.pdf', { type: 'application/pdf' })
      const shot = new File([new Uint8Array([1, 2, 3])], 'shot.png', { type: 'image/png' })
      dispatchPaste(text, { files: [shot, pdf], types: ['Files'] })
      await waitFor(() => expect(client.addInlineImageBytes).toHaveBeenCalled())
      expect(order).toEqual(['attach:report.pdf:1', 'inline:shot.png:2'])
      expect(await screen.findByText('报表.pdf')).toBeInTheDocument()
      expect(bodyHandle.insertInlineImages).toHaveBeenCalledWith(inserted)
    })

    it('attaches an image the body refuses when pasted from bytes', async () => {
      const { client } = setup()
      const text = await body()
      client.addClipboardAttachments.mockResolvedValue(null)
      client.addInlineImageBytes.mockRejectedValueOnce(new MailxClientError({ code: 'unsupportedImage', message: 'x', field: null }))
      client.addAttachmentBytes.mockResolvedValueOnce(draft({ revision: 2, attachments: [file] }))
      const svg = new File(['<svg xmlns="http://www.w3.org/2000/svg"/>'], 'diagram.svg', { type: 'image/svg+xml' })
      dispatchPaste(text, { files: [svg], types: ['Files'] })
      await waitFor(() => expect(client.addAttachmentBytes).toHaveBeenCalledWith(DRAFT_ID, 1, 'diagram.svg', expect.any(Uint8Array)))
      expect(bodyHandle.insertInlineImages).not.toHaveBeenCalled()
    })

    it('attaches clipboard files pasted on the composer shell outside inputs, while leaving subject input paste alone', async () => {
      const { client } = setup()
      await body()
      client.addClipboardAttachments.mockResolvedValue({
        draft: draft({ revision: 2, attachments: [file] }),
        inserted: [],
        folders: 0,
      })

      const subject = screen.getByRole('textbox', { name: '主题' })
      const inputEvent = dispatchPaste(subject, { types: ['Files'], text: '报表.pdf' })
      expect(inputEvent.defaultPrevented).toBe(false)
      expect(client.addClipboardAttachments).not.toHaveBeenCalled()

      const region = document.querySelector('[data-slot="composer"]') as HTMLElement
      const shellEvent = dispatchPaste(region, { types: ['Files'] })
      expect(shellEvent.defaultPrevented).toBe(true)
      await waitFor(() => expect(client.addClipboardAttachments).toHaveBeenCalledWith(DRAFT_ID, 1))
      expect(await screen.findByText('报表.pdf')).toBeInTheDocument()
    })
  })

  it('shows a typed core error and resyncs the list after a failed add', async () => {
    const { client } = setup()
    await body()
    client.addAttachments.mockRejectedValue(new MailxClientError({ code: 'attachmentTooLarge', message: 'x', field: null }))
    client.getDraft.mockResolvedValue(draft({ revision: 2, attachments: [file] }))
    await userEvent.click(screen.getByRole('button', { name: '添加附件' }))
    expect(await screen.findByText('附件总大小超过上限。')).toBeInTheDocument()
    expect(await screen.findByText('报表.pdf')).toBeInTheDocument()
  })

  it('shows attachments of a locked draft but offers no change', async () => {
    const { client } = setup(draft({ attachments: [file] }))
    const text = await body()
    client.updateDraft.mockRejectedValueOnce(new MailxClientError({ code: 'draftLocked', message: 'x', field: null }))
    fireEvent.change(text, { target: { value: 'late' } })
    await waitFor(() => expect(screen.getByRole('textbox', { name: '正文' })).toBeDisabled(), { timeout: 3000 })
    expect(screen.getByText('报表.pdf')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '移除 报表.pdf' })).toBeDisabled()
    expect(screen.getByRole('button', { name: '添加附件' })).toBeDisabled()
  })

  it('marks an over-limit draft and still lets the core refuse the send', async () => {
    const big = { ...file, size: 25 * 1024 * 1024 }
    const { client } = setup(draft({ attachments: [big] }))
    client.attachmentPolicy.mockResolvedValue({ maxTotalBytes: 20 * 1024 * 1024, maxCount: 20, serverLimitMb: null })
    await body()
    expect(await screen.findByText(/附件总大小超过 20\.0 MB 的上限/)).toBeInTheDocument()
    client.queueSend.mockRejectedValue(new MailxClientError({ code: 'attachmentTooLarge', message: 'x', field: null }))
    await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), 'li@example.org{Enter}')
    await userEvent.type(screen.getByRole('textbox', { name: '主题' }), '你好')
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await screen.findByRole('button', { name: '确认发送' })
    await new Promise((resolve) => setTimeout(resolve, 450))
    await userEvent.click(screen.getByRole('button', { name: '确认发送' }))
    expect(await screen.findByText('附件总大小超过上限。')).toBeInTheDocument()
  })

  it('hints at a smaller server limit without blocking', async () => {
    const { client } = setup(draft({ attachments: [{ ...file, size: 3 * 1024 * 1024 }] }))
    client.attachmentPolicy.mockResolvedValue({ maxTotalBytes: 20 * 1024 * 1024, maxCount: 20, serverLimitMb: 2 })
    await body()
    expect(await screen.findByText(/约 2 MB/)).toBeInTheDocument()
  })
})


it.each(['trusted', 'needsConfirmation'] as const)('checks the Exchange credential before preparing a send (%s)', async (trust) => {
  const { imap: _imap, smtp: _smtp, ...common } = account
  void _imap; void _smtp
  const sender: Account = { ...common, backend: 'ews', ews: { url: 'https://mail.example.com/EWS/Exchange.asmx', username: 'EXAMPLE\\alice' }, authentication: { kind: 'ewsNtlm', credential: { id: 'ews-secret', generation: 1, passwordConfigured: true, trust } } }
  const { client } = setup(draft({ to: [{ name: null, address: 'recipient@example.com' }], subject: 'Exchange' }), [sender])
  await body()
  await userEvent.click(screen.getByRole('button', { name: '发送' }))
  if (trust === 'trusted') expect(await screen.findByRole('button', { name: '确认发送' })).toBeInTheDocument()
  else {
    expect(await screen.findByRole('alert')).toHaveTextContent('凭证需要重新确认')
    expect(screen.queryByRole('button', { name: '确认发送' })).not.toBeInTheDocument()
  }
  expect(client.queueSend).not.toHaveBeenCalled()
})

const zhang = { name: '张三', address: 'zs@example.com' }
const li = { name: null, address: 'li@example.org' }
const wang = { name: '王五', address: 'ww@example.com' }
const rowsCollapsed = () => headerRows().hasAttribute('data-collapsed')
const summary = () => document.querySelector('[data-slot="composer-header-summary"]') as HTMLElement

describe('sender picker', () => {
  const personal = exampleAccount({ id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', displayName: '个人邮箱', emailAddress: 'me@home.example', color: '#16a34a' })

  it('names accounts by account name, the address after it, and lists what recipients will see', async () => {
    setup(draft(), [account, personal])
    await body()
    const picker = screen.getByRole('combobox', { name: '发件人' })
    expect(picker).toHaveTextContent('工作邮箱work@example.com')
    await userEvent.click(picker)
    const options = await screen.findAllByRole('option')
    // Each option: avatar, account name, then the sender line (the avatar's initial is decorative text).
    expect(options[0]).toHaveTextContent(/工作邮箱\s*林薇 <work@example.com>$/)
    expect(options[1]).toHaveTextContent(/个人邮箱\s*me@home.example$/)
    expect(options[0]).toHaveAttribute('aria-selected', 'true')
  })

  it('is plain text with one account, read as 发件人：<name>', async () => {
    setup()
    await body()
    expect(within(headerRows()).getByRole('group', { name: '发件人：工作邮箱' })).toBeInTheDocument()
    expect(screen.queryByRole('combobox', { name: '发件人' })).not.toBeInTheDocument()
  })

  const alias = (address: string, extra: Partial<SenderIdentity> = {}): SenderIdentity => ({
    id: `id-${address}`, accountId: account.id, address, senderName: null, replyTo: null,
    signature: { mode: 'followAccount' }, replySignature: { mode: 'auto' }, smtp: null, sentFolder: null, template: [], bcc: [], isWildcard: false, hidden: false, isPrimary: false, isDefault: false, ...extra,
  })
  const primary: SenderIdentity = { ...alias(account.emailAddress), id: null, isPrimary: true, isDefault: true }

  it.each(['untrusted account', 'signed-out account', 'untrusted alias', 'missing alias password'])(
    'checks the resolved wildcard alias server before sending (%s)', async (scenario) => {
      const auth = exampleAccount().authentication
      const oauth = { id: 'grant', generation: 1, trust: 'trusted' as const, credentialConfigured: false }
      const owner: Account = { ...account, authentication: scenario === 'signed-out account' ? {
        kind: 'oauth2', state: 'needsReauthorization', imap: oauth, smtp: oauth,
        configuration: { providerId: 'test', issuer: 'issuer', clientRegistrationId: 'client', authorizationSubject: null, targetMailboxResource: null },
      } : { ...auth, smtp: { ...auth.smtp, trust: scenario === 'untrusted account' ? 'needsConfirmation' : 'trusted' } } }
      const identity = alias('*@relay.test', { isWildcard: true, smtp: { ...account.smtp,
        trust: scenario === 'untrusted alias' ? 'needsConfirmation' : 'trusted', passwordConfigured: scenario !== 'missing alias password' } })
      setup(draft({ senderAddress: 'desk@relay.test', subject: 'Project', to: [li] }), [owner], { identities: [primary, identity] })
      await body()
      await userEvent.click(screen.getByRole('button', { name: '发送' }))
      if (scenario.endsWith('account')) expect(await screen.findByRole('button', { name: '确认发送' })).toBeVisible()
      else expect(await screen.findByRole('alert')).toHaveTextContent('这个别名的发信服务器密码')
    })

  it('lists an account\'s aliases under its name and saves the chosen address', async () => {
    const { client } = setup(draft(), [account], {
      identities: [primary, alias('sales@example.com', { senderName: '销售部' }), alias('secret@example.com', { hidden: true })],
    })
    await body()
    const picker = await screen.findByRole('combobox', { name: '发件人' })
    await userEvent.click(picker)
    const options = await screen.findAllByRole('option')
    // The hidden alias is not offered; the others show what recipients will see.
    expect(options.map((option) => option.textContent)).toEqual(['林薇 <work@example.com>', '销售部 <sales@example.com>'])
    await userEvent.click(options[1])
    expect(picker).toHaveTextContent('工作邮箱sales@example.com')
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(
      expect.objectContaining({ accountId: account.id, senderAddress: 'sales@example.com' })), { timeout: 3000 })

    await userEvent.click(picker)
    await userEvent.click((await screen.findAllByRole('option'))[0])
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(
      expect.objectContaining({ senderAddress: null })), { timeout: 3000 })
  })

  it('keeps showing a hidden alias the draft already uses', async () => {
    setup(draft({ senderAddress: 'secret@example.com' }), [account], { identities: [primary, alias('secret@example.com', { hidden: true })] })
    await body()
    const picker = await screen.findByRole('combobox', { name: '发件人' })
    expect(picker).toHaveTextContent('工作邮箱secret@example.com')
    await userEvent.click(picker)
    expect(await screen.findAllByRole('option')).toHaveLength(2)
  })

  it('asks for a new sender when the draft\'s alias was removed', async () => {
    setup(draft({ senderAddress: 'gone@example.com' }), [account], { identities: [primary] })
    await body()
    const picker = await screen.findByRole('combobox', { name: '发件人' })
    await waitFor(() => expect(picker).toHaveTextContent('选择发件账号'))
    expect(picker).not.toHaveTextContent('gone@example.com')
  })

  it('saves only a confirmed, valid concrete address from a wildcard', async () => {
    const { client } = setup(draft({ to: [li] }), [account, personal], {
      identities: [primary, alias('*@team.example', { accountId: personal.id, isWildcard: true, signature: { mode: 'specific', signatureId: 'team-signature' } })],
    })
    client.applyDraftSignature.mockResolvedValue(draft({ accountId: personal.id, senderAddress: 'Sales+tag@team.example', revision: 3 }))
    await body()
    const picker = await screen.findByRole('combobox', { name: '发件人' })
    await userEvent.click(picker)
    await userEvent.click(await screen.findByRole('option', { name: '任意地址@team.example' }))
    const local = await screen.findByRole('textbox', { name: '@ 前的地址' })
    await waitFor(() => expect(local).toHaveFocus())
    await userEvent.type(local, 'bad..name{Enter}')
    expect(local).toHaveAttribute('aria-invalid', 'true')
    expect(screen.getByRole('alert')).toHaveTextContent('@ 前地址')
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled()
    expect(client.updateDraft).not.toHaveBeenCalled()
    await userEvent.clear(local)
    await userEvent.type(local, 'Sales+tag{Enter}')
    expect(picker).toHaveTextContent('个人邮箱Sales+tag@team.example')
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
      accountId: personal.id, senderAddress: 'Sales+tag@team.example',
    })), { timeout: 3000 })
    expect(client.applyDraftSignature).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 2, signatureId: 'team-signature' })
  })

  it('marks the current hidden wildcard and resolves an exact alias on blur', async () => {
    const { client } = setup(draft({ senderAddress: 'Desk@example.com' }), [account], {
      identities: [primary, alias('*@example.com', { hidden: true, isWildcard: true, bcc: ['archive@a.test'] }),
        alias('Sales@example.com', { bcc: ['sales@a.test'] })],
    })
    await body()
    const picker = await screen.findByRole('combobox', { name: '发件人' })
    expect(picker).toHaveTextContent('工作邮箱Desk@example.com')
    expect(await screen.findByText('将自动密送给 archive@a.test')).toBeInTheDocument()
    await userEvent.click(picker)
    expect(await screen.findByRole('option', { name: /Desk@example.com/ })).toHaveAttribute('aria-selected', 'true')
    await userEvent.click(screen.getByRole('option', { name: '任意地址@example.com' }))
    const local = await screen.findByRole('textbox', { name: '@ 前的地址' })
    expect(local).toHaveValue('Desk')
    await userEvent.clear(local)
    await userEvent.type(local, 'sales')
    await userEvent.tab()
    expect(picker).toHaveTextContent('Sales@example.com')
    expect(screen.getByText('将自动密送给 sales@a.test')).toBeInTheDocument()
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
      senderAddress: 'Sales@example.com',
    })), { timeout: 3000 })
  })

  it.each(['rename', 'hide', 'delete'])('cancels pending wildcard input on %s and never revives it', async (change) => {
    const wildcard = alias('*@team.test', { isWildcard: true })
    const { client } = setup(draft({ to: [li] }), [account], { identities: [primary, wildcard] })
    await body()
    const open = async () => {
      await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
      await userEvent.click(await screen.findByRole('option', { name: '任意地址@team.test' }))
      return screen.findByRole('textbox', { name: '@ 前的地址' })
    }
    const local = await open()
    await userEvent.type(local, 'Unconfirmed')
    const changed = client.onIdentitiesChanged.mock.calls.at(-1)![0]
    await act(async () => changed(change === 'delete' ? [primary] : [primary, change === 'hide'
      ? { ...wildcard, hidden: true } : { ...wildcard, address: '*@other.test' }]))
    await waitFor(() => expect(screen.queryByRole('textbox', { name: '@ 前的地址' })).toBeNull())
    await act(async () => changed([primary, wildcard]))
    await screen.findByRole('combobox', { name: '发件人' })
    expect(screen.queryByRole('textbox', { name: '@ 前的地址' })).toBeNull()
    expect(screen.getByRole('button', { name: '发送' })).toBeEnabled()
    expect(await open()).toHaveValue('')
    expect(client.updateDraft).not.toHaveBeenCalled()
  })

  it.each(['sender switch', 'manual selection'])('keeps edits and signature images when a %s response arrives late', async (mode) => {
    const image = '<img src="cid:stamp@team.test">'
    const signature = '<div data-mailx-signature="team-signature"><p>Team' + image + '</p></div>'
    const oldSignature = mode === 'manual selection' ? '<div data-mailx-signature="old"><p>Old signature</p></div>' : ''
    const initial = draft({ subject: 'Before', bodyHtml: '<p>Original</p>' + oldSignature, untouchedFingerprint: untouchedFingerprint('', '') })
    const { client } = setup(initial, [account], {
      identities: [primary, alias('help@team.test', { signature: { mode: 'specific', signatureId: 'team-signature' } })],
      signatures: [{ id: 'team-signature', name: 'Team', bodyHtml: '<p>Team</p>', bodyText: 'Team', editorMode: 'visual', images: [], isDefault: false, createdAt: '', updatedAt: '' }],
    })
    const editor = await body()
    let finish!: (draft: Draft) => void
    client.applyDraftSignature.mockImplementation(() => new Promise((resolve) => { finish = resolve }))
    if (mode === 'sender switch') {
      await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
      await userEvent.click(await screen.findByRole('option', { name: /help@team.test/ }))
    } else {
      await userEvent.click(screen.getByRole('button', { name: '选择签名' }))
      await userEvent.click(await screen.findByRole('menuitem', { name: 'Team' }))
    }
    await waitFor(() => expect(client.applyDraftSignature).toHaveBeenCalledTimes(1))
    const revision = client.applyDraftSignature.mock.calls[0][0].expectedRevision + 1
    const subject = screen.getByRole('textbox', { name: '主题' })
    fireEvent.change(subject, { target: { value: 'Latest subject' } })
    await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), 'someone@example.org{Enter}')
    fireEvent.change(editor, { target: { value: '<p>New text</p>' + oldSignature } })
    await act(async () => finish({ ...initial, revision, bodyHtml: '<p>Original</p>' + signature,
      attachments: [{ id: 'image', fileName: 'stamp.png', mediaType: 'image/png', contentId: 'stamp@team.test', inline: true, size: 64, origin: 'user', fromTemplate: false }] }))
    expect(subject).toHaveValue('Latest subject')
    const html = (editor as HTMLTextAreaElement).value
    expect(html).toContain('<p>New text</p>')
    expect(html).toContain(signature)
    expect(html).not.toContain('Old signature')
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
      expectedRevision: revision, subject: 'Latest subject', bodyHtml: html,
      to: [{ name: null, address: 'someone@example.org' }],
    })), { timeout: 3000 })
  })

  it('does not append a default signature when switching sender on an edit-as-new draft', async () => {
    const { client } = setup(draft({ subject: 'Weekly report', bodyHtml: '<p>Original body</p>' }), [account], {
      identities: [primary, alias('help@team.test', { signature: { mode: 'specific', signatureId: 'team-signature' } })],
      signatures: [{ id: 'team-signature', name: 'Team', bodyHtml: '<p>Team</p>', bodyText: 'Team', editorMode: 'visual', images: [], isDefault: false, createdAt: '', updatedAt: '' }],
    })
    await body()
    await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
    await userEvent.click(await screen.findByRole('option', { name: /help@team.test/ }))
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ senderAddress: 'help@team.test' })))
    expect(client.applyDraftSignature).not.toHaveBeenCalled()
  })

  it('does not append a default signature when switching sender on an empty-body edit-as-new draft', async () => {
    const { client } = setup(draft({ subject: 'Attachment only', bodyHtml: '', sourceEmailId: 'mail-1' }), [account], {
      identities: [primary, alias('help@team.test', { signature: { mode: 'specific', signatureId: 'team-signature' } })],
      signatures: [{ id: 'team-signature', name: 'Team', bodyHtml: '<p>Team</p>', bodyText: 'Team', editorMode: 'visual', images: [], isDefault: false, createdAt: '', updatedAt: '' }],
    })
    await body()
    await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
    await userEvent.click(await screen.findByRole('option', { name: /help@team.test/ }))
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ senderAddress: 'help@team.test' })))
    expect(client.applyDraftSignature).not.toHaveBeenCalled()
  })

  it('still applies the switched sender default signature on an empty-body mailto-style draft', async () => {
    const { client } = setup(draft({ to: [li], subject: 'Inquiry', bodyHtml: '', untouchedFingerprint: null, sourceEmailId: null }), [account], {
      identities: [primary, alias('help@team.test', { signature: { mode: 'specific', signatureId: 'team-signature' } })],
      signatures: [{ id: 'team-signature', name: 'Team', bodyHtml: '<p>Team</p>', bodyText: 'Team', editorMode: 'visual', images: [], isDefault: false, createdAt: '', updatedAt: '' }],
    })
    client.applyDraftSignature.mockResolvedValue(draft({
      to: [li],
      subject: 'Inquiry',
      senderAddress: 'help@team.test',
      bodyHtml: '<div data-mailx-signature="team-signature"><p>Team</p></div>',
      revision: 3,
    }))
    await body()
    await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
    await userEvent.click(await screen.findByRole('option', { name: /help@team.test/ }))
    await waitFor(() => expect(client.applyDraftSignature).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 2, signatureId: 'team-signature' }))
  })

  it('uses the sender reply signature when switching sender on a reply draft', async () => {
    const { client } = setup(draft({
      kind: 'reply',
      to: [li],
      subject: 'Re: Inquiry',
      bodyHtml: '<p></p><div data-mailx-signature="full-sig"><p>Full</p></div><blockquote>Hi</blockquote>',
    }), [account], {
      identities: [
        primary,
        alias('help@team.test', {
          signature: { mode: 'specific', signatureId: 'full-sig' },
          replySignature: { mode: 'specific', signatureId: 'short-sig' },
        }),
      ],
      signatures: [
        { id: 'full-sig', name: 'Full', bodyHtml: '<p>Full</p>', bodyText: 'Full', editorMode: 'visual', images: [], isDefault: true, createdAt: '', updatedAt: '' },
        { id: 'short-sig', name: 'Short', bodyHtml: '<p>Short</p>', bodyText: 'Short', editorMode: 'visual', images: [], isDefault: false, createdAt: '', updatedAt: '' },
      ],
    })
    client.applyDraftSignature.mockResolvedValue(draft({
      kind: 'reply',
      to: [li],
      subject: 'Re: Inquiry',
      senderAddress: 'help@team.test',
      bodyHtml: '<p></p><div data-mailx-signature="short-sig"><p>Short</p></div><blockquote>Hi</blockquote>',
      revision: 3,
    }))
    await body()
    await userEvent.click(await screen.findByRole('combobox', { name: '发件人' }))
    await userEvent.click(await screen.findByRole('option', { name: /help@team.test/ }))
    await waitFor(() => expect(client.applyDraftSignature).toHaveBeenCalledWith({ draftId: DRAFT_ID, expectedRevision: 2, signatureId: 'short-sig' }))
  })

  it('shows the primary auto-Bcc count and full tooltip only in the expanded header', async () => {
    setup(draft({ to: [li] }), [account], { identities: [{ ...primary, bcc: ['one@example.net', 'two@example.net'] }] })
    const hint = await screen.findByRole('button', { name: '将自动密送给 2 个地址' })
    await userEvent.hover(hint)
    expect(await screen.findByText('one@example.net, two@example.net', { selector: '[data-slot="tooltip-content"]' })).toBeInTheDocument()
    fireEvent.focus(await body())
    await waitFor(() => expect(rowsCollapsed()).toBe(true))
    expect(screen.queryByText('将自动密送给 2 个地址')).toBeNull()
  })

  it('puts the MCP note and the host controls at the end of the From row', async () => {
    setup(draft({ origin: 'mcp' }), [account], { headerActions: <button type="button">关闭写信</button> })
    await body()
    const fromRow = document.getElementById('composer-from-label')!.parentElement!
    expect(within(fromRow).getByText('由 MCP 创建')).toBeInTheDocument()
    const actions = document.querySelector('[data-slot="composer-header-actions"]') as HTMLElement
    expect(within(actions).getByRole('button', { name: '关闭写信' })).toBeInTheDocument()
  })
})

describe('Cc and Bcc rows', () => {
  it('open and take focus with Cmd/Ctrl+Alt+C and +B, matched by physical key', async () => {
    setup()
    await body()
    const subject = screen.getByRole('textbox', { name: '主题' })
    // macOS Option changes the character (ç), so only `code` identifies the key.
    fireEvent.keyDown(subject, { key: 'ç', code: 'KeyC', metaKey: true, altKey: true })
    expect(await screen.findByRole('combobox', { name: '抄送' })).toHaveFocus()
    fireEvent.keyDown(screen.getByRole('combobox', { name: '抄送' }), { key: 'b', code: 'KeyB', ctrlKey: true, altKey: true })
    expect(await screen.findByRole('combobox', { name: '密送' })).toHaveFocus()
    // Already open: the shortcut only moves focus.
    fireEvent.keyDown(screen.getByRole('combobox', { name: '密送' }), { key: 'c', code: 'KeyC', ctrlKey: true, altKey: true })
    await waitFor(() => expect(screen.getByRole('combobox', { name: '抄送' })).toHaveFocus())
  })

  it('leave AltGr (Ctrl+Alt on Windows layouts) typing alone', async () => {
    setup()
    await body()
    const subject = screen.getByRole('textbox', { name: '主题' })
    const event = createEvent.keyDown(subject, { key: 'ć', code: 'KeyC', ctrlKey: true, altKey: true, modifierAltGraph: true })
    fireEvent(subject, event)
    expect(event.defaultPrevented).toBe(false)
    expect(screen.queryByRole('combobox', { name: '抄送' })).not.toBeInTheDocument()
  })

  it('reach the shortcut before the body editor does', async () => {
    setup()
    const text = await body()
    const event = createEvent.keyDown(text, { key: 'ç', code: 'KeyC', metaKey: true, altKey: true })
    const inner = vi.fn()
    text.addEventListener('keydown', inner)
    fireEvent(text, event)
    expect(inner).not.toHaveBeenCalled()
    expect(event.defaultPrevented).toBe(true)
    expect(await screen.findByRole('combobox', { name: '抄送' })).toHaveFocus()
  })

  it('show the shortcut in the toggle tooltips', async () => {
    setup()
    await body()
    await userEvent.hover(screen.getByRole('button', { name: '密送' }))
    // The platform's own modifier, never both.
    expect(await screen.findByText(`密送（${MOD_KEY}+Alt+B）`)).toBeInTheDocument()
  })

  it('fold away when left empty, and stay when they have an address', async () => {
    setup()
    await body()
    await userEvent.click(screen.getByRole('button', { name: '抄送' }))
    expect(screen.getByRole('combobox', { name: '抄送' })).toHaveFocus()
    await userEvent.click(screen.getByRole('textbox', { name: '主题' }))
    expect(screen.queryByRole('combobox', { name: '抄送' })).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '抄送' }))
    await userEvent.type(screen.getByRole('combobox', { name: '抄送' }), 'c@x.com')
    await userEvent.click(screen.getByRole('textbox', { name: '主题' }))
    expect(screen.getByRole('combobox', { name: '抄送' })).toBeInTheDocument()
  })

  it('keep a draft’s Cc row open while its last address is removed, then fold once left', async () => {
    setup(draft({ cc: [li] }))
    const cc = await screen.findByRole('combobox', { name: '抄送' })
    await userEvent.click(cc)
    await userEvent.keyboard('{Backspace}')
    expect(cc).toBeInTheDocument()
    await userEvent.click(screen.getByRole('textbox', { name: '主题' }))
    expect(screen.queryByRole('combobox', { name: '抄送' })).not.toBeInTheDocument()
  })
})

describe('moving recipients', () => {
  it('moves a chip to another row from its menu, keeping one copy and opening the row', async () => {
    const { client } = setup(draft({ to: [zhang, li], bcc: [li] }))
    await body()
    fireEvent.contextMenu(within(headerRows()).getByRole('button', { name: '张三' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '移到抄送' }))
    const cc = screen.getByRole('combobox', { name: '抄送' }).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(cc).getByRole('button', { name: '张三' })).toBeInTheDocument()

    fireEvent.contextMenu(within(headerRows()).getAllByRole('button', { name: 'li@example.org' })[0])
    await userEvent.click(await screen.findByRole('menuitem', { name: '移到密送' }))
    const bcc = screen.getByRole('combobox', { name: '密送' }).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(bcc).getAllByRole('button', { name: 'li@example.org' })).toHaveLength(1)

    // The Cc row was emptied from elsewhere, so it folds away.
    fireEvent.contextMenu(within(cc).getByRole('button', { name: '张三' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '移到收件人' }))
    expect(screen.queryByRole('combobox', { name: '抄送' })).not.toBeInTheDocument()
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({ to: [zhang], cc: [], bcc: [li] })), { timeout: 3000 })
  })
})

describe('selecting recipients', () => {
  // jsdom lacks what @dnd-kit/dom's PositionObserver and feedback need once a drag starts.
  const originalIntersectionObserver = globalThis.IntersectionObserver
  const originalElementFromPoint = document.elementFromPoint
  const originalDocumentGetAnimations = document.getAnimations
  const originalAnimate = Element.prototype.animate
  const originalSetPointerCapture = Element.prototype.setPointerCapture
  const originalReleasePointerCapture = Element.prototype.releasePointerCapture

  beforeEach(() => {
    if (typeof globalThis.IntersectionObserver === 'undefined') {
      vi.stubGlobal('IntersectionObserver', class {
        observe() {}
        unobserve() {}
        disconnect() {}
        takeRecords() { return [] }
      })
    }
    document.elementFromPoint = vi.fn(() => null)
    document.getAnimations = vi.fn(() => [])
    Element.prototype.animate = vi.fn(() => ({ finished: Promise.resolve(), cancel: vi.fn(), finish: vi.fn() }) as unknown as Animation)
    Element.prototype.setPointerCapture = vi.fn()
    Element.prototype.releasePointerCapture = vi.fn()
  })

  afterEach(() => {
    if (originalIntersectionObserver) vi.stubGlobal('IntersectionObserver', originalIntersectionObserver)
    else Reflect.deleteProperty(globalThis, 'IntersectionObserver')
    document.elementFromPoint = originalElementFromPoint
    document.getAnimations = originalDocumentGetAnimations
    Element.prototype.animate = originalAnimate
    Element.prototype.setPointerCapture = originalSetPointerCapture
    Element.prototype.releasePointerCapture = originalReleasePointerCapture
    Object.defineProperty(navigator, 'clipboard', { value: undefined, configurable: true })
  })

  const mockClipboard = () => {
    const writeText = vi.fn(async () => undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    return writeText
  }
  const hint = () => document.querySelector('[data-slot="recipient-selection-hint"]') as HTMLElement | null
  const rowOf = (label: string) => screen.getByRole('combobox', { name: label }).closest('[data-slot="recipient-field"]') as HTMLElement
  const rect = (left: number, top: number, width: number, height: number) => ({ x: left, y: top, left, top, width, height, right: left + width, bottom: top + height, toJSON: () => ({}) }) as DOMRect

  const dispatchPointer = (target: Document | Element, type: 'pointerdown' | 'pointermove' | 'pointerup', x: number, y: number, init: PointerEventInit = {}) => {
    fireEvent(target, new PointerEvent(type, { bubbles: true, cancelable: true, button: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true, clientX: x, clientY: y, ...init }))
  }

  /** jsdom has no layout: give each chip and its row box so a sweep can hit them. */
  const layOutChips = (row: HTMLElement) => {
    const area = row.querySelector('[data-slot="recipient-chips"]') as HTMLElement
    const chips = Array.from(row.querySelectorAll<HTMLElement>('[data-recipient-chip]'))
    vi.spyOn(area, 'getBoundingClientRect').mockReturnValue(rect(0, 0, 600, 32))
    chips.forEach((chip, index) => {
      vi.spyOn(chip, 'getBoundingClientRect').mockReturnValue(rect(index * 90, 4, 80, 20))
    })
    return { area, chips }
  }

  it('sweeps chips from the blank part of a row, shows the hint and copies the focused row only', async () => {
    const writeText = mockClipboard()
    setup(draft({ to: [zhang, li], cc: [wang] }))
    await body()
    const to = rowOf('收件人')
    const { area, chips } = layOutChips(to)

    act(() => {
      dispatchPointer(area, 'pointerdown', 300, 12)
      dispatchPointer(document, 'pointermove', 100, 12)
      dispatchPointer(document, 'pointerup', 100, 12)
    })

    expect(chips.map((chip) => chip.hasAttribute('data-selected'))).toEqual([false, true])
    expect(within(to).getByRole('button', { name: 'li@example.org' })).toHaveAttribute('aria-pressed', 'true')
    expect(within(rowOf('抄送')).getByRole('button', { name: '王五' })).toHaveAttribute('aria-pressed', 'false')
    expect(hint()).toHaveTextContent(`已选 1 个地址 · ${MOD_KEY}+C 复制 · Esc 取消`)

    const input = screen.getByRole('combobox', { name: '收件人' })
    expect(input).toHaveFocus()
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('li@example.org'))

    fireEvent.keyDown(input, { key: 'Escape' })
    expect(hint()).toBeNull()
    expect(chips.some((chip) => chip.hasAttribute('data-selected'))).toBe(false)
  })

  it('selects every chip of the focused row with Cmd/Ctrl+A and copies names and addresses', async () => {
    const writeText = mockClipboard()
    setup(draft({ to: [zhang, li], cc: [wang] }))
    await body()
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })

    expect(within(rowOf('收件人')).getByRole('button', { name: '张三' })).toHaveAttribute('aria-pressed', 'true')
    expect(within(rowOf('抄送')).getByRole('button', { name: '王五' })).toHaveAttribute('aria-pressed', 'false')
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('张三 <zs@example.com>, li@example.org'))
  })

  it('Shift+click selects a chip without editing it, and a plain click still edits it', async () => {
    setup(draft({ to: [zhang, li] }))
    await body()
    const alpha = within(headerRows()).getByRole('button', { name: '张三' })
    fireEvent.click(alpha, { shiftKey: true })
    expect(alpha).toHaveAttribute('aria-pressed', 'true')
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveValue('')

    fireEvent.click(alpha)
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveValue('张三 <zs@example.com>')
  })

  it('still starts a dnd chip drag from an unselected chip, and a drag that starts on a selected chip sweeps instead', async () => {
    const { client } = setup(draft({ to: [zhang, li] }))
    await body()
    const row = rowOf('收件人')
    const { chips } = layOutChips(row)
    const zhangChip = within(row).getByRole('button', { name: '张三' })
    const input = screen.getByRole('combobox', { name: '收件人' })

    // Existing cross-row move: an unselected chip still picks up a dnd-kit drag after a few pixels.
    act(() => {
      dispatchPointer(zhangChip, 'pointerdown', 40, 12)
      dispatchPointer(document, 'pointermove', 70, 12)
    })
    await waitFor(() => expect(chips[0]).toHaveAttribute('data-dragging', 'true'))
    act(() => { dispatchPointer(document, 'pointerup', 70, 12) })
    await waitFor(() => expect(chips[0]).not.toHaveAttribute('data-dragging'))
    expect(chips[0]).not.toHaveAttribute('data-selected')

    // A drag that starts on a selected chip is a selection sweep: no chip drag, no edit, chip stays put.
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    expect(chips.every((chip) => chip.hasAttribute('data-selected'))).toBe(true)
    act(() => {
      dispatchPointer(zhangChip, 'pointerdown', 40, 12)
      dispatchPointer(document, 'pointermove', 120, 12)
    })
    await new Promise((resolve) => setTimeout(resolve, 30))
    expect(chips.some((chip) => chip.hasAttribute('data-dragging'))).toBe(false)
    act(() => { dispatchPointer(document, 'pointerup', 120, 12) })
    fireEvent.click(zhangChip)
    expect(within(row).getByRole('button', { name: '张三' })).toBeInTheDocument()
    expect(chips.every((chip) => chip.hasAttribute('data-selected'))).toBe(true)
    expect(input).toHaveValue('')
    expect(client.updateDraft).not.toHaveBeenCalledWith(expect.objectContaining({ cc: expect.anything() }))
  })

  it('Shift+drag and Cmd/Ctrl+drag on an unselected chip sweep the selection and never start a dnd chip drag', async () => {
    setup(draft({ to: [zhang, li] }))
    await body()
    const row = rowOf('收件人')
    const { chips } = layOutChips(row)
    const zhangChip = within(row).getByRole('button', { name: '张三' })

    act(() => {
      dispatchPointer(zhangChip, 'pointerdown', 40, 12, { shiftKey: true })
      dispatchPointer(document, 'pointermove', 120, 12, { shiftKey: true })
    })
    await new Promise((resolve) => setTimeout(resolve, 30))
    expect(chips.some((chip) => chip.hasAttribute('data-dragging'))).toBe(false)
    act(() => { dispatchPointer(document, 'pointerup', 120, 12, { shiftKey: true }) })

    expect(chips.map((chip) => chip.hasAttribute('data-selected'))).toEqual([true, true])
    expect(within(row).getByRole('button', { name: '张三' })).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveValue('')

    fireEvent.keyDown(screen.getByRole('combobox', { name: '收件人' }), { key: 'Escape' })
    expect(chips.some((chip) => chip.hasAttribute('data-selected'))).toBe(false)

    act(() => {
      dispatchPointer(zhangChip, 'pointerdown', 40, 12, { metaKey: true })
      dispatchPointer(document, 'pointermove', 120, 12, { metaKey: true })
    })
    await new Promise((resolve) => setTimeout(resolve, 30))
    expect(chips.some((chip) => chip.hasAttribute('data-dragging'))).toBe(false)
    act(() => { dispatchPointer(document, 'pointerup', 120, 12, { metaKey: true }) })

    expect(chips.map((chip) => chip.hasAttribute('data-selected'))).toEqual([true, true])
    expect(within(row).getByRole('button', { name: '张三' })).toBeInTheDocument()
  })
})

describe('header collapse', () => {
  it('folds sender and recipients into one line while the body has keyboard focus, keeping the subject', async () => {
    setup(draft({ to: [zhang, li], cc: [wang], subject: '周报' }))
    const text = await body()
    expect(rowsCollapsed()).toBe(false)
    act(() => text.focus())
    expect(rowsCollapsed()).toBe(true)
    // Nothing the user did caused it (a reply opens with the body focused), so it does not animate.
    expect(headerRows().className).not.toContain('transition')
    expect(headerRows().firstElementChild).toHaveAttribute('inert')
    expect(summary()).toHaveAccessibleName('展开发件人和收件人：工作邮箱 → 张三、li@example.org · 抄送 1 人')
    expect(summary().parentElement).not.toHaveAttribute('inert')
    expect(screen.getByRole('textbox', { name: '主题' })).toBeVisible()
    // The subject is part of the header that stays; focusing it keeps the summary.
    act(() => screen.getByRole('textbox', { name: '主题' }).focus())
    expect(rowsCollapsed()).toBe(true)
  })

  it('keeps the sender and recipient rows expanded while writing when the setting is off', async () => {
    setup(draft({ to: [zhang, li], cc: [wang] }), [account], { compose: { collapseHeader: false } })
    const text = await body()
    act(() => text.focus())
    expect(rowsCollapsed()).toBe(false)
    expect(headerRows().firstElementChild).not.toHaveAttribute('inert')
    expect(summary().parentElement).toHaveAttribute('inert')
    expect(screen.getByRole('combobox', { name: '收件人' })).toBeVisible()
    expect(screen.getByRole('combobox', { name: '抄送' })).toBeVisible()
    await userEvent.click(text)
    await userEvent.keyboard('a')
    expect(rowsCollapsed()).toBe(false)
  })

  it('shows Cc count clearly in the collapsed summary and reveals all Cc chips when expanded', async () => {
    const cc1 = { name: '抄送一', address: 'cc1@example.com' }
    const cc2 = { name: '抄送二', address: 'cc2@example.com' }
    const cc3 = { name: '抄送三', address: 'cc3@example.com' }
    setup(draft({ kind: 'replyAll', to: [zhang], cc: [cc1, cc2, cc3], subject: 'Re: 评审' }))
    const text = await body()
    act(() => text.focus())
    expect(rowsCollapsed()).toBe(true)
    expect(summary()).toHaveAccessibleName('展开发件人和收件人：工作邮箱 → 张三 · 抄送 3 人')

    await userEvent.click(summary())
    expect(rowsCollapsed()).toBe(false)
    expect(screen.getByRole('combobox', { name: '抄送' })).toBeVisible()
    expect(screen.getByText('抄送一')).toBeInTheDocument()
    expect(screen.getByText('抄送三')).toBeInTheDocument()
  })

  it('waits for a click to finish before folding, so the text under the pointer stays put', async () => {
    setup(draft({ to: [zhang] }))
    const text = await body()
    await userEvent.click(text)
    expect(rowsCollapsed()).toBe(false)
    await waitFor(() => expect(rowsCollapsed()).toBe(true), { timeout: 2000 })
    expect(headerRows().className).toContain('duration-150')
  })

  it('folds at once when typing starts after a click', async () => {
    setup(draft({ to: [zhang] }))
    const text = await body()
    await userEvent.click(text)
    await userEvent.keyboard('a')
    expect(rowsCollapsed()).toBe(true)
  })

  it('expands from the summary by click or Enter and puts focus in the To field', async () => {
    setup(draft({ to: [zhang] }))
    const text = await body()
    act(() => text.focus())
    await userEvent.click(summary())
    expect(rowsCollapsed()).toBe(false)
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveFocus()

    act(() => text.focus())
    act(() => summary().focus())
    await userEvent.keyboard('{Enter}')
    expect(rowsCollapsed()).toBe(false)
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveFocus()
  })

  it('expands for the Cc shortcut', async () => {
    setup(draft({ to: [zhang] }))
    const text = await body()
    act(() => text.focus())
    fireEvent.keyDown(text, { key: 'ç', code: 'KeyC', metaKey: true, altKey: true })
    expect(rowsCollapsed()).toBe(false)
    expect(await screen.findByRole('combobox', { name: '抄送' })).toHaveFocus()
  })

  it('stays expanded without recipients, with an invalid address or with an error showing', async () => {
    const first = setup()
    let text = await body()
    act(() => text.focus())
    expect(rowsCollapsed()).toBe(false)
    first.view.unmount()

    const second = setup()
    text = await body()
    await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), 'nope,')
    act(() => text.focus())
    expect(rowsCollapsed()).toBe(false)
    second.view.unmount()

    setup(draft({ to: [zhang] }), [exampleAccount({ id: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc' })])
    text = await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    act(() => text.focus())
    expect(rowsCollapsed()).toBe(false)
  })
})

describe('forgotten attachment reminder', () => {
  const file = { id: 'a1', fileName: '报表.pdf', mediaType: 'application/pdf', size: 2048, origin: 'user' as const, inline: false, contentId: null, fromTemplate: false }
  const reminder = () => document.querySelector('[data-slot="attachment-reminder"]') as HTMLElement | null
  const sendButton = () => document.querySelector('[data-stage]') as HTMLElement

  it('stops the first press when the body mentions an attachment and none is added', async () => {
    const { client } = setup(draft({ to: [zhang], subject: '报价', bodyHtml: '<p>报价单见附件。</p>' }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByText('正文提到了附件，但还没有添加')).toBeInTheDocument()
    expect(sendButton()).toHaveAttribute('data-stage', 'idle')
    expect(client.queueSend).not.toHaveBeenCalled()
  })

  it('checks a new message’s subject too, in either language, and ignores inline images', async () => {
    setup(draft({ to: [zhang], subject: 'Contract attached', attachments: [{ ...file, inline: true, contentId: 'c1', fromTemplate: false }] }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByText('正文提到了附件，但还没有添加')).toBeInTheDocument()
  })

  it('does not ask when a file is attached, or when only the quoted original mentions one', async () => {
    const first = setup(draft({ to: [zhang], bodyHtml: '<p>见附件</p>', attachments: [file] }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(sendButton()).toHaveAttribute('data-stage', 'confirm'))
    expect(reminder()).toBeNull()
    first.view.unmount()

    setup(draft({ kind: 'reply', to: [zhang], subject: 'Re: 报价', bodyHtml: '<p>收到，谢谢</p><p>张三 写道：</p><blockquote><p>报价单见附件</p></blockquote>' }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(sendButton()).toHaveAttribute('data-stage', 'confirm'))
    expect(reminder()).toBeNull()
  })

  it('checks a forward above its header only, and never an inherited subject', async () => {
    const original = '<p></p><p>---------- 转发的邮件 ----------</p><p>发件人：张三</p><p>主题：合同附件</p><p>合同见附件</p>'
    const first = setup(draft({ kind: 'forward', to: [zhang], subject: 'Fwd: 合同附件', bodyHtml: `<p>请看</p>${original}` }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await waitFor(() => expect(sendButton()).toHaveAttribute('data-stage', 'confirm'))
    expect(reminder()).toBeNull()
    first.view.unmount()

    setup(draft({ kind: 'forward', to: [zhang], subject: 'Fwd: 合同', bodyHtml: `<p>附上我的批注</p>${original}` }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(await screen.findByText('正文提到了附件，但还没有添加')).toBeInTheDocument()
  })

  it('sits in its own row above the bottom bar, leaving the save status there', async () => {
    setup(draft({ to: [zhang], bodyHtml: '<p>附上合同</p>' }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(reminder()!.nextElementSibling).toContainElement(sendButton())
    expect(reminder()).toHaveTextContent('正文提到了附件，但还没有添加添加附件仍要发送')
    expect(status()).toBeVisible()
  })

  it('仍要发送 goes straight to the confirm stage, which still needs the second press', async () => {
    const { client } = setup(draft({ to: [zhang], bodyHtml: '<p>Please see the enclosed form.</p>' }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    await userEvent.click(within(reminder()!).getByRole('button', { name: '仍要发送' }))
    await waitFor(() => expect(sendButton()).toHaveAttribute('data-stage', 'confirm'))
    expect(sendButton()).toHaveFocus()
    expect(reminder()).toBeNull()
    expect(client.queueSend).not.toHaveBeenCalled()
    await new Promise((resolve) => setTimeout(resolve, 450))
    await userEvent.click(sendButton())
    expect(client.queueSend).toHaveBeenCalledTimes(1)
  })

  it('添加附件 opens the picker; once a file is added the notice goes and the button stays at 发送', async () => {
    const { client } = setup(draft({ to: [zhang], bodyHtml: '<p>附上合同</p>' }))
    await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    client.addAttachments.mockResolvedValue(draft({ revision: 2, to: [zhang], bodyHtml: '<p>附上合同</p>', attachments: [file] }))
    await userEvent.click(within(reminder()!).getByRole('button', { name: '添加附件' }))
    expect(client.addAttachments).toHaveBeenCalledTimes(1)
    await waitFor(() => expect(reminder()).toBeNull())
    expect(sendButton()).toHaveAttribute('data-stage', 'idle')
  })

  it('goes away on any edit and is checked again on the next press', async () => {
    setup(draft({ to: [zhang], bodyHtml: '<p>附上合同</p>' }))
    const text = await body()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(reminder()).not.toBeNull()
    fireEvent.change(text, { target: { value: '<p>附上合同。</p>' } })
    expect(reminder()).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '发送' }))
    expect(reminder()).not.toBeNull()
  })
})

describe('recipient suggestions in the composer', () => {
  it('asks the client, leaves out addresses in any row and keeps the header open while picking', async () => {
    const { client } = setup(draft({ cc: [li] }))
    await body()
    client.suggestContacts.mockResolvedValue([{ name: null, address: 'li@example.org' }, { name: 'Lily', address: 'lily@example.com' }])
    await userEvent.type(screen.getByRole('combobox', { name: '收件人' }), 'li')
    const list = await screen.findByRole('listbox')
    expect(client.suggestContacts).toHaveBeenCalledWith('li', expect.any(Number), true)
    expect(within(list).getAllByRole('option').map((option) => option.textContent)).toEqual(['Lilylily@example.com'])
    await userEvent.click(within(list).getByRole('option'))
    const to = screen.getByRole('combobox', { name: '收件人' }).closest('[data-slot="recipient-field"]') as HTMLElement
    expect(within(to).getByRole('button', { name: 'Lily' })).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveFocus()
    expect(rowsCollapsed()).toBe(false)
  })
})

describe('reply subject change detach pill', () => {
  it('shows the keep/detach pill when editing a reply subject, toggles detachThread, and auto-reattaches on revert', async () => {
    const { client } = setup(draft({
      kind: 'reply',
      sourceEmailId: 'orig-1',
      sourceSubject: '测试222',
      threadDetached: false,
      to: [zhang],
      subject: 'Re: 测试222',
    }))
    await body()
    const subjectInput = screen.getByRole('textbox', { name: '主题' })
    expect(screen.queryByRole('button', { name: '保持原对话' })).not.toBeInTheDocument()

    // Editing the base subject reveals the inline pill.
    await userEvent.clear(subjectInput)
    await userEvent.type(subjectInput, 'Re: 测试222的方法')
    const pill = await screen.findByRole('button', { name: '保持原对话' })
    expect(pill).toHaveAttribute('aria-pressed', 'false')

    // Toggling switches to "作为新对话" and sends `detachThread: true`.
    client.updateDraft.mockImplementation(async (req) => draft({
      kind: 'reply',
      sourceEmailId: 'orig-1',
      sourceSubject: '测试222',
      threadDetached: req.detachThread ?? false,
      to: req.to,
      subject: req.subject,
      bodyHtml: req.bodyHtml,
      revision: req.expectedRevision + 1,
    }))
    await userEvent.click(pill)
    await waitFor(() => expect(screen.getByRole('button', { name: '作为新对话' })).toHaveAttribute('aria-pressed', 'true'))
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
      subject: 'Re: 测试222的方法',
      detachThread: true,
    })))

    // Reverting the subject back to match sourceSubject hides the pill and auto-reattaches.
    await userEvent.clear(subjectInput)
    await userEvent.type(subjectInput, 'Re: 测试222')
    expect(screen.queryByRole('button', { name: '作为新对话' })).not.toBeInTheDocument()
    await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
      subject: 'Re: 测试222',
      detachThread: false,
    })), { timeout: 3000 })
  })
})
