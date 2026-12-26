import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { beforeAll, describe, expect, it, vi } from 'vitest'
import type { MailBodyEditorHandle } from '../mail-body-editor'
import { testClient } from '@/features/accounts/test-fixtures'
import type { ComposeTask, Draft, DraftKind, RunSnapshot } from '@/generated/accounts'
import { mockDraftBody } from '@/lib/mock-draft-body'
import { exampleAccount } from '@/features/accounts/test-fixtures'
import { MailBodyEditor } from './test-harness'

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))

beforeAll(() => {
  Range.prototype.getBoundingClientRect = () => new DOMRect()
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
})

const snapshot = (over: Partial<RunSnapshot> = {}): RunSnapshot => ({
  runId: 'r1', kind: 'composeAssist', state: 'running', text: '', tools: [], reasoning: [], toolsAvailable: false, compacted: false,
  error: null, finishedReason: null, completedAt: null, seq: 1, conversationId: null, pending: null, ...over,
})

function draft(bodyHtml: string, kind: DraftKind = 'new'): Draft {
  return {
    id: 'd', accountId: 'a', senderAddress: null, kind, origin: 'user', sourceEmailId: null, to: [], cc: [], bcc: [], subject: '',
    ...mockDraftBody(bodyHtml), inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null,
    createdAt: 't', updatedAt: 't', revision: 1, attachments: [],
  }
}

