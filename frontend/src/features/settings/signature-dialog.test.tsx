import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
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
    const red = await screen.findByRole('button', { name: '红色' })
    // The swatch sits in a portaled popover, outside the editor, and still has to show its color.
    expect(matchedDeclarations(red).get('background')).toBe('var(--mail-red)')
    expect(matchedDeclarations(document.documentElement).get('--mail-red')).toBeTruthy()
    await userEvent.click(red)

    const colored = await waitFor(() => {
      const span = body.querySelector('span[data-color="red"]')
      expect(span).not.toBeNull()
      return span as Element
    })
    expect(colored).toHaveTextContent('Best Regards,')
    expect(matchedDeclarations(colored).get('color')).toBe('var(--mail-red)')
    expect(screen.getByRole('button', { name: '文字颜色' })).toHaveAttribute('aria-pressed', 'true')

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.saveSignature).toHaveBeenCalled())
    expect(client.saveSignature.mock.calls[0][0].bodyHtml).toBe('<p><span data-color="red">Best Regards,</span></p>')
  })
})
