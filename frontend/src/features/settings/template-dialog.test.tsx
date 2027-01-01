import { beforeAll, describe, expect, it, vi } from 'vitest'
import type { Editor } from '@tiptap/core'
import userEvent from '@testing-library/user-event'
import { TooltipProvider } from '@/components/ui/tooltip'
import { act, render, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import type { Template } from '@/generated/accounts'
import { RichFragmentEditor } from './rich-fragment-editor'
import { TemplateDialog } from './template-dialog'

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
  Range.prototype.getBoundingClientRect = () => new DOMRect()
  document.elementFromPoint = () => null
})

const existing: Template = {
  id: '11111111-1111-4111-8111-111111111111', name: '周报', subject: '{{today}} 周报',
  to: [], cc: [], bcc: [],
  bodyHtml: '<p><span data-mailx-var="recipientName" data-fallback="各位">收件人姓名</span>您好</p>', bodyText: '各位您好',
  images: [], attachments: [{ id: 'a1', fileName: '旧附件.pdf', mediaType: 'application/pdf', size: 1024 }],
  variables: ['today', 'recipientName'], createdAt: 't', updatedAt: 't',
}

describe('template dialog', () => {
  it('shows stored variables in words and saves them as keys', async () => {
    const client = testClient([])
    render(<TemplateDialog client={client} editing={existing} onClose={() => undefined} />)
    const subject = screen.getByRole('textbox', { name: '主题' })
    expect(subject).toHaveValue('{今天日期} 周报')
    const body = screen.getByRole('textbox', { name: '正文' })
    expect(within(body).getByLabelText('变量：收件人姓名，拿不到时用“各位”')).toBeInTheDocument()

    // `{{` in the subject offers only what a subject can use.
    await userEvent.type(subject, ' {{{{')
    const menu = await screen.findByRole('menu', { name: '变量' })
    expect(within(menu).queryByRole('menuitem', { name: /收件人姓名/ })).not.toBeInTheDocument()
    await userEvent.click(within(menu).getByRole('menuitem', { name: /我的名字/ }))
    expect(subject).toHaveValue('{今天日期} 周报 {我的名字}')

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplate).toHaveBeenCalledWith(expect.objectContaining({
      subject: '{{today}} 周报 {{myName}}',
      keptAttachments: ['a1'],
      stagedAttachments: [],
    })))
    expect(client.saveTemplate.mock.calls[0][0].bodyHtml).toContain('data-mailx-var="recipientName"')
  })

  it('inserts variables from the toolbar and edits a chip\'s fallback', async () => {
    const client = testClient([])
    render(<TemplateDialog client={client} editing={null} onClose={() => undefined} />)
    await userEvent.type(screen.getByRole('textbox', { name: '名称' }), '致谢')
    await userEvent.click(screen.getByRole('button', { name: '插入变量' }))
    await userEvent.click(within(await screen.findByRole('menu', { name: '变量' })).getByRole('menuitem', { name: /原发件人/ }))
    const chip = await within(screen.getByRole('textbox', { name: '正文' })).findByLabelText('变量：原发件人')
    await userEvent.click(chip)
    const popover = await screen.findByRole('dialog', { name: '原发件人的默认文字' })
    await userEvent.type(within(popover).getByRole('textbox', { name: '拿不到时用' }), '您')
    await userEvent.click(within(popover).getByRole('button', { name: '应用' }))
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplate).toHaveBeenCalled())
    expect(client.saveTemplate.mock.calls[0][0].bodyHtml).toMatch(/data-mailx-var="originalSender"[^>]*data-fallback="您"|data-fallback="您"[^>]*data-mailx-var="originalSender"/)
  })

  it('adds and removes template attachments', async () => {
    const client = testClient([])
    client.addTemplateAttachments.mockResolvedValue([{ id: 'b2', fileName: '新附件.xlsx', mediaType: 'application/octet-stream', size: 2048, blobHash: 'h'.repeat(64) }])
    render(<TemplateDialog client={client} editing={existing} onClose={() => undefined} />)
    await userEvent.click(screen.getByRole('button', { name: '添加附件' }))
    const list = await screen.findByRole('list', { name: '模板附件' })
    expect(list).toHaveTextContent('旧附件.pdf')
    expect(list).toHaveTextContent('新附件.xlsx')
    await userEvent.click(within(list).getByRole('button', { name: /旧附件\.pdf/ }))
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplate).toHaveBeenCalledWith(expect.objectContaining({
      keptAttachments: [],
      stagedAttachments: [expect.objectContaining({ id: 'b2' })],
    })))
  })

  it('supports font family, font size and paragraph styles in the template editor', async () => {
    const client = testClient([])
    const simple: Template = { ...existing, bodyHtml: '<p>每周总结</p>', attachments: [], variables: [] }
    render(<TemplateDialog client={client} editing={simple} onClose={() => undefined} />)
    const body = await screen.findByRole('textbox', { name: '正文' })
    await userEvent.click(body)
    await userEvent.keyboard('{Control>}a{/Control}')

    await userEvent.click(screen.getByRole('button', { name: '段落样式：正文' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '标题 2' }))
    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '楷体' }))
    await userEvent.click(screen.getByRole('button', { name: '字号：默认' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '18px' }))

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveTemplate).toHaveBeenCalled())
    const savedHtml = client.saveTemplate.mock.calls[0][0].bodyHtml
    expect(savedHtml).toContain('<h2>')
    expect(savedHtml).toContain('data-font="kai"')
    expect(savedHtml).toContain('data-size="18"')
  })

  it('closes only the format menu on Escape without dismissing the template dialog', async () => {
    const client = testClient([])
    const onClose = vi.fn()
    render(<TemplateDialog client={client} editing={null} onClose={onClose} />)

    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    expect(screen.getByRole('menu', { name: '字体' })).toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    expect(screen.queryByRole('menu', { name: '字体' })).not.toBeInTheDocument()
    expect(onClose).not.toHaveBeenCalled()
  })

  it('omits Tab from template indent tooltips, preserves native Tab on paragraphs, and traps Tab on the first list item', async () => {
    const client = testClient([])
    const handleRef = { current: null as { html: () => string; stagedImages: () => unknown[] } | null }
    render(
      <TooltipProvider>
        <RichFragmentEditor
          client={client}
          initialHtml="<p>Hello</p>"
          savedImages={[]}
          loadImage={vi.fn()}
          ariaLabel="模板正文"
          onProblem={vi.fn()}
          handleRef={handleRef as never}
          variables
        />
      </TooltipProvider>,
    )
    const body = await screen.findByRole('textbox', { name: '模板正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    // Plain paragraph tooltip must not advertise Tab.
    const increase = screen.getByRole('button', { name: '增加缩进' })
    await userEvent.hover(increase)
    const increaseTip = await screen.findByText(/增加缩进/, { selector: '[data-slot=tooltip-content]' })
    expect(increaseTip.textContent).not.toContain('Tab')
    await userEvent.unhover(increase)

    // Indent once via Mod+] so Decrease indent is enabled, then verify its tooltip omits Tab too.
    act(() => {
      editor.commands.setTextSelection(2)
      editor.view.dom.dispatchEvent(new KeyboardEvent('keydown', { key: ']', ctrlKey: true, bubbles: true, cancelable: true }))
    })
    expect(editor.getHTML()).toBe('<p data-indent="1">Hello</p>')
    const decrease = screen.getByRole('button', { name: '减少缩进' })
    await userEvent.hover(decrease)
    const decreaseTip = await screen.findByText(/减少缩进/, { selector: '[data-slot=tooltip-content]' })
    expect(decreaseTip.textContent).not.toContain('Tab')
    await userEvent.unhover(decrease)

    // Ordinary paragraph keeps native Tab / Shift+Tab focus navigation.
    const tabEvent = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
    const shiftTabEvent = new KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true })
    act(() => {
      editor.view.dom.dispatchEvent(tabEvent)
      editor.view.dom.dispatchEvent(shiftTabEvent)
    })
    expect(tabEvent.defaultPrevented).toBe(false)
    expect(shiftTabEvent.defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<p data-indent="1">Hello</p>')

    // Inside a list, item 1 keeps focus inside the editor on Tab, and item 2 nests/lifts with Tab/Shift+Tab.
    act(() => {
      editor.commands.setContent('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
      editor.commands.setTextSelection(3)
    })
    const firstItemTab = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
    act(() => { editor.view.dom.dispatchEvent(firstItemTab) })
    expect(firstItemTab.defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li><li><p>two</p></li></ul>')

    act(() => editor.commands.setTextSelection(10))
    const sinkTab = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
    act(() => { editor.view.dom.dispatchEvent(sinkTab) })
    expect(sinkTab.defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul>')

    // List tooltip shows Tab.
    await userEvent.hover(screen.getByRole('button', { name: '增加缩进' }))
    expect(await screen.findByText(/Tab/, { selector: '[data-slot=tooltip-content]' })).toBeInTheDocument()

    const liftTab = new KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true })
    act(() => { editor.view.dom.dispatchEvent(liftTab) })
    expect(liftTab.defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
  })
})
