import { act, fireEvent, render, screen, within, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import type { AttachmentSummary } from '@/generated/accounts'
import { MailxClientError, type AttachmentCopyOutcome, type AttachmentSaveOutcome, type MailxClient } from '@/lib/mailx-client'
import * as hostCapabilities from '@/lib/host/capabilities'
import { Toaster } from '@/components/ui/toast'
import { createQueryClient, mailKeys } from '@/lib/query-client'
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

  it.each([
    ['saving', (client: MailxClient, error: Error) => { client.saveAttachment = vi.fn().mockRejectedValue(error) }, '保存附件 notes.txt'],
    ['opening', (client: MailxClient, error: Error) => { client.openAttachment = vi.fn().mockRejectedValue(error) }, '打开附件 notes.txt'],
    ['zipping', (client: MailxClient, error: Error) => { client.saveAttachmentArchive = vi.fn().mockRejectedValue(error) }, '打包下载'],
  ] as const)('has the message read again when %s finds nothing, but not for other failures', async (_name, refuse, button) => {
    const client = testClient()
    const cache = createQueryClient()
    const read = [...mailKeys.email('mail-1'), 'identity']
    const other = [...mailKeys.email('mail-2'), 'identity']
    for (const key of [read, other, mailKeys.conversation('mail-1')]) cache.setQueryData(key, {})
    refuse(client, new MailxClientError({ code: 'storageUnavailable', field: null, message: '' }))
    render(<QueryClientProvider client={cache}><AttachmentList client={client} emailId="mail-1" attachments={[report, notes]} /></QueryClientProvider>)
    await userEvent.click(screen.getByRole('button', { name: button }))
    expect(await screen.findByRole('alert')).toHaveTextContent('无法读写本地数据')
    expect(cache.getQueryState(read)?.isInvalidated).toBe(false)

    refuse(client, new MailxClientError({ code: 'notFound', field: null, message: '' }))
    await userEvent.click(screen.getByRole('button', { name: button }))
    await waitFor(() => expect(cache.getQueryState(read)?.isInvalidated).toBe(true))
    expect(cache.getQueryState(mailKeys.conversation('mail-1'))?.isInvalidated).toBe(true)
    expect(cache.getQueryState(other)?.isInvalidated).toBe(false)
    // The message may still be there; then the error is what the user has to go on.
    expect(screen.getByRole('alert')).toHaveTextContent('内容不存在或已不可用。')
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

  it('opens non-image attachments directly and confirms risky or decrypted files before opening', async () => {
    const openAttachment = vi.fn()
      .mockResolvedValueOnce({ status: 'opened', fileName: '季度报告.pdf' })
      .mockResolvedValueOnce({
        status: 'confirmationRequired',
        fileName: 'setup.exe',
        mimeType: 'application/x-msdownload',
        risk: 'binary',
        decrypted: false,
      })
      .mockResolvedValueOnce({ status: 'opened', fileName: 'setup.exe' })
    const setup: AttachmentSummary = {
      id: 'mail-1:exe',
      filename: 'setup.exe',
      mimeType: 'application/x-msdownload',
      size: 2048,
      isInline: false,
    }
    const client = { ...testClient(), openAttachment }
    render(<AttachmentList client={client} emailId="mail-1" attachments={[report, setup]} />)

    await userEvent.click(screen.getByRole('button', { name: '打开附件 季度报告.pdf' }))
    await waitFor(() => expect(openAttachment).toHaveBeenCalledWith('mail-1', report.id, undefined))

    // Executable triggers risk confirmation dialog; cancelling does not call confirm.
    await userEvent.click(screen.getByRole('button', { name: '打开附件 setup.exe' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('确认打开此附件？')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '仍然打开' }))
    await waitFor(() => expect(openAttachment).toHaveBeenCalledWith('mail-1', 'mail-1:exe', { confirm: true }))
  })

  it('shows temporary plaintext warning before opening a decrypted OpenPGP attachment', async () => {
    const openOne = vi.fn()
      .mockResolvedValueOnce({
        status: 'confirmationRequired',
        fileName: 'secret.pdf',
        mimeType: 'application/pdf',
        risk: 'none',
        decrypted: true,
      })
      .mockResolvedValueOnce({ status: 'opened', fileName: 'secret.pdf' })
    const secret: AttachmentSummary = {
      id: '0',
      filename: 'secret.pdf',
      mimeType: 'application/pdf',
      size: 512,
      isInline: false,
    }
    const client = testClient()
    render(
      <AttachmentList
        client={client}
        emailId="mail-pgp"
        attachments={[secret]}
        saveOne={vi.fn()}
        openOne={openOne}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '打开附件 secret.pdf' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('确认打开解密附件？')).toBeInTheDocument()
    expect(within(dialog).getByText(/24 小时后自动清理/)).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '生成副本并打开' }))
    await waitFor(() => expect(openOne).toHaveBeenCalledWith(secret, { confirm: true }))
  })

  it('offers right-click actions for opening, saving, packing all, copying full filename, and hides copy when unnamed', async () => {
    const openAttachment = vi.fn()
      .mockResolvedValueOnce({ status: 'opened', fileName: report.filename })
      .mockResolvedValueOnce({
        status: 'confirmationRequired',
        fileName: 'setup.exe',
        mimeType: 'application/x-msdownload',
        risk: 'binary',
        decrypted: false,
      })
      .mockResolvedValueOnce({ status: 'opened', fileName: 'setup.exe' })
    const copyText = vi.fn().mockResolvedValue(undefined)
    const executable: AttachmentSummary = {
      id: 'mail-1:exe',
      filename: 'setup.exe',
      mimeType: 'application/x-msdownload',
      size: 2048,
      isInline: false,
    }
    const unnamed: AttachmentSummary = {
      id: 'mail-1:unnamed',
      filename: '',
      mimeType: 'application/octet-stream',
      size: 16,
      isInline: false,
    }
    const client = { ...testClient(), openAttachment, copyText }
    render(<AttachmentList client={client} emailId="mail-1" attachments={[report, executable, unnamed]} />)

    // Right-click a regular attachment -> Open, Save as..., Save all as ZIP, Copy file name.
    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    const menu = await screen.findByRole('menu', { name: '附件' })
    expect(within(menu).getByRole('menuitem', { name: '打开' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '保存到…' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '打包下载全部附件' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '复制文件名' })).toBeInTheDocument()
    await userEvent.click(within(menu).getByRole('menuitem', { name: '打开' }))
    await waitFor(() => expect(openAttachment).toHaveBeenCalledWith('mail-1', report.id, undefined))

    // Copy file name uses host copyText.
    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    await userEvent.click(within(await screen.findByRole('menu', { name: '附件' })).getByRole('menuitem', { name: '复制文件名' }))
    expect(copyText).toHaveBeenCalledWith('季度报告.pdf')

    // Save all as ZIP from the context menu packs all listed attachments.
    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    await userEvent.click(within(await screen.findByRole('menu', { name: '附件' })).getByRole('menuitem', { name: '打包下载全部附件' }))
    expect(client.saveAttachmentArchive).toHaveBeenCalledWith('mail-1', [report.id, executable.id, unnamed.id])

    // Risky executable opened via context menu still triggers AttachmentOpenDialog.
    fireEvent.contextMenu(screen.getByText('setup.exe'))
    await userEvent.click(within(await screen.findByRole('menu', { name: '附件' })).getByRole('menuitem', { name: '打开' }))
    const confirmDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirmDialog).getByRole('button', { name: '仍然打开' }))
    await waitFor(() => expect(openAttachment).toHaveBeenCalledWith('mail-1', executable.id, { confirm: true }))

    // Unnamed attachment omits "Copy file name".
    fireEvent.contextMenu(screen.getByText('未命名附件'))
    const unnamedMenu = await screen.findByRole('menu', { name: '附件' })
    expect(within(unnamedMenu).queryByRole('menuitem', { name: '复制文件名' })).not.toBeInTheDocument()
  })

  it('offers both Preview image and Open with default app when right-clicking a previewable image attachment', async () => {
    const openAttachment = vi.fn().mockResolvedValue({ status: 'opened', fileName: 'photo.png' })
    const photo: AttachmentSummary = {
      id: 'mail-1:img',
      filename: 'photo.png',
      mimeType: 'image/png',
      size: 4096,
      isInline: false,
    }
    const client = { ...testClient(), openAttachment }
    render(<AttachmentList client={client} emailId="mail-1" attachments={[photo]} />)

    // Inline chip buttons stay clean (no duplicate OS open button next to the eye icon).
    expect(screen.queryByRole('button', { name: '打开' })).not.toBeInTheDocument()

    fireEvent.contextMenu(screen.getByText('photo.png'))
    const menu = await screen.findByRole('menu', { name: '附件' })
    expect(within(menu).getByRole('menuitem', { name: '预览图片' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '用默认程序打开' })).toBeInTheDocument()
    // Single attachment: Save all as ZIP is omitted.
    expect(within(menu).queryByRole('menuitem', { name: '打包下载全部附件' })).not.toBeInTheDocument()
    await userEvent.click(within(menu).getByRole('menuitem', { name: '用默认程序打开' }))
    await waitFor(() => expect(openAttachment).toHaveBeenCalledWith('mail-1', photo.id, undefined))
  })

  it('shows default-folder save, Save as, and persistent Show in folder in the context menu, and omits Open when unavailable', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    const client = testClient()
    await client.pickDownloadDirectory()
    const webLikeClient = { ...client, openAttachment: undefined }
    render(<AttachmentList client={webLikeClient} emailId="mail-1" attachments={[report]} />)

    // Wait for directSave setting to load.
    await screen.findByRole('button', { name: '另存附件 季度报告.pdf 到…' })

    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    let menu = await screen.findByRole('menu', { name: '附件' })
    expect(within(menu).queryByRole('menuitem', { name: '打开' })).not.toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '保存到默认下载位置' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '另存到…' })).toBeInTheDocument()
    expect(within(menu).queryByRole('menuitem', { name: '在文件夹中显示' })).not.toBeInTheDocument()

    // Save to default directory -> stores revealToken.
    await userEvent.click(within(menu).getByRole('menuitem', { name: '保存到默认下载位置' }))
    expect(client.saveAttachment).toHaveBeenLastCalledWith('mail-1', report.id)
    expect(await screen.findByRole('status')).toHaveTextContent('已保存')

    // After the 6s inline status clears, Show in folder remains accessible in the context menu.
    await act(async () => { await vi.advanceTimersByTimeAsync(6500) })
    expect(screen.queryByRole('status')).not.toBeInTheDocument()

    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    menu = await screen.findByRole('menu', { name: '附件' })
    await userEvent.click(within(menu).getByRole('menuitem', { name: '在文件夹中显示' }))
    expect(client.revealSavedAttachment).toHaveBeenCalledWith('reveal-file-1')

    // Save as... prompts for location.
    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    menu = await screen.findByRole('menu', { name: '附件' })
    await userEvent.click(within(menu).getByRole('menuitem', { name: '另存到…' }))
    expect(client.saveAttachment).toHaveBeenLastCalledWith('mail-1', report.id, { prompt: true })
  })

  it('keeps the hover attachment popover open when moving the pointer onto its context menu', async () => {
    const openAttachment = vi.fn().mockResolvedValue({ status: 'opened', fileName: notes.filename })
    const client = { ...testClient(), openAttachment }
    render(<AttachmentList client={client} emailId="mail-1" mode="hover" attachments={[notes]} />)

    await userEvent.hover(screen.getByRole('button', { name: '查看全部' }))
    const popover = await screen.findByRole('dialog', { name: '1 个附件' })

    fireEvent.contextMenu(within(popover).getByText('notes.txt'))
    const menu = await screen.findByRole('menu', { name: '附件' })
    // Leaving the popover surface toward the portalled context menu must not unmount either.
    fireEvent.mouseLeave(popover)
    expect(popover).toBeInTheDocument()
    expect(screen.getByRole('menu', { name: '附件' })).toBeInTheDocument()

    await userEvent.click(within(menu).getByRole('menuitem', { name: '打开' }))
    await waitFor(() => expect(openAttachment).toHaveBeenCalledWith('mail-1', notes.id, undefined))
    expect(screen.getByRole('dialog', { name: '1 个附件' })).toBeInTheDocument()
  })

  it('scopes the context menu properly for decrypted OpenPGP attachments', async () => {
    const client = testClient()
    await client.pickDownloadDirectory()
    const saveOne = vi.fn().mockResolvedValue({
      status: 'saved',
      revealToken: 'pgp-reveal-1',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    })
    const openOne = vi.fn()
      .mockResolvedValueOnce({
        status: 'confirmationRequired',
        fileName: 'secret.png',
        mimeType: 'image/png',
        risk: 'none',
        decrypted: true,
      })
      .mockResolvedValueOnce({ status: 'opened', fileName: 'secret.png' })
    const secret: AttachmentSummary = {
      id: '0',
      filename: 'secret.png',
      mimeType: 'image/png',
      size: 512,
      isInline: false,
    }
    const extra: AttachmentSummary = {
      id: '1',
      filename: 'second.txt',
      mimeType: 'text/plain',
      size: 16,
      isInline: false,
    }
    render(
      <AttachmentList
        client={client}
        emailId="mail-pgp"
        attachments={[secret, extra]}
        saveOne={saveOne}
        openOne={openOne}
      />,
    )

    await screen.findByRole('button', { name: '另存附件 secret.png 到…' })
    fireEvent.contextMenu(screen.getByText('secret.png'))
    const menu = await screen.findByRole('menu', { name: '附件' })
    expect(within(menu).queryByRole('menuitem', { name: '预览图片' })).not.toBeInTheDocument()
    expect(within(menu).queryByRole('menuitem', { name: '打包下载全部附件' })).not.toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '打开' })).toBeInTheDocument()
    await userEvent.click(within(menu).getByRole('menuitem', { name: '另存到…' }))
    expect(saveOne).toHaveBeenCalledWith(secret, { prompt: true })

    fireEvent.contextMenu(screen.getByText('secret.png'))
    await userEvent.click(within(await screen.findByRole('menu', { name: '附件' })).getByRole('menuitem', { name: '打开' }))
    const confirmDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirmDialog).getByRole('button', { name: '生成副本并打开' }))
    await waitFor(() => expect(openOne).toHaveBeenCalledWith(secret, { confirm: true }))
  })

  it('copies an attachment from both the inline button and the context menu, and omits copy when unavailable', async () => {
    const copyAttachment = vi.fn().mockResolvedValue({ status: 'copied', fileName: report.filename } satisfies AttachmentCopyOutcome)
    const copyText = vi.fn().mockResolvedValue(undefined)
    const client = { ...testClient(), copyAttachment, copyText }
    const { unmount } = render(<AttachmentList client={client} emailId="mail-1" attachments={[report]} />)

    // Inline copy button triggers host file copy directly.
    await userEvent.click(screen.getByRole('button', { name: '复制附件 季度报告.pdf' }))
    await waitFor(() => expect(copyAttachment).toHaveBeenCalledWith('mail-1', report.id, undefined))

    // Context menu offers "复制附件" distinctly from "复制文件名".
    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    const menu = await screen.findByRole('menu', { name: '附件' })
    expect(within(menu).getByRole('menuitem', { name: '复制附件' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '复制文件名' })).toBeInTheDocument()
    await userEvent.click(within(menu).getByRole('menuitem', { name: '复制附件' }))
    await waitFor(() => expect(copyAttachment).toHaveBeenCalledTimes(2))

    unmount()

    // Capability gate hides copy even when client.copyAttachment is defined.
    const supportsSpy = vi.spyOn(hostCapabilities, 'supports').mockImplementation((cap) => cap !== 'osClipboardFiles')
    try {
      const { unmount: unmountBlocked } = render(<AttachmentList client={client} emailId="mail-1" attachments={[report]} />)
      expect(screen.queryByRole('button', { name: '复制附件 季度报告.pdf' })).not.toBeInTheDocument()
      fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
      const blockedMenu = await screen.findByRole('menu', { name: '附件' })
      expect(within(blockedMenu).queryByRole('menuitem', { name: '复制附件' })).not.toBeInTheDocument()
      expect(within(blockedMenu).getByRole('menuitem', { name: '复制文件名' })).toBeInTheDocument()
      unmountBlocked()
    } finally {
      supportsSpy.mockRestore()
    }

    // Web/server-like client without copyAttachment hides both the inline button and menu item.
    const webLikeClient = { ...testClient(), copyAttachment: undefined, copyText }
    render(<AttachmentList client={webLikeClient} emailId="mail-1" attachments={[report]} />)
    expect(screen.queryByRole('button', { name: '复制附件 季度报告.pdf' })).not.toBeInTheDocument()
    fireEvent.contextMenu(screen.getByText('季度报告.pdf'))
    const webMenu = await screen.findByRole('menu', { name: '附件' })
    expect(within(webMenu).queryByRole('menuitem', { name: '复制附件' })).not.toBeInTheDocument()
    expect(within(webMenu).getByRole('menuitem', { name: '复制文件名' })).toBeInTheDocument()
  })

  it('confirms decrypted OpenPGP copy, reports inline errors, prevents duplicate clicks, and toasts failures after unmount', async () => {
    let finishPending!: (outcome: AttachmentCopyOutcome) => void
    let rejectUnmounted!: (error: Error) => void
    const copyOne = vi.fn()
      .mockRejectedValueOnce(new Error('disk full'))
      .mockResolvedValueOnce({ status: 'confirmationRequired', fileName: 'secret.pdf', decrypted: true } satisfies AttachmentCopyOutcome)
      .mockResolvedValueOnce({ status: 'copied', fileName: 'secret.pdf' } satisfies AttachmentCopyOutcome)
      .mockImplementationOnce(() => new Promise<AttachmentCopyOutcome>((resolve) => { finishPending = resolve }))
      .mockImplementationOnce(() => new Promise<AttachmentCopyOutcome>((_resolve, reject) => { rejectUnmounted = reject }))
    const secret: AttachmentSummary = {
      id: '0',
      filename: 'secret.pdf',
      mimeType: 'application/pdf',
      size: 512,
      isInline: false,
    }
    const client = testClient()
    const { rerender } = render(
      <>
        <Toaster />
        <AttachmentList
          client={client}
          emailId="mail-pgp"
          attachments={[secret]}
          saveOne={vi.fn()}
          copyOne={copyOne}
        />
      </>,
    )

    // 1. Rejection while mounted shows inline alert.
    await userEvent.click(screen.getByRole('button', { name: '复制附件 secret.pdf' }))
    expect(await screen.findByRole('alert')).toBeInTheDocument()

    // 2. Decrypted attachment asks for plaintext copy confirmation before writing.
    fireEvent.contextMenu(screen.getByText('secret.pdf'))
    await userEvent.click(within(await screen.findByRole('menu', { name: '附件' })).getByRole('menuitem', { name: '复制附件' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('确认复制解密附件？')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '生成副本并复制' }))
    await waitFor(() => expect(copyOne).toHaveBeenNthCalledWith(3, secret, { confirm: true }))
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()

    // 3. Pending copy disables the button and prevents duplicate invocations.
    const copyBtn = screen.getByRole('button', { name: '复制附件 secret.pdf' })
    await userEvent.click(copyBtn)
    expect(copyBtn).toBeDisabled()
    fireEvent.click(copyBtn)
    expect(copyOne).toHaveBeenCalledTimes(4)
    await act(async () => { finishPending({ status: 'copied', fileName: 'secret.pdf' }) })
    await waitFor(() => expect(copyBtn).toBeEnabled())

    // 4. Unmounting mid-copy (e.g. closing a popover) still surfaces rejection as a toast.
    await userEvent.click(copyBtn)
    rerender(<Toaster />)
    await act(async () => { rejectUnmounted(new Error('network lost')) })
    expect(await screen.findByRole('alert')).toHaveTextContent('无法复制附件')
  })
})
