import { act, fireEvent, render, screen, within, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import type { AttachmentSummary } from '@/generated/accounts'
import { MailxClientError, type AttachmentSaveOutcome } from '@/lib/mailx-client'
import { AttachmentList } from './attachment-list'
import { classifyAttachmentVisual, isPreviewableImageAttachment, middleTruncateFilename } from './attachment-format'
import { i18n } from '@/i18n'

const lightboxFault = vi.hoisted(() => ({ active: false }))

vi.mock('./image-lightbox', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./image-lightbox')>()
  return {
    ...actual,
    ImageLightbox: (props: Parameters<typeof actual.ImageLightbox>[0]) => {
      if (lightboxFault.active) throw new Error('synthetic lightbox failure')
      return <actual.ImageLightbox {...props} />
    },
  }
})

const report: AttachmentSummary = {
  id: 'mail-1:2', filename: '季度报告.pdf', mimeType: 'application/pdf', size: 1_258_291, isInline: false,
}
const notes: AttachmentSummary = { id: 'mail-1:3', filename: 'notes.txt', mimeType: 'text/plain', size: 42, isInline: false }

function setup(save?: (client: ReturnType<typeof testClient>) => void) {
  const client = testClient()
  save?.(client)
  render(<AttachmentList client={client} emailId="mail-1" attachments={[report, notes]} />)
  return client
}

afterEach(() => vi.useRealTimers())

