import { beforeAll, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import type { Template } from '@/generated/accounts'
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
})
