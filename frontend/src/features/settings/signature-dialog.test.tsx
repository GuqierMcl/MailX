import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import type { Signature, StagedSignatureImage } from '@/generated/accounts'
import editorCss from '@/features/composer/mail-body-editor.css?raw'
import { SignatureDialog } from './signature-dialog'

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
  Range.prototype.getBoundingClientRect = () => new DOMRect()
  document.elementFromPoint = () => null
})

beforeEach(() => {
  URL.createObjectURL = vi.fn(() => 'blob:signature-preview') as unknown as typeof URL.createObjectURL
  URL.revokeObjectURL = vi.fn() as unknown as typeof URL.revokeObjectURL
})

const staged: StagedSignatureImage = {
  id: 'img-1',
  fileName: 'logo.png',
  mediaType: 'image/png',
  size: 4,
  contentId: 'logo@mailx.test',
  blobHash: 'a'.repeat(64),
}

describe('signature dialog images', () => {
  it('shows an inserted image and saves it referenced by its Content-ID', async () => {
    const client = testClient([])
    client.addSignatureImages.mockResolvedValue([staged])
    client.signatureImagePreview.mockResolvedValue(new ArrayBuffer(4))
    render(<SignatureDialog client={client} editing={null} onClose={() => undefined} />)

    await userEvent.type(screen.getByRole('textbox', { name: '名称' }), '工作签名')
    await userEvent.click(screen.getByRole('button', { name: '插入图片' }))

    await waitFor(() => expect(document.querySelector('.mail-inline-image img')).toHaveAttribute('src', 'blob:signature-preview'))
    expect(screen.queryByRole('img', { name: '图片已丢失' })).toBeNull()
    expect(client.signatureImagePreview).toHaveBeenCalledWith(null, 'img-1')

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const request = client.saveSignature.mock.calls[0][0]
    expect(request.bodyHtml).toContain('src="cid:logo@mailx.test"')
    expect(request.stagedImages).toEqual([staged])
    // A new signature starts in visual mode and says so on save.
    expect(request.editorMode).toBe('visual')
  })

  it('styles the inline image resize handle inside RichFragmentEditor and saves resized dimensions', async () => {
    const client = testClient([])
    client.signatureImagePreview.mockResolvedValue(new ArrayBuffer(4))
    const editing: Signature = {
      id: 'sig-img',
      name: '带图签名',
      bodyHtml: '<p><img src="cid:logo@mailx.test" alt="logo.png" width="120" height="60"></p>',
      bodyText: '[logo.png]',
      editorMode: 'visual',
      images: [{
        id: staged.id,
        fileName: staged.fileName,
        mediaType: staged.mediaType,
        size: staged.size,
        contentId: staged.contentId,
      }],
      isDefault: false,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    }
    render(<SignatureDialog client={client} editing={editing} onClose={() => undefined} />)

    await waitFor(() => expect(document.querySelector('.mail-inline-image img')).toHaveAttribute('src', 'blob:signature-preview'))
    const wrapper = document.querySelector('.mail-inline-image')!
    const handle = screen.getByRole('button', { name: '调整图片大小' })
    expect(wrapper.closest('.mail-body-editor')).toBeNull()
    expect(matchedDeclarations(wrapper).get('position')).toBe('relative')
    const handleStyle = matchedDeclarations(handle)
    expect(handleStyle.get('position')).toBe('absolute')
    expect(handleStyle.get('opacity')).toBe('0')

    fireEvent.keyDown(handle, { key: 'ArrowRight' })
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const request = client.saveSignature.mock.calls[0][0]
    expect(request.bodyHtml).toContain('width="130"')
    expect(request.bodyHtml).toContain('height="65"')
  })
})