describe('attachment list', () => {
  it('switches existing labels and failures without changing attachment data or saving again', async () => {
    const client = setup((mock) => mock.saveAttachment.mockRejectedValue(new MailxClientError({
      code: 'storageUnavailable', field: null, message: 'legacy message must not be shown',
    })))
    await userEvent.click(screen.getByRole('button', { name: '保存附件 notes.txt' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('无法读写本地数据')
    await act(async () => { await i18n.changeLanguage('en') })
    expect(screen.getByText('2 attachments')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Save attachment notes.txt' })).toBeEnabled()
    expect(screen.getByRole('alert')).toHaveTextContent('Cannot access local data')
    expect(screen.getByText('季度报告.pdf')).toBeInTheDocument()
    expect(screen.getByText('1.2 MB')).toBeInTheDocument()
    expect(screen.queryByText('legacy message must not be shown')).not.toBeInTheDocument()
    expect(client.saveAttachment).toHaveBeenCalledTimes(1)
  })

  it('archives exactly the selected files and keeps inline parts out of the ZIP action', async () => {
    const client = testClient()
    render(<AttachmentList client={client} emailId="mail-1" mode="compact" attachments={[report, notes, { ...notes, id: 'mail-1:4', isInline: true }]} />)
    expect(screen.queryByText('notes.txt')).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '打包下载' }))
    expect(client.saveAttachmentArchive).toHaveBeenLastCalledWith('mail-1', [report.id, notes.id])
    await userEvent.click(screen.getByRole('button', { name: '选择下载…' }))
    await userEvent.click(await screen.findByRole('checkbox', { name: 'notes.txt' }))
    const dialog = screen.getByRole('dialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '打包下载' }))
    expect(client.saveAttachmentArchive).toHaveBeenLastCalledWith('mail-1', [notes.id])
    await userEvent.click(screen.getByRole('button', { name: '查看全部' }))
    expect(await screen.findByRole('button', { name: '保存附件 notes.txt' })).toBeEnabled()
  })

  it('opens the hover list from its keyboard trigger', async () => {
    const client = testClient()
    render(<AttachmentList client={client} emailId="mail-1" mode="hover" attachments={[notes]} />)
    screen.getByRole('button', { name: '查看全部' }).focus()
    await userEvent.keyboard('{Enter}')
    expect(await screen.findByRole('button', { name: '保存附件 notes.txt' })).toBeEnabled()
  })

  it('lists name and size without the sender-claimed type', () => {
    setup()
    expect(screen.getByText('2 个附件')).toBeInTheDocument()
    expect(screen.getByText('季度报告.pdf')).toBeInTheDocument()
    expect(screen.getByText('1.2 MB')).toBeInTheDocument()
    expect(screen.queryByText('application/pdf')).not.toBeInTheDocument()
  })

  it('shows a localized placeholder for an attachment without a name', async () => {
    const client = testClient()
    render(<AttachmentList client={client} emailId="mail-1" attachments={[{ ...notes, filename: '' }]} />)
    expect(screen.getByText('未命名附件')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '保存附件 未命名附件' })).toBeEnabled()
    await act(async () => { await i18n.changeLanguage('en') })
    expect(screen.getByText('Unnamed attachment')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Save attachment Unnamed attachment' })).toBeEnabled()
  })

  it('asks the host to save exactly the attachment that was clicked, with no path', async () => {
    const client = setup()
    await userEvent.click(screen.getByRole('button', { name: '保存附件 notes.txt' }))
    expect(client.saveAttachment).toHaveBeenCalledTimes(1)
    expect(client.saveAttachment).toHaveBeenCalledWith('mail-1', 'mail-1:3')
    expect(await screen.findByRole('status')).toHaveTextContent('已保存')
  })

  it('opens a non-image attachment with the system default program from its label or button', async () => {
    const client = setup()
    await userEvent.click(screen.getByRole('button', { name: '打开附件 notes.txt' }))
    expect(client.openAttachment).toHaveBeenCalledTimes(1)
    expect(client.openAttachment).toHaveBeenCalledWith('mail-1', 'mail-1:3', { confirm: false })
    await userEvent.click(screen.getByText('notes.txt'))
    expect(client.openAttachment).toHaveBeenCalledTimes(2)
    expect(client.saveAttachment).not.toHaveBeenCalled()
  })

  it('asks before opening a file the default program could run', async () => {
    const client = setup((mock) => {
      mock.openAttachment
        .mockResolvedValueOnce({ status: 'confirmationRequired', fileName: 'notes.txt', mimeType: 'text/plain', risk: 'script' })
        .mockResolvedValueOnce({ status: 'opened', fileName: 'notes.txt' })
    })
    await userEvent.click(screen.getByRole('button', { name: '打开附件 notes.txt' }))
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('打开可执行附件？')
    expect(client.openAttachment).toHaveBeenCalledTimes(1)
    await userEvent.click(screen.getByRole('button', { name: '仍要打开' }))
    await waitFor(() => expect(client.openAttachment).toHaveBeenCalledTimes(2))
    expect(client.openAttachment).toHaveBeenLastCalledWith('mail-1', 'mail-1:3', { confirm: true })
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
  })

  it('opens nothing when the risk confirmation is cancelled', async () => {
    const client = setup((mock) => mock.openAttachment.mockResolvedValue({
      status: 'confirmationRequired', fileName: 'notes.txt', mimeType: 'text/plain', risk: 'binary',
    }))
    await userEvent.click(screen.getByRole('button', { name: '打开附件 notes.txt' }))
    await userEvent.click(await screen.findByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(client.openAttachment).toHaveBeenCalledTimes(1)
  })

  it('reports a failed open like a failed save', async () => {
    setup((mock) => mock.openAttachment.mockRejectedValue(new MailxClientError({
      code: 'storageUnavailable', field: null, message: 'legacy message must not be shown',
    })))
    await userEvent.click(screen.getByRole('button', { name: '打开附件 notes.txt' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('无法读写本地数据')
  })

  it('hides the open action when the host cannot open attachments', () => {
    const client = { ...testClient(), openAttachment: undefined }
    render(<AttachmentList client={client} emailId="mail-1" attachments={[notes]} />)
    expect(screen.queryByRole('button', { name: '打开附件 notes.txt' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '保存附件 notes.txt' })).toBeInTheDocument()
  })

  it('shows progress and ignores a second click while saving', async () => {
    let finish: (value: AttachmentSaveOutcome) => void = () => undefined
    const client = setup((c) => c.saveAttachment.mockReturnValue(new Promise((resolve) => { finish = resolve })))
    const button = screen.getByRole('button', { name: '保存附件 季度报告.pdf' })
    await userEvent.click(button)
    expect(await screen.findByRole('status', { name: '正在保存' })).toBeInTheDocument()
    expect(button).toBeDisabled()
    await userEvent.click(button)
    expect(client.saveAttachment).toHaveBeenCalledTimes(1)
    finish({ status: 'saved', revealToken: 'token-1', usedDefaultDirectory: false, fallbackFromMissingDirectory: false })
    await waitFor(() => expect(button).toBeEnabled())
  })

  it('does not claim the file was saved when the browser only started a download', async () => {
    setup((c) => c.saveAttachment.mockResolvedValue({ status: 'downloaded' }))
    await userEvent.click(screen.getByRole('button', { name: '保存附件 notes.txt' }))
    const status = await screen.findByRole('status')
    expect(status).toHaveTextContent('已开始下载')
    expect(status).not.toHaveTextContent('已保存')
    expect(screen.queryByRole('button', { name: '在文件夹中显示' })).not.toBeInTheDocument()
  })

  it('labels a browser ZIP download as started rather than saved', async () => {
    const client = setup((c) => c.saveAttachmentArchive.mockResolvedValue({ status: 'downloaded' }))
    await userEvent.click(screen.getByRole('button', { name: '打包下载' }))
    expect(await screen.findByRole('status')).toHaveTextContent('已开始下载')
    expect(client.saveAttachmentArchive).toHaveBeenCalledWith('mail-1', [report.id, notes.id])
  })

  it('closes the file chooser once a browser download starts', async () => {
    setup((c) => c.saveAttachmentArchive.mockResolvedValue({ status: 'downloaded' }))
    await userEvent.click(screen.getByRole('button', { name: '选择下载…' }))
    await userEvent.click(await screen.findByRole('checkbox', { name: 'notes.txt' }))
    await userEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '打包下载' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  })

  it('treats closing the dialog as neither success nor failure', async () => {
    setup((c) => c.saveAttachment.mockResolvedValue({ status: 'cancelled' }))
    await userEvent.click(screen.getByRole('button', { name: '保存附件 季度报告.pdf' }))
    await waitFor(() => expect(screen.getByRole('button', { name: '保存附件 季度报告.pdf' })).toBeEnabled())
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it('shows the fixed failure message and allows trying again', async () => {
    const client = setup((c) => c.saveAttachment.mockRejectedValueOnce(
      new MailxClientError({ code: 'storageUnavailable', message: '无法读写本地数据，请检查可用空间与访问权限。', field: null }),
    ))
    const button = screen.getByRole('button', { name: '保存附件 季度报告.pdf' })
    await userEvent.click(button)
    expect(await screen.findByRole('alert')).toHaveTextContent('无法读写本地数据')
    await userEvent.click(button)
    expect(client.saveAttachment).toHaveBeenCalledTimes(2)
    expect(await screen.findByRole('status')).toHaveTextContent('已保存')
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  it('never shows raw transport errors', async () => {
    setup((c) => c.saveAttachment.mockRejectedValue(new Error('C:\\Users\\secret\\path failed')))
    await userEvent.click(screen.getByRole('button', { name: '保存附件 季度报告.pdf' }))
    const alert = await screen.findByRole('alert')
    expect(alert).not.toHaveTextContent('secret')
    expect(alert).toHaveTextContent('通信中断')
  })

  it('clears the saved note after a ZIP download', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    setup()
    await userEvent.click(screen.getByRole('button', { name: '打包下载' }))
    expect(await screen.findByRole('status')).toHaveTextContent('已保存')
    await act(async () => { await vi.advanceTimersByTimeAsync(6500) })
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
  })

  it('offers save-as next to direct save and reveals saved files using the host token', async () => {
    const client = testClient()
    await client.pickDownloadDirectory()
    render(<AttachmentList client={client} emailId="mail-1" attachments={[report]} />)

    const saveAs = await screen.findByRole('button', { name: '另存附件 季度报告.pdf 到…' })
    await userEvent.click(screen.getByRole('button', { name: '保存附件 季度报告.pdf' }))
    expect(client.saveAttachment).toHaveBeenLastCalledWith('mail-1', report.id)
    const revealButton = await screen.findByRole('button', { name: '在文件夹中显示' })
    await userEvent.click(revealButton)
    expect(client.revealSavedAttachment).toHaveBeenCalledWith('reveal-file-1')

    await userEvent.click(saveAs)
    expect(client.saveAttachment).toHaveBeenLastCalledWith('mail-1', report.id, { prompt: true })
  })

  it('explains when saving fell back from a missing default download folder', async () => {
    setup((c) => c.saveAttachment.mockResolvedValue({
      status: 'saved',
      revealToken: 'fallback-token',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: true,
    }))
    await userEvent.click(screen.getByRole('button', { name: '保存附件 notes.txt' }))
    expect(await screen.findByRole('status')).toHaveTextContent('默认下载位置不可用，已保存到所选位置')
    expect(screen.getByRole('button', { name: '在文件夹中显示' })).toBeEnabled()
  })

  it('middle-truncates long filenames while preserving single and compound extensions', () => {
    expect(middleTruncateFilename('short.pdf')).toBe('short.pdf')
    const pdf = middleTruncateFilename('2026-annual-financial-audit-final-signed-report-v3.pdf', 28)
    expect(pdf.endsWith('.pdf')).toBe(true)
    expect(pdf).toContain('…')
    expect(pdf.length).toBeLessThanOrEqual(28)

    const archive = middleTruncateFilename('production-database-snapshot-2026-12-10-full.tar.gz', 30)
    expect(archive.endsWith('.tar.gz')).toBe(true)
    expect(archive).toContain('…')
    expect(archive.length).toBeLessThanOrEqual(30)
  })

  it('opens the in-app image lightbox for raster attachments and saves via host without executing external apps', async () => {
    const createUrl = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:mock-image-1')
    const revokeUrl = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => undefined)
    try {
      const photo: AttachmentSummary = {
        id: 'mail-1:img',
        filename: 'photo.png',
        mimeType: 'image/png',
        size: 4096,
        isInline: false,
      }
      const client = testClient()
      client.attachmentImagePreview.mockResolvedValue(new Uint8Array([0x89, 0x50, 0x4e, 0x47]).buffer)
      render(<AttachmentList client={client} emailId="mail-1" attachments={[photo, report]} />)

      await userEvent.click(screen.getByRole('button', { name: '预览附件 photo.png' }))
      const dialog = await screen.findByRole('dialog')
      await waitFor(() => expect(client.attachmentImagePreview).toHaveBeenCalledWith('mail-1', 'mail-1:img'))
      const img = await within(dialog).findByRole('img', { name: 'photo.png' })
      expect(img).toHaveAttribute('src', 'blob:mock-image-1')

      // Saving inside the lightbox delegates to saveAttachment, never opening external OS apps.
      await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
      expect(client.saveAttachment).toHaveBeenCalledWith('mail-1', 'mail-1:img')

      // If the WebView fails to decode the blob, the lightbox shows an explicit error notice.
      fireEvent.error(img)
      expect(await within(dialog).findByRole('alert')).toBeInTheDocument()
    } finally {
      createUrl.mockRestore()
      revokeUrl.mockRestore()
    }
  })

  it('keeps HEIC/HEIF attachments non-previewable while preserving their image icon', () => {
    const heic: AttachmentSummary = {
      id: 'mail-1:heic',
      filename: 'IMG_0001.HEIC',
      mimeType: 'image/heic',
      size: 4096,
      isInline: false,
    }
    expect(isPreviewableImageAttachment(heic)).toBe(false)
    expect(classifyAttachmentVisual(heic).kind).toBe('image')
  })

  it('keeps attachments readable and savable when ImageLightbox throws, and reports readingPane failure', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    lightboxFault.active = true
    try {
      const photo: AttachmentSummary = {
        id: 'mail-1:img',
        filename: 'photo.png',
        mimeType: 'image/png',
        size: 4096,
        isInline: false,
      }
      const client = testClient()
      render(<AttachmentList client={client} emailId="mail-1" attachments={[photo, report]} />)

      // Attachment list and save actions remain completely usable even though ImageLightbox threw.
      expect(screen.getByText('photo.png')).toBeInTheDocument()
      expect(screen.getByText('季度报告.pdf')).toBeInTheDocument()
      await userEvent.click(screen.getByRole('button', { name: '保存附件 photo.png' }))
      expect(client.saveAttachment).toHaveBeenCalledWith('mail-1', 'mail-1:img')
      await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane'))
    } finally {
      lightboxFault.active = false
      errorSpy.mockRestore()
    }
  })

  it('shows quiet inline download percentages during slow saves and image previews without flashing on cached saves', async () => {
    const listeners = new Set<(event: import('@/generated/accounts').BodyDownloadProgress) => void>()
    const emit = (event: import('@/generated/accounts').BodyDownloadProgress) => {
      for (const listener of listeners) listener(event)
    }

    let resolveSave: (value: AttachmentSaveOutcome) => void = () => undefined
    let resolveArchive: (value: AttachmentSaveOutcome) => void = () => undefined
    let resolvePreview: (value: ArrayBuffer) => void = () => undefined

    const photo: AttachmentSummary = {
      id: 'mail-1:img',
      filename: 'photo.png',
      mimeType: 'image/png',
      size: 4096,
      isInline: false,
    }
    const client = {
      ...testClient(),
      onBodyDownloadProgress: (listener: (event: import('@/generated/accounts').BodyDownloadProgress) => void) => {
        listeners.add(listener)
        return () => { listeners.delete(listener) }
      },
    }
    // 1. Cached / fast save shows no percentage text.
    render(<AttachmentList client={client} emailId="mail-1" attachments={[report, notes, photo]} />)
    await userEvent.click(screen.getByRole('button', { name: '保存附件 notes.txt' }))
    expect(await screen.findByRole('status')).toHaveTextContent('已保存')
    expect(screen.queryByText(/%/)).not.toBeInTheDocument()

    // 2. Single attachment download displays "<size> · 42%" and clears on completion.
    client.saveAttachment.mockReturnValueOnce(new Promise((resolve) => { resolveSave = resolve }))
    await userEvent.click(screen.getByRole('button', { name: '保存附件 季度报告.pdf' }))
    expect(screen.queryByText(/42%/)).not.toBeInTheDocument()
    act(() => {
      emit({ emailId: 'mail-1', downloadedBytes: 420_000, totalBytes: 1_000_000, done: false })
    })
    expect(screen.getByText('1.2 MB · 42%')).toBeInTheDocument()
    act(() => {
      emit({ emailId: 'mail-1', downloadedBytes: 1_000_000, totalBytes: 1_000_000, done: true })
    })
    resolveSave({ status: 'saved', revealToken: 't-1', usedDefaultDirectory: false, fallbackFromMissingDirectory: false })
    await waitFor(() => expect(screen.queryByText(/42%/)).not.toBeInTheDocument())

    // 3. ZIP archive save button displays "正在保存 65%" and clears when done.
    client.saveAttachmentArchive.mockReturnValueOnce(new Promise((resolve) => { resolveArchive = resolve }))
    await userEvent.click(screen.getByRole('button', { name: '打包下载' }))
    act(() => {
      emit({ emailId: 'mail-1', downloadedBytes: 650_000, totalBytes: 1_000_000, done: false })
    })
    expect(screen.getByRole('button', { name: '正在保存 65%' })).toBeDisabled()
    act(() => {
      emit({ emailId: 'mail-1', downloadedBytes: 1_000_000, totalBytes: 1_000_000, done: true })
    })
    resolveArchive({ status: 'saved', revealToken: 't-2', usedDefaultDirectory: false, fallbackFromMissingDirectory: false })
    await waitFor(() => expect(screen.getByRole('button', { name: '打包下载' })).toBeEnabled())

    // 4. ImageLightbox displays quiet "58%" below the loading spinner while fetching full body.
    const createUrl = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:mock-image-progress')
    const revokeUrl = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => undefined)
    try {
      client.attachmentImagePreview.mockReturnValueOnce(new Promise((resolve) => { resolvePreview = resolve }))
      await userEvent.click(screen.getByRole('button', { name: '预览附件 photo.png' }))
      const dialog = await screen.findByRole('dialog')
      act(() => {
        emit({ emailId: 'mail-1', downloadedBytes: 580_000, totalBytes: 1_000_000, done: false })
      })
      expect(within(dialog).getByText('58%')).toBeInTheDocument()
      act(() => {
        emit({ emailId: 'mail-1', downloadedBytes: 1_000_000, totalBytes: 1_000_000, done: true })
      })
      resolvePreview(new Uint8Array([0x89, 0x50, 0x4e, 0x47]).buffer)
      await within(dialog).findByRole('img', { name: 'photo.png' })
      expect(within(dialog).queryByText('58%')).not.toBeInTheDocument()
    } finally {
      createUrl.mockRestore()
      revokeUrl.mockRestore()
    }
  })
})
