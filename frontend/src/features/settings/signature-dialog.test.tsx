import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import type { StagedSignatureImage } from '@/generated/accounts'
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