/** The declarations of every rule in the editor stylesheet whose selector matches the element. */
function matchedDeclarations(element: Element) {
  const sheet = new CSSStyleSheet()
  sheet.replaceSync(editorCss)
  const style = new Map<string, string>()
  for (const rule of Array.from(sheet.cssRules)) {
    if (!(rule instanceof CSSStyleRule) || !element.matches(rule.selectorText)) continue
    for (const name of Array.from(rule.style)) style.set(name, rule.style.getPropertyValue(name).trim())
  }
  return style
}

describe('signature dialog text color', () => {
  const signature: Signature = {
    id: 'sig-1',
    name: '个人签名',
    bodyHtml: '<p>Best Regards,</p>',
    bodyText: 'Best Regards,',
    editorMode: 'visual',
    images: [],
    isDefault: false,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }

  it('shows the palette, colors the selected text and saves the color', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={signature} onClose={() => undefined} />)

    const body = await screen.findByRole('textbox', { name: '内容' })
    await userEvent.click(body)
    await userEvent.keyboard('{Control>}a{/Control}')
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    const red = await screen.findByRole('menuitemradio', { name: '红色' })
    const swatch = red.querySelector('[data-swatch-color="red"]')!
    expect(swatch).not.toBeNull()
    expect(matchedDeclarations(swatch).get('background')).toBe('var(--mail-red)')
    expect(matchedDeclarations(document.documentElement).get('--mail-red')).toBeTruthy()
    await userEvent.click(red)

    const colored = await waitFor(() => {
      const span = body.querySelector('span[data-color="red"]')
      expect(span).not.toBeNull()
      return span as Element
    })
    expect(colored).toHaveTextContent('Best Regards,')
    expect(matchedDeclarations(colored).get('color')).toBe('var(--mail-red)')
    expect(screen.getByRole('button', { name: '文字颜色' }).querySelector('[data-color="red"]')).not.toBeNull()

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    expect(client.saveSignature.mock.calls[0][0].bodyHtml).toBe('<p><span data-color="red">Best Regards,</span></p>')
  })

  it('supports font family and font size while keeping the compact signature preset', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={signature} onClose={() => undefined} />)

    expect(screen.queryByRole('button', { name: /^段落样式：/ })).toBeNull()
    expect(screen.queryByRole('button', { name: '高亮' })).toBeNull()

    const body = await screen.findByRole('textbox', { name: '内容' })
    await userEvent.click(body)
    await userEvent.keyboard('{Control>}a{/Control}')
    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: 'Georgia' }))
    await userEvent.click(screen.getByRole('button', { name: '字号：默认' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '12px' }))

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const savedHtml = client.saveSignature.mock.calls[0][0].bodyHtml
    expect(savedHtml).toContain('data-font="georgia"')
    expect(savedHtml).toContain('data-size="12"')
  })
})

describe('signature dialog dividers', () => {
  const signature: Signature = {
    id: 'sig-divider',
    name: '个人签名',
    bodyHtml: '<p>Best Regards,</p>',
    bodyText: 'Best Regards,',
    editorMode: 'visual',
    images: [],
    isDefault: false,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }

  it('inserts the short blue divider from the signature toolbar and saves it', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={signature} onClose={() => undefined} />)
    const body = await screen.findByRole('textbox', { name: '内容' })

    await userEvent.click(body)
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    await userEvent.click(await screen.findByRole('radio', { name: '短分隔线' }))
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(body.querySelector('hr')?.style.width).toBe('210px')

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const savedHtml = client.saveSignature.mock.calls.at(-1)?.[0].bodyHtml ?? ''
    expect(savedHtml).toContain('data-rule-color="#b5c4df"')
    expect(savedHtml).toContain('data-rule-width="210px"')
    expect(savedHtml).toContain('data-rule-height="1px"')
  })

  it('closes only the divider dialog on Escape while the colour input is focused', async () => {
    const client = testClient([])
    const onClose = vi.fn()
    render(<SignatureDialog client={client} editing={signature} onClose={onClose} />)
    const body = await screen.findByRole('textbox', { name: '内容' })

    await userEvent.click(body)
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    const input = await screen.findByLabelText('自定义颜色')
    input.focus()
    await userEvent.keyboard('{Escape}')
    expect(screen.queryByRole('dialog', { name: '分隔线' })).toBeNull()
    expect(screen.getByRole('textbox', { name: '内容' })).toBeInTheDocument()
    expect(onClose).not.toHaveBeenCalled()
  })
})