async function setup({ bodyHtml = '<p></p>', kind = 'new' as DraftKind, usable = true, onOpenSettings }: { bodyHtml?: string; kind?: DraftKind; usable?: boolean; onOpenSettings?: () => void } = {}) {
  const client = testClient([exampleAccount()])
  client.composeAssistState.mockResolvedValue({ usable, consented: true, service: 'OpenAI' })
  let send: (event: unknown) => void = () => undefined
  client.onAssistantEvent.mockImplementation((listener) => { send = listener as never; return () => undefined })
  const started: ComposeTask[] = []
  let pendingStart: Promise<RunSnapshot> | null = null
  client.composeAssistStart.mockImplementation((_draftId, task) => {
    started.push(task)
    pendingStart = Promise.resolve(snapshot())
    return pendingStart
  })
  const handle: { current: MailBodyEditorHandle | null } = { current: null }
  const view = render(<MailBodyEditor client={client} draft={draft(bodyHtml, kind)} handleRef={handle} onOpenSettings={onOpenSettings} />)
  /** Like the host: the run is under way before its events arrive. */
  const emit = async (...kinds: { runId: string; seq: number; kind: unknown }[]) => {
    await waitFor(() => expect(client.composeAssistStart).toHaveBeenCalled())
    await act(async () => {
      await pendingStart
      for (const kind of kinds) send(kind)
    })
  }
  const body = await screen.findByRole('textbox', { name: '正文' }, { timeout: 5000 })
  if (usable) await screen.findByRole('button', { name: 'AI 写作' }, { timeout: 5000 })
  return { client, started, emit, body, view, handle }
}
const text = (delta: string, seq = 2) => ({ runId: 'r1', seq, kind: { type: 'text', delta } })
const done = (reason = 'stop') => ({ runId: 'r1', seq: 3, kind: { type: 'finished', reason } })
const completed = { runId: 'r1', seq: 4, kind: { type: 'state', state: 'completed' } }
/** The card as it is now: its DOM changes as the run moves between states. */
const cardRegion = () => screen.getByRole('region', { name: /起草|改写|校对|AI 写作/ })
describe('writing help', () => {
  it('offers nothing when the assistant cannot help', async () => {
    await setup({ usable: false })
    await waitFor(() => expect(screen.queryByRole('button', { name: 'AI 写作' })).not.toBeInTheDocument())
  })

  it('drafts from the empty body with Cmd/Ctrl+J and takes the answer in one undoable step', async () => {
    const { client, started, emit, body } = await setup()
    fireEvent.click(body)
    await waitFor(() => expect(screen.getByRole('button', { name: /让 AI 起草/ })).toBeInTheDocument())
    fireEvent.keyDown(body, { code: 'KeyJ', key: 'j', metaKey: true })
    const prompt = await screen.findByRole('textbox', { name: '起草要求' })
    fireEvent.change(prompt, { target: { value: '婉拒，下周再约' } })
    fireEvent.submit(prompt.closest('form')!)
    await waitFor(() => expect(started).toEqual([{ type: 'draft', instruction: '婉拒，下周再约' }]))
    expect(client.composeAssistStart).toHaveBeenCalledWith('d', { type: 'draft', instruction: '婉拒，下周再约' })
    await screen.findByRole('region', { name: '起草' })
    await emit(text('你好，'), text('下周再约。', 3), { ...done(), seq: 4 }, { ...completed, seq: 5 })
    await waitFor(() => expect(cardRegion()).toHaveTextContent('下周再约。'))
    fireEvent.keyDown(cardRegion(), { key: 'Enter' })
    await waitFor(() => expect(body).toHaveTextContent('下周再约。'))
    expect(screen.queryByRole('region', { name: '起草' })).not.toBeInTheDocument()
  })

  it('opens the selection menu over the text with Cmd/Ctrl+J', async () => {
    const { body, handle } = await setup({ bodyHtml: '<p>今年可能不行</p><p>保持原样</p>' })
    await act(async () => { handle.current?.setSelection({ from: 1, to: 7 }) })
    fireEvent.keyDown(body, { code: 'KeyJ', key: 'j', metaKey: true })
    const bubble = await screen.findByRole('toolbar', { name: 'AI 写作工具' })
    expect(within(bubble).getByRole('button', { name: /改写/ })).toBeInTheDocument()
    expect(within(bubble).getByRole('button', { name: '校对' })).toBeInTheDocument()
  })

  it('rewrites the selection and only the answer replaces it', async () => {
    const { started, emit, body, handle } = await setup({ bodyHtml: '<p>今年可能不行</p><p>保持原样</p>' })
    // The same window the selection menu opens: its items are covered by the toolbar menu here.
    await act(async () => { handle.current?.setSelection({ from: 1, to: 7 }) })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '更正式' }))
    await waitFor(() => expect(started).toEqual([{ type: 'rewrite', text: '今年可能不行', style: { type: 'formal' } }]))
    await screen.findByRole('region', { name: '改写 · 更正式' })
    await emit(text('今年恐怕不便'), done(), completed)
    await waitFor(() => expect(cardRegion()).toHaveTextContent('今年恐怕不便'))
    // The text being rewritten is dimmed while the card is open.
    await waitFor(() => expect(body.querySelector('.mail-ai-source')).toHaveTextContent('今年可能不行'))
    fireEvent.click(within(cardRegion()).getByRole('button', { name: /采用/ }))
    await waitFor(() => expect(body.querySelectorAll('p')[0]).toHaveTextContent('今年恐怕不便'))
    expect(body.querySelectorAll('p')[1]).toHaveTextContent('保持原样')
    expect(body.querySelector('.mail-ai-source')).toBeNull()
  })

  it('a proofread shows its changes and sends nothing with them', async () => {
    const { started, emit, body } = await setup({ bodyHtml: '<p>teh meeting</p>' })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '校对' }))
    await waitFor(() => expect(started).toEqual([{ type: 'proofread', text: 'teh meeting' }]))
    await screen.findByRole('region', { name: '校对' })
    await emit(text('the meeting'), done(), completed)
    await waitFor(() => expect(within(cardRegion()).getByLabelText(/处修改/)).toBeInTheDocument())
    expect(cardRegion().querySelector('del')).toHaveTextContent('teh')
    expect(cardRegion().querySelector('ins')).toHaveTextContent('the')
    fireEvent.click(within(cardRegion()).getByRole('button', { name: /采用/ }))
    await waitFor(() => expect(body.querySelector('p')).toHaveTextContent('the meeting'))
  })

  it('proofread preserves mixed inline colors, highlights, fonts, sizes, underlines and paragraph indents in one undoable step', async () => {
    const { emit, body } = await setup({
      bodyHtml: '<p data-indent="1">普通错别字 <span data-color="red"><mark data-highlight="yellow">重点teh提醒</mark></span> <span data-font="serif" data-size="18"><u>请确认</u></span></p><p>第二段普通内容</p>',
    })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '校对' }))
    await screen.findByRole('region', { name: '校对' })
    await emit(text('普通正确字 重点the提醒 请确认\n\n第二段普通内容'), done(), completed)
    await waitFor(() => expect(within(cardRegion()).getByLabelText(/处修改/)).toBeInTheDocument())
    fireEvent.click(within(cardRegion()).getByRole('button', { name: /采用/ }))
    await waitFor(() => expect(body.textContent).toContain('重点the提醒'))
    const firstParagraph = body.querySelectorAll('p')[0]
    expect(firstParagraph).toHaveAttribute('data-indent', '1')
    expect(firstParagraph).toHaveTextContent('普通正确字 重点the提醒 请确认')
    expect(firstParagraph.querySelector('[data-color="red"]')).toHaveTextContent('重点the提醒')
    expect(firstParagraph.querySelector('mark[data-highlight="yellow"]')).toHaveTextContent('重点the提醒')
    expect(firstParagraph.querySelector('[data-font="serif"]')).toHaveTextContent('请确认')
    expect(firstParagraph.querySelector('[data-size="18"]')).toHaveTextContent('请确认')
    expect(firstParagraph.querySelector('u')).toHaveTextContent('请确认')
    expect(body.querySelectorAll('p')[1]).toHaveTextContent('第二段普通内容')
    expect(body.innerHTML).not.toContain('style=')

    // Also verify first-line indent and single-step Undo directly via applyProofread.
    const { Editor } = await import('@tiptap/core')
    const { mailEditorOptions } = await import('../mail-body-editor-schema')
    const { applyProofread } = await import('./compose-ai')
    const direct = new Editor({
      ...mailEditorOptions(),
      content: '<p data-first-indent="1">普通teh <span data-color="red">红字错别</span></p>',
    })
    try {
      expect(applyProofread(direct, { from: 0, to: direct.state.doc.content.size }, '普通the 红字正确')).toBe(true)
      expect(direct.getHTML()).toBe('<p data-first-indent="1">普通the <span data-color="red">红字正确</span></p>')
      expect(direct.commands.undo()).toBe(true)
      expect(direct.getHTML()).toBe('<p data-first-indent="1">普通teh <span data-color="red">红字错别</span></p>')
    } finally {
      direct.destroy()
    }
  })

  it('rewrite preserves uniform color on a colored selection in both preview and accepted body without coloring mixed drafts', async () => {
    const { emit, body, handle } = await setup({
      bodyHtml: '<p><span data-color="red">今年可能不行</span></p><p>保持原样</p>',
    })
    // Selecting only the uniformly red paragraph preserves red in preview and adopted content.
    await act(async () => { handle.current?.setSelection({ from: 1, to: 7 }) })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '更正式' }))
    await screen.findByRole('region', { name: '改写 · 更正式' })
    await emit(text('今年恐怕不便'), done(), completed)
    await waitFor(() => expect(cardRegion().querySelector('.mail-ai-preview [data-color="red"]')).toHaveTextContent('今年恐怕不便'))
    expect(cardRegion().querySelector('.mail-ai-preview')?.innerHTML).not.toContain('style=')
    fireEvent.click(within(cardRegion()).getByRole('button', { name: /采用/ }))
    await waitFor(() => expect(body.querySelectorAll('p')[0].querySelector('[data-color="red"]')).toHaveTextContent('今年恐怕不便'))
    expect(body.querySelectorAll('p')[1]).toHaveTextContent('保持原样')
    expect(body.querySelectorAll('p')[1].querySelector('[data-color]')).toBeNull()
    expect(body.innerHTML).not.toContain('style=')
  })

  it('rewrite on a mixed-color draft does not color uncolored paragraphs', async () => {
    const { emit, body } = await setup({
      bodyHtml: '<p><span data-color="red">红字段落</span></p><p>普通段落</p>',
    })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '润色' }))
    await screen.findByRole('region', { name: '改写 · 润色' })
    await emit(text('第一段润色\n\n第二段润色'), done(), completed)
    await waitFor(() => expect(cardRegion().querySelector('.mail-ai-preview')).not.toBeNull())
    expect(cardRegion().querySelector('.mail-ai-preview [data-color]')).toBeNull()
    fireEvent.click(within(cardRegion()).getByRole('button', { name: /采用/ }))
    await waitFor(() => expect(body.textContent).toContain('第二段润色'))
    expect(body.querySelector('[data-color]')).toBeNull()
  })

  it('never rewrites the quoted original of a reply', async () => {
    const { client, started, handle } = await setup({ bodyHtml: '<p></p><p>On Monday, Chen wrote:</p><blockquote><p>original text</p></blockquote>', kind: 'reply' })
    // A selection inside the quoted original (the "On Monday…" line and the quote): never sent.
    await act(async () => { handle.current?.setSelection({ from: 3, to: 18 }) })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '校对' }))
    await waitFor(() => expect(screen.getByRole('region', { name: 'AI 写作' })).toHaveTextContent('引用的原邮件不会送去改写'))
    expect(started).toEqual([])
    expect(client.composeAssistStart).not.toHaveBeenCalled()
  })

  it('asks for consent in the card and starts again once given', async () => {
    const { client, emit } = await setup({ bodyHtml: '<p>text</p>' })
    client.composeAssistGrantConsent.mockResolvedValue({ connectionId: 'c1', baseUrl: 'https://api.example.test/v1' })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '校对' }))
    await screen.findByRole('region', { name: '校对' })
    await emit({ runId: 'r1', seq: 2, kind: { type: 'state', state: 'awaitingConsent' } })
    await waitFor(() => expect(cardRegion()).toHaveTextContent('OpenAI'))
    fireEvent.click(within(cardRegion()).getByRole('button', { name: '允许' }))
    fireEvent.click(await screen.findByRole('button', { name: '同意' }))
    await waitFor(() => expect(client.composeAssistGrantConsent).toHaveBeenCalled())
    await waitFor(() => expect(client.composeAssistStart).toHaveBeenCalledTimes(2))
  })

  it('drops the card when the text it is about is edited', async () => {
    const { emit, body } = await setup({ bodyHtml: '<p>text</p>' })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '校对' }))
    await screen.findByRole('region', { name: '校对' })
    await emit(text('the text'), done(), completed)
    await waitFor(() => expect(screen.getByRole('region', { name: '校对' })).toBeInTheDocument())
    // Type inside the rewritten text: the answer no longer describes it.
    fireEvent.click(body.querySelector('p')!)
    fireEvent.keyDown(body, { key: 'End' })
    fireEvent.keyPress(body, { key: '!' })
    fireEvent.input(body, { target: { textContent: 'text!' }, inputType: 'insertText' })
    await waitFor(() => expect(screen.queryByRole('region', { name: '校对' })).not.toBeInTheDocument())
  })

  it('drops section tags a model copied from its input, while streaming too', async () => {
    const { started, emit, body } = await setup()
    fireEvent.click(body)
    fireEvent.keyDown(body, { code: 'KeyJ', key: 'j', metaKey: true })
    const prompt = await screen.findByRole('textbox', { name: '起草要求' })
    fireEvent.change(prompt, { target: { value: '问好' } })
    fireEvent.submit(prompt.closest('form')!)
    await waitFor(() => expect(started).toHaveLength(1))
    await emit(text('<draft>\n你好，'), text('收到。\n</draft>', 3), { ...done(), seq: 4 }, { ...completed, seq: 5 })
    await waitFor(() => expect(cardRegion()).toHaveTextContent('收到。'))
    expect(cardRegion()).not.toHaveTextContent('<draft>')
    expect(cardRegion()).not.toHaveTextContent('</draft>')
    fireEvent.keyDown(cardRegion(), { key: 'Enter' })
    await waitFor(() => expect(body).toHaveTextContent('收到。'))
    expect(body.textContent).not.toContain('draft')
  })

  it('keeps the paragraphs a model wrote with single line breaks', async () => {
    const { started, emit, body } = await setup()
    fireEvent.click(body)
    fireEvent.keyDown(body, { code: 'KeyJ', key: 'j', metaKey: true })
    const prompt = await screen.findByRole('textbox', { name: '起草要求' })
    fireEvent.change(prompt, { target: { value: '问好' } })
    fireEvent.submit(prompt.closest('form')!)
    await waitFor(() => expect(started).toHaveLength(1))
    await emit(text('你好！\n好久不见了。'), text('\n祝好\nGuqier', 3), { ...done(), seq: 4 }, { ...completed, seq: 5 })
    await waitFor(() => expect(cardRegion()).toHaveTextContent('好久不见了。'))
    fireEvent.keyDown(cardRegion(), { key: 'Enter' })
    await waitFor(() => expect(body.textContent).toContain('好久不见了。'))
    const paragraphs = [...body.querySelectorAll('p')].map((p) => p.textContent)
    expect(paragraphs).toEqual(['你好！', '好久不见了。', '祝好', 'Guqier'])
  })

  it('shows exactly the HTML it inserts: the preview is the inserted content', async () => {
    const { started, emit, body } = await setup()
    fireEvent.click(body)
    fireEvent.keyDown(body, { code: 'KeyJ', key: 'j', metaKey: true })
    const prompt = await screen.findByRole('textbox', { name: '起草要求' })
    fireEvent.change(prompt, { target: { value: '问好' } })
    fireEvent.submit(prompt.closest('form')!)
    await waitFor(() => expect(started).toHaveLength(1))
    await emit(text('你好！\n好久不见了。\n- 第一件事\n- 第二件事'), { ...done(), seq: 3 }, { ...completed, seq: 4 })
    await waitFor(() => expect(cardRegion().querySelector('.mail-ai-preview')).not.toBeNull())
    const preview = cardRegion().querySelector('.mail-ai-preview')!
    const before = { paragraphs: preview.querySelectorAll('p').length, items: preview.querySelectorAll('li').length }
    fireEvent.keyDown(cardRegion(), { key: 'Enter' })
    await waitFor(() => expect(body.textContent).toContain('第二件事'))
    expect({ paragraphs: body.querySelectorAll('p').length, items: body.querySelectorAll('li').length }).toEqual(before)
    expect([...body.querySelectorAll('p')].map((p) => p.textContent)).toEqual(['你好！', '好久不见了。', '第一件事', '第二件事'])
  })

  it('keeps the blank lines a model wrote as the space between paragraphs', async () => {
    const { started, emit, body } = await setup()
    fireEvent.click(body)
    fireEvent.keyDown(body, { code: 'KeyJ', key: 'j', metaKey: true })
    const prompt = await screen.findByRole('textbox', { name: '起草要求' })
    fireEvent.change(prompt, { target: { value: '问好' } })
    fireEvent.submit(prompt.closest('form')!)
    await waitFor(() => expect(started).toHaveLength(1))
    await emit(text('你好！\n\n好久不见了。\n\n祝好\nGuqier'), { ...done(), seq: 3 }, { ...completed, seq: 4 })
    await waitFor(() => expect(cardRegion().querySelector('.mail-ai-preview')).not.toBeNull())
    // The blank lines are there before taking, in the same shape the draft will get.
    expect([...cardRegion().querySelectorAll('p')].filter((p) => !p.textContent)).toHaveLength(2)
    fireEvent.keyDown(cardRegion(), { key: 'Enter' })
    await waitFor(() => expect(body.textContent).toContain('Guqier'))
    expect([...body.querySelectorAll('p')].map((p) => p.textContent)).toEqual(['你好！', '', '好久不见了。', '', '祝好', 'Guqier'])
  })

  it('preserves fenced code blocks with internal blank lines and includes pre/hr in answerText', async () => {
    const { Editor } = await import('@tiptap/core')
    const { mailEditorOptions } = await import('../mail-body-editor-schema')
    const { answerHtml, answerText } = await import('./compose-ai')
    const editor = new Editor({ ...mailEditorOptions(), content: '<p></p>' })
    try {
      const sample = '步骤：\n```sh\necho one\n\necho two\n```\n\n---\n\n完成'
      const html = answerHtml(editor, sample)
      expect(html).toBe('<p>步骤：</p><pre><code>echo one\n\necho two</code></pre><p></p><hr><p></p><p>完成</p>')
      expect(answerText(editor, sample)).toBe('步骤：\necho one\n\necho two\n\n---\n\n完成')
    } finally {
      editor.destroy()
    }
  })

  it('keeps a list in one list when the model separates its items with blank lines', async () => {
    const { Editor } = await import('@tiptap/core')
    const { mailEditorOptions } = await import('../mail-body-editor-schema')
    const { answerHtml } = await import('./compose-ai')
    const editor = new Editor({ ...mailEditorOptions(), content: '<p></p>' })
    try {
      // One list: the numbering belongs to the list, not to a `start` a client may ignore.
      const html = answerHtml(editor, '1. 康复训练\n\n2. 交流\n\n3. 专业\n4. 行政\n5. 五年')
      expect(html).toBe('<ol><li><p>康复训练</p></li><li><p>交流</p></li><li><p>专业</p></li><li><p>行政</p></li><li><p>五年</p></li></ol>')
      expect(html).not.toContain('start=')
      // A paragraph between two lists ends the first, so the lists stay apart.
      expect(answerHtml(editor, '- 甲\n\n- 乙\n\n说明\n\n- 丙')).toBe(
        '<ul><li><p>甲</p></li><li><p>乙</p></li></ul><p></p><p>说明</p><p></p><ul><li><p>丙</p></li></ul>',
      )
    } finally {
      editor.destroy()
    }
  })

  it('opens the AI menu non-modally, dismisses open toolbar popups, and closes on Escape', async () => {
    await setup({ bodyHtml: '<p>你好</p>' })
    // Open a MailFormatToolbar popup first (Paragraph style), then interact with AI 写作 in leadingSlot.
    fireEvent.click(screen.getByRole('button', { name: /段落样式/ }))
    expect(await screen.findByRole('menu', { name: '段落样式' })).toBeInTheDocument()

    const aiButton = screen.getByRole('button', { name: 'AI 写作' })
    fireEvent.pointerDown(aiButton)
    fireEvent.click(aiButton)

    await waitFor(() => expect(screen.queryByRole('menu', { name: '段落样式' })).not.toBeInTheDocument())
    expect(await screen.findByRole('menuitem', { name: '起草…' })).toBeInTheDocument()
    // Non-modal menu never mounts a full-window InternalBackdrop over the frameless title bar.
    expect(document.querySelectorAll('[role="presentation"][data-base-ui-inert]')).toHaveLength(0)

    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('menuitem', { name: '起草…' })).not.toBeInTheDocument())
  })

  it('places the first-line selection bubble below the selection instead of over the toolbar and hides it when the toolbar menu opens', async () => {
    const { body, handle } = await setup({ bodyHtml: '<p>第一行文字</p>' })
    const surface = body.parentElement as HTMLElement
    vi.spyOn(surface, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 150, 600, 300))
    const editorView = (body as HTMLElement & { editor?: { view: { coordsAtPos: (pos: number) => { left: number; right: number; top: number; bottom: number } } } }).editor?.view
    if (editorView) {
      vi.spyOn(editorView, 'coordsAtPos').mockReturnValue({ left: 28, right: 90, top: 158, bottom: 178 })
    }

    fireEvent.focus(body)
    await act(async () => { handle.current?.setSelection({ from: 1, to: 6 }) })
    const bubble = await screen.findByRole('toolbar', { name: 'AI 写作工具' })
    expect(parseFloat(bubble.style.top)).toBeGreaterThanOrEqual(152)

    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    await screen.findByRole('menuitem', { name: '起草…' })
    expect(screen.queryByRole('toolbar', { name: 'AI 写作工具' })).not.toBeInTheDocument()
  })

  it('keeps focus on the prompt textarea after opening Draft from the AI menu', async () => {
    const frames: FrameRequestCallback[] = []
    const rafSpy = vi.spyOn(window, 'requestAnimationFrame').mockImplementation((callback) => {
      frames.push(callback)
      return frames.length
    })
    try {
      await setup({ bodyHtml: '<p>草稿内容</p>' })
      fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
      fireEvent.click(await screen.findByRole('menuitem', { name: '起草…' }))
      const prompt = await screen.findByRole('textbox', { name: '起草要求' })
      act(() => {
        for (const frame of frames.splice(0)) frame(0)
      })
      expect(document.activeElement).toBe(prompt)
    } finally {
      rafSpy.mockRestore()
    }
  })

  it('renders CJK bold labels ending with punctuation in preview and accepted body without literal stars', async () => {
    const { started, emit, body } = await setup({ bodyHtml: '<p>原文内容</p>' })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '自定义要求…' }))
    const prompt = await screen.findByRole('textbox', { name: '改写要求' })
    fireEvent.change(prompt, { target: { value: '分点优化' } })
    fireEvent.submit(prompt.closest('form')!)
    await waitFor(() => expect(started).toHaveLength(1))
    await emit(
      text('**1.** 整体 UI 较为混乱，需要优化。\n\n**2. 智能体：**知识库稳定性较差。\n\n请确认**[时间]**并点击**“提测”**按钮。'),
      { ...done(), seq: 3 },
      { ...completed, seq: 4 },
    )
    await waitFor(() => expect(cardRegion().querySelector('.mail-ai-preview')).not.toBeNull())
    const preview = cardRegion().querySelector('.mail-ai-preview')!
    expect(preview.textContent).not.toContain('**')
    expect([...preview.querySelectorAll('strong')].map((node) => node.textContent)).toEqual([
      '1.',
      '2. 智能体：',
      '[时间]',
      '“提测”',
    ])
    fireEvent.click(within(cardRegion()).getByRole('button', { name: /采用/ }))
    await waitFor(() => expect(body.textContent).toContain('知识库稳定性较差。'))
    expect(body.textContent).not.toContain('**')
    expect([...body.querySelectorAll('strong')].map((node) => node.textContent)).toEqual([
      '1.',
      '2. 智能体：',
      '[时间]',
      '“提测”',
    ])
  })

  it('round-trips existing CJK bold text through rangeMarkdown and answerHtml', async () => {
    const { Editor } = await import('@tiptap/core')
    const { mailEditorOptions } = await import('../mail-body-editor-schema')
    const { answerHtml, rangeMarkdown } = await import('./compose-ai')
    const editor = new Editor({ ...mailEditorOptions(), content: '<p><strong>2. 智能体：</strong>原内容</p>' })
    try {
      const markdown = rangeMarkdown(editor, { from: 0, to: editor.state.doc.content.size })
      expect(markdown).toBe('**2. 智能体：**原内容')
      expect(answerHtml(editor, '**2. 智能体：**新内容')).toBe('<p><strong>2. 智能体：</strong>新内容</p>')
    } finally {
      editor.destroy()
    }
  })

  it('keeps GFM Markdown tables intact through normalizeParagraphs, answerHtml, and rangeMarkdown', async () => {
    const { Editor } = await import('@tiptap/core')
    const { mailEditorOptions } = await import('../mail-body-editor-schema')
    const { answerHtml, answerText, normalizeParagraphs, rangeMarkdown } = await import('./compose-ai')
    const md = '本周进度如下：\n| 模块 | 进度 |\n| :--- | ---: |\n| 编辑器 | 完成 |\n| 测试 | 进行中 |\n以上。'
    expect(normalizeParagraphs(md)).toContain('| 模块 | 进度 |\n| :--- | ---: |\n| 编辑器 | 完成 |\n| 测试 | 进行中 |')
    const editor = new Editor({ ...mailEditorOptions(), content: '<p></p>' })
    try {
      const html = answerHtml(editor, md)
      expect(html).toContain('<table><tbody><tr><th><p>模块</p></th><th><p data-align="right">进度</p></th></tr>')
      expect(html).toContain('<td><p>编辑器</p></td><td><p data-align="right">完成</p></td>')
      expect(answerText(editor, md)).toContain('模块 进度\n编辑器 完成\n测试 进行中')

      editor.commands.setContent(html)
      const serialized = rangeMarkdown(editor, { from: 0, to: editor.state.doc.content.size })
      expect(serialized).toContain('| 模块 | 进度 |')
      expect(serialized).toContain('| --- | ---: |')
      expect(serialized).toContain('| 编辑器 | 完成 |')
    } finally {
      editor.destroy()
    }
  })

  it('offers opening AI settings quietly when writing help fails with a key or context error', async () => {
    const onOpenSettings = vi.fn()
    const { emit } = await setup({ bodyHtml: '<p>正文草稿</p>', onOpenSettings })
    fireEvent.click(screen.getByRole('button', { name: 'AI 写作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '校对' }))
    await waitFor(() => expect(cardRegion()).toBeInTheDocument())
    await emit(
      { runId: 'r1', seq: 2, kind: { type: 'failed', code: 'aiKeyRejected' } },
      { runId: 'r1', seq: 3, kind: { type: 'state', state: 'failed' } },
    )
    await waitFor(() => expect(within(cardRegion()).getByRole('alert')).toHaveTextContent('没能完成 · 密钥无效或没有权限'))
    fireEvent.click(within(cardRegion()).getByRole('button', { name: '打开 AI 设置' }))
    expect(onOpenSettings).toHaveBeenCalledTimes(1)
    expect(within(cardRegion()).queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })

  it('isolates an unexpected ComposeAi failure under FailureBoundary so composing keeps working', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    try {
      const client = testClient([exampleAccount()])
      client.composeAssistState.mockResolvedValue({ usable: true, consented: true, service: 'OpenAI' })
      client.onAssistantEvent.mockImplementation(() => {
        throw new Error('compose ai crash')
      })
      render(<MailBodyEditor client={client} draft={draft('<p>还能继续写信</p>')} />)
      const body = await screen.findByRole('textbox', { name: '正文' }, { timeout: 5000 })
      expect(body).toHaveTextContent('还能继续写信')
      expect(screen.getByRole('button', { name: '粗体' })).toBeEnabled()
      await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('assistant'))
    } finally {
      errorSpy.mockRestore()
    }
  })
})