describe('signature dialog editor mode', () => {
  const sourceSignature: Signature = {
    id: 'sig-source',
    name: 'HTML 签名',
    bodyHtml: '<table border="1"><tbody><tr><td style="color:red">你好</td></tr></tbody></table>',
    bodyText: '你好',
    editorMode: 'source',
    images: [],
    isDefault: false,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }

  it('opens a source signature in source mode and does not mount the rich editor', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={sourceSignature} onClose={() => undefined} />)

    const source = await screen.findByRole('textbox', { name: 'HTML 源码' })
    expect(source).toHaveValue(sourceSignature.bodyHtml)
    expect(screen.getByText('可直接编写 HTML，支持表格、内联样式和已插入的图片。')).toBeInTheDocument()
    expect(screen.getByText('可视化只支持基础文字格式；表格、字体和颜色等样式请在 HTML 源码中编辑。')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '可视化' })).toHaveAttribute('aria-pressed', 'false')
    expect(screen.getByRole('button', { name: 'HTML 源码' })).toHaveAttribute('aria-pressed', 'true')
    // Tiptap must never parse and silently rewrite a source signature.
    expect(screen.queryByRole('button', { name: '插入图片' })).toBeNull()
    expect(document.querySelector('[contenteditable="true"]')).toBeNull()
  })

  it('saves a source signature with editorMode source', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={sourceSignature} onClose={() => undefined} />)

    const source = await screen.findByRole('textbox', { name: 'HTML 源码' })
    await userEvent.clear(source)
    await userEvent.type(source, '<p>New</p>')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const request = client.saveSignature.mock.calls[0][0]
    expect(request.editorMode).toBe('source')
    expect(request.bodyHtml).toBe('<p>New</p>')
    expect(request.stagedImages).toEqual([])
  })

  it('saves an opened source signature unchanged without asking anything', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={sourceSignature} onClose={() => undefined} />)

    await screen.findByRole('textbox', { name: 'HTML 源码' })
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const request = client.saveSignature.mock.calls[0][0]
    expect(request.bodyHtml).toBe(sourceSignature.bodyHtml)
    expect(request.editorMode).toBe('source')
    expect(screen.queryByText('这两种编辑方式支持的内容不同')).toBeNull()
  })

  it('asks before switching a source signature to visual editing, and keeps the source on cancel', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={sourceSignature} onClose={() => undefined} />)
    await screen.findByRole('textbox', { name: 'HTML 源码' })

    await userEvent.click(screen.getByRole('button', { name: '可视化' }))
    expect(await screen.findByText('这两种编辑方式支持的内容不同')).toBeInTheDocument()
    expect(screen.getByText('这份签名包含表格或自定义样式，可视化编辑无法保留。继续用 HTML 源码可以原样保留；转换为可视化编辑后，这些格式会被移除。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '继续用 HTML 源码' }))
    expect(screen.getByRole('textbox', { name: 'HTML 源码' })).toBeInTheDocument()
    expect(screen.queryByRole('textbox', { name: '内容' })).toBeNull()
    expect(document.querySelector('[contenteditable="true"]')).toBeNull()
  })

  it('switches a source signature to visual editing only after confirmation', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={sourceSignature} onClose={() => undefined} />)
    await screen.findByRole('textbox', { name: 'HTML 源码' })

    await userEvent.click(screen.getByRole('button', { name: '可视化' }))
    await userEvent.click(await screen.findByRole('button', { name: '转换为可视化编辑' }))

    expect(await screen.findByRole('textbox', { name: '内容' })).toBeInTheDocument()
    expect(screen.queryByRole('textbox', { name: 'HTML 源码' })).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    expect(client.saveSignature.mock.calls[0][0].editorMode).toBe('visual')
  })

  it('does not warn when a new signature goes back to visual editing', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={null} onClose={() => undefined} />)

    expect(await screen.findByRole('textbox', { name: '内容' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: 'HTML 源码' }))
    await screen.findByRole('textbox', { name: 'HTML 源码' })
    await userEvent.click(screen.getByRole('button', { name: '可视化' }))

    expect(await screen.findByRole('textbox', { name: '内容' })).toBeInTheDocument()
    expect(screen.queryByText('这两种编辑方式支持的内容不同')).toBeNull()
  })

  it('asks before discarding source typed into a new signature', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={null} onClose={() => undefined} />)

    expect(await screen.findByRole('textbox', { name: '内容' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: 'HTML 源码' }))
    const source = await screen.findByRole('textbox', { name: 'HTML 源码' })
    await userEvent.clear(source)
    await userEvent.type(source, '<table border="1"><tbody><tr><td>Hi</td></tr></tbody></table>')

    await userEvent.click(screen.getByRole('button', { name: '可视化' }))
    expect(await screen.findByText('这两种编辑方式支持的内容不同')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '继续用 HTML 源码' }))
    expect(screen.getByRole('textbox', { name: 'HTML 源码' })).toHaveValue('<table border="1"><tbody><tr><td>Hi</td></tr></tbody></table>')
    expect(screen.queryByRole('textbox', { name: '内容' })).toBeNull()
  })
})

describe('signature dialog mode changes keep staged images', () => {
  it('keeps a staged image when switching to source and back to visual', async () => {
    const client = testClient([])
    client.addSignatureImages.mockResolvedValue([staged])
    client.signatureImagePreview.mockResolvedValue(new ArrayBuffer(4))
    render(<SignatureDialog client={client} editing={null} onClose={() => undefined} />)

    await userEvent.type(screen.getByRole('textbox', { name: '名称' }), '往返签名')
    await userEvent.click(screen.getByRole('button', { name: '插入图片' }))
    await waitFor(() => expect(document.querySelector('.mail-inline-image img')).toHaveAttribute('src', 'blob:signature-preview'))

    await userEvent.click(screen.getByRole('button', { name: 'HTML 源码' }))
    const source = await screen.findByRole('textbox', { name: 'HTML 源码' })
    expect((source as HTMLTextAreaElement).value).toContain('cid:logo@mailx.test')
    await userEvent.click(screen.getByRole('button', { name: '可视化' }))
    await screen.findByRole('textbox', { name: '内容' })

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    const request = client.saveSignature.mock.calls[0][0]
    expect(request.bodyHtml).toContain('cid:logo@mailx.test')
    expect(request.stagedImages).toEqual([staged])
  })
})

describe('signature dialog clipboard boundary', () => {
  it('does not rebuild a pasted source signature block inside the rich editor', async () => {
    const client = testClient([])
    render(<SignatureDialog client={client} editing={null} onClose={() => undefined} />)
    const body = await screen.findByRole('textbox', { name: '内容' })

    const html = '<div data-mailx-signature="3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b" data-mailx-signature-mode="source"><table><tbody><tr><td>Table cell</td></tr></tbody></table></div>'
    const event = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'clipboardData', {
      value: { getData: (type: string) => (type === 'text/html' ? html : 'Table cell'), types: ['text/html', 'text/plain'] },
    })
    body.dispatchEvent(event)

    // The clipboard filter strips the signature attributes before the schema sees them, so no
    // read-only source block (whose innerHTML would be rebuilt verbatim) can be created by paste.
    await waitFor(() => expect(body.textContent).toContain('Table cell'))
    expect(body.querySelector('[data-mailx-signature-mode="source"]')).toBeNull()
    expect(document.querySelector('[contenteditable="false"]')).toBeNull()
  })
})
