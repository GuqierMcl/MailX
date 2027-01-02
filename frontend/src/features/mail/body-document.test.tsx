import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { useUpdateAppearance } from '@/features/settings/settings-queries'
import { toast } from '@/components/ui/toast'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { mockResync } from '@/test/resync'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import type { BodyLinkRequest } from '@/lib/mailx-client'
import { DEFAULT_APPEARANCE } from '@/lib/appearance'
import { setActiveWebBodyOrigin } from '@/features/web-auth/auth-api'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { isTauri } from '@tauri-apps/api/core'
import { BodyDocument, BodySession } from './body-document'
import { AUTOSIZE_TIMEOUT_MS, FALLBACK_AUTO_HEIGHT, MAX_AUTO_HEIGHT, createHeightGuard, resetLegacyWebviewNoticeForTests } from './body-height'
import { ImageDetailsSlot, summarizeImageFailures } from './image-status'
import { EmailView } from './email-view'
import type { EmailDetail, RemoteImageStatus } from '@/generated/accounts'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { DEFAULT_LAYOUT } from '@/features/shell/layout-defaults'

vi.mock('@tauri-apps/api/core', () => ({ isTauri: vi.fn(() => true), convertFileSrc: () => 'mailx-body://localhost/' }))
const url = 'https://example.com/a/long/path?destination=complete&x=1#fragment'
function setup() {
  const client = testClient()
  let serial = 0
  client.prepareBody.mockImplementation(async () => ({ documentToken: `token-${++serial}` }))
  const listeners = new Set<(event: BodyLinkRequest) => void>()
  client.onLinkRequest.mockImplementation((listener) => { listeners.add(listener); return () => { listeners.delete(listener) } })
  const emit = (documentToken: string, requestId = 'request-1', emailId = 'one') => act(() => {
    listeners.forEach((listener) => listener({ emailId, documentToken, requestId, index: 0, url }))
  })
  return { client, emit }
}
async function frame() {
  const frame = await screen.findByTitle('邮件 HTML 正文')
  fireEvent.load(frame)
  return frame
}
afterEach(() => {
  resetLegacyWebviewNoticeForTests()
  vi.restoreAllMocks()
})

describe('reader image failure severity', () => {
  const group = (index: number, failed = true): RemoteImageStatus => ({
    index, group: index, role: 'content', loading: false, error: failed ? 'connect' : null,
  })

  it.each([
    [2, 2, false], [3, 6, true], [3, 7, false],
  ] as const)('summarizes %i failed of %i completed image groups', (failed, total, severe) => {
    const statuses = Array.from({ length: total }, (_, index) => group(index, index < failed))
    expect(summarizeImageFailures(statuses)).toMatchObject({ failed, severe })
  })

  it('counts duplicate addresses once, excludes decorative images, and waits for in-flight groups', () => {
    const statuses: RemoteImageStatus[] = [
      group(0), { ...group(1), group: 0 }, group(2), { ...group(3), role: 'decorative' },
      { ...group(4), loading: true, error: null },
    ]
    expect(summarizeImageFailures(statuses)).toMatchObject({ failed: 3, severe: false })
    statuses.push({ ...group(5), group: 0, role: 'important' })
    expect(summarizeImageFailures(statuses)).toMatchObject({ failed: 3, severe: true })
    statuses.push({ ...group(6, false), group: 0 })
    expect(summarizeImageFailures(statuses)).toMatchObject({ failed: 2, severe: false })
  })

  it('treats all failed content images in a textless HTML email as severe even with 1-2 dimension-less images', () => {
    const oneFailed = [group(0, true)]
    const twoFailed = [group(0, true), group(1, true)]
    const oneOfTwoFailed = [group(0, true), group(1, false)]
    expect(summarizeImageFailures(oneFailed)).toMatchObject({ failed: 1, severe: false })
    expect(summarizeImageFailures(oneFailed, { sparseText: true })).toMatchObject({ failed: 1, severe: true })
    expect(summarizeImageFailures(twoFailed, { sparseText: true })).toMatchObject({ failed: 2, severe: true })
    expect(summarizeImageFailures(oneOfTwoFailed, { sparseText: true })).toMatchObject({ failed: 1, severe: false })
  })
})

describe('Web session rotation', () => {
  beforeEach(() => { vi.mocked(isTauri).mockReturnValue(false) })
  afterEach(() => { vi.mocked(isTauri).mockReturnValue(true) })

  function webSession(csrfToken: string, body: React.ReactNode) {
    return <WebInstanceSecurityContext.Provider value={{ csrfToken }}>{body}</WebInstanceSecurityContext.Provider>
  }

  async function loadWebBody() {
    const body = await screen.findByTitle('邮件 HTML 正文')
    // Let the host confirm delivery before closing or rotating the document.
    await act(async () => { fireEvent.load(body) })
    return body
  }

  it('rechecks the loaded grant for the same message and session, replacing only an expired frame', async () => {
    const { client, emit } = setup()
    const reconnect = mockResync(client)
    render(webSession('same', <BodyDocument client={client} emailId="one" />))
    const original = await loadWebBody()
    await act(async () => reconnect())
    expect(client.bodyDelivered).toHaveBeenCalledTimes(2)
    expect(screen.getByTitle('邮件 HTML 正文')).toBe(original)
    expect(client.prepareBody).toHaveBeenCalledOnce()
    client.bodyDelivered.mockRejectedValueOnce(new Error('grant missing'))
    await act(async () => reconnect())
    expect(await loadWebBody()).toHaveAttribute('src', expect.stringContaining('/one/token-2/'))
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-1')
    emit('token-1', 'stale')
    emit('token-2', 'current')
    expect(client.openLink).toHaveBeenCalledExactlyOnceWith({ emailId: 'one', index: 0, documentToken: 'token-2', requestId: 'current' })
  })

  it('ignores a stale delivery failure when the latest reconnect confirmed the token', async () => {
    const { client } = setup()
    const reconnect = mockResync(client)
    render(webSession('same', <BodyDocument client={client} emailId="one" />))
    const original = await loadWebBody()
    let finish!: (value: boolean) => void
    client.bodyDelivered.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    act(reconnect)
    await act(async () => reconnect())
    await act(async () => finish(false))
    expect(client.bodyDelivered).toHaveBeenCalledTimes(3)
    expect(screen.getByTitle('邮件 HTML 正文')).toBe(original)
    expect(client.prepareBody).toHaveBeenCalledOnce()
  })

  it('replaces the loaded document and accepts links only from the new grant when CSRF rotates', async () => {
    const { client, emit } = setup()
    const view = (csrf: string) => webSession(csrf, <BodyDocument client={client} emailId="one" />)
    const { rerender } = render(view('first'))
    const original = await loadWebBody()
    rerender(view('first'))
    expect(screen.getByTitle('邮件 HTML 正文')).toBe(original)
    rerender(view('second'))
    expect(original).not.toBeInTheDocument()
    expect(await frame()).toHaveAttribute('src', `${window.location.origin}/body/one/token-2/document`)
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-1')
    emit('token-1', 'old')
    emit('token-2', 'current')
    expect(client.openLink).toHaveBeenCalledExactlyOnceWith({ emailId: 'one', index: 0, documentToken: 'token-2', requestId: 'current' })
    expect(client.prepareBody).toHaveBeenCalledTimes(2)
  })

  it('discards a late translation grant while refreshing both mounted variants', async () => {
    const { client } = setup()
    let finish!: (value: { documentToken: string }) => void
    const pending = new Promise<{ documentToken: string }>((resolve) => { finish = resolve })
    client.prepareBody.mockImplementation(async (_id, _images, language) => language ? pending : { documentToken: 'original' })
    const reader = <BodyDocument client={client} emailId="one" translated={{ target: 'en', version: 1, showing: true, onFailed: vi.fn() }} />
    const { rerender } = render(webSession('first', reader))
    await loadWebBody()
    expect(client.prepareBody).toHaveBeenCalledWith('one', false, 'en')

    client.prepareBody.mockImplementation(async (_id, _images, language) => ({ documentToken: language ? 'new-translation' : 'new-original' }))
    rerender(webSession('second', reader))
    const translated = await screen.findByTitle('邮件 HTML 正文（译文）')
    await act(async () => { finish({ documentToken: 'late-translation' }) })
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'late-translation')
    expect(translated).toHaveAttribute('src', expect.stringContaining('/one/new-translation/'))
    expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', expect.stringContaining('/one/new-original/'))
  })

  it('reuses a recently closed document only within the issuing Web session', async () => {
    const { client } = setup()
    const view = (csrf: string, emailId: string) => webSession(csrf, <BodyDocument client={client} emailId={emailId} />)
    const { rerender } = render(view('first', 'one'))
    await loadWebBody()
    rerender(view('first', 'two'))
    await loadWebBody()
    rerender(view('first', 'one'))
    expect(await frame()).toHaveAttribute('src', expect.stringContaining('/one/token-1/'))
    rerender(view('second', 'two'))
    expect(await frame()).toHaveAttribute('src', expect.stringContaining('/two/token-3/'))
  })

  it.each(['draft', 'OpenPGP'])('prepares a fresh %s preview on rotation', async (kind) => {
    const { client } = setup()
    const draft = kind === 'draft'
    const prepare = draft ? client.prepareDraftBody : client.prepareOpenPgpBody
    prepare.mockResolvedValueOnce({ documentToken: 'before' }).mockResolvedValueOnce({ documentToken: 'after' })
    const preview = <BodySession client={client} emailId="one" dark={false} draftRevision={draft ? 7 : undefined} openpgp={!draft} onReload={vi.fn()} />
    const { rerender } = render(webSession('first', preview))
    await loadWebBody()
    rerender(webSession('second', preview))
    expect(await frame()).toHaveAttribute('src', expect.stringContaining('/one/after/'))
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'before')
    expect(prepare).toHaveBeenCalledTimes(2)
    if (draft) expect(client.prepareDraftBody).toHaveBeenLastCalledWith('one', 7)
  })
})

describe('isolated body, inline links and image policy', () => {
  it('silently retries a transient prepareBody failure once without showing an error notice', async () => {
    const { client } = setup()
    client.prepareBody.mockRejectedValueOnce(new Error('notFound'))
    render(<BodyDocument client={client} emailId="one" />)
    await frame()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(client.prepareBody).toHaveBeenCalledTimes(2)
    expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-1')
  })

  it('cancels a scheduled prepareBody auto-retry when unmounted before the delay elapses', async () => {
    const { client } = setup()
    client.prepareBody.mockRejectedValueOnce(new Error('notFound'))
    const { unmount } = render(<BodyDocument client={client} emailId="one" />)
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(1))
    unmount()
    await new Promise((resolve) => setTimeout(resolve, 180))
    expect(client.prepareBody).toHaveBeenCalledTimes(1)
  })

  it('reports translated prepareBody failure immediately without waiting for auto-retry', async () => {
    const { client } = setup()
    const onFailed = vi.fn()
    client.prepareBody.mockImplementation(async (_id, _images, language) => {
      if (language) throw new Error('translation missing')
      return { documentToken: 'original-token' }
    })
    render(<BodyDocument client={client} emailId="one" translated={{ target: 'zh-Hans', version: 1, showing: true, onFailed }} />)
    await waitFor(() => expect(onFailed).toHaveBeenCalledTimes(1))
    await new Promise((resolve) => setTimeout(resolve, 180))
    expect(client.prepareBody.mock.calls.filter(([, , language]) => language === 'zh-Hans')).toHaveLength(1)
  })

  it('lets the reader retry a failed document after automatic retry is exhausted and replaces the notice with its body', async () => {
    const { client } = setup()
    client.prepareBody
      .mockRejectedValueOnce(new Error('prepare failed'))
      .mockRejectedValueOnce(new Error('prepare failed again'))
    render(<BodyDocument client={client} emailId="one" />)
    expect(await screen.findByRole('alert')).toHaveTextContent('暂时无法显示邮件正文。')
    expect(client.prepareBody).toHaveBeenCalledTimes(2)
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    await frame()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(client.prepareBody).toHaveBeenCalledTimes(3)
  })

  it('replaces a frame that never received its document, retrying once before showing a notice', async () => {
    const { client } = setup()
    client.bodyDelivered.mockResolvedValue(false)
    render(<BodyDocument client={client} emailId="one" />)
    await frame()
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(2))
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-1')
    await waitFor(() => expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-2'))
    await frame()
    expect(await screen.findByRole('alert')).toHaveTextContent('正文没有加载出来')
    expect(screen.queryByTitle('邮件 HTML 正文')).not.toBeInTheDocument()
    client.bodyDelivered.mockResolvedValue(true)
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    await frame()
    expect(client.prepareBody).toHaveBeenCalledTimes(3)
    expect(client.bodyDelivered).toHaveBeenLastCalledWith('one', 'token-3')
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument())
  })

  it('keeps the document readable after a link fails and clears the notice when a link opens', async () => {
    const { client, emit } = setup()
    let resolveFirst!: (outcome: { mailto: string | null }) => void
    client.openLink.mockReturnValueOnce(new Promise<{ mailto: string | null }>((resolve) => { resolveFirst = resolve }))
    client.openLink.mockRejectedValueOnce(new Error('open failed'))
    render(<BodyDocument client={client} emailId="one" />)
    const body = await frame()
    emit('token-1', 'slow-request')
    emit('token-1')
    expect(await screen.findByRole('alert')).toHaveTextContent('无法打开此链接。')
    await act(async () => resolveFirst({ mailto: null }))
    expect(screen.getByRole('alert')).toHaveTextContent('无法打开此链接。')
    expect(screen.getByTitle('邮件 HTML 正文')).toBe(body)
    emit('token-1', 'next-request')
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument())
    expect(client.prepareBody).toHaveBeenCalledTimes(1)
  })

  it('keeps a decorative failure quiet and allows inspection and retry with the existing grant', async () => {
    const { client } = setup()
    const pixel = { index: 0, group: 0, role: 'decorative', loading: false } as const
    client.imageStatus.mockResolvedValue([{ ...pixel, error: 'proxyPolicyRequired' }])
    render(<ImageDetailsSlot.Provider value={document.body}><BodyDocument client={client} emailId="one" hasRemoteImages /></ImageDetailsSlot.Provider>)
    await frame()
    expect(client.imageStatus).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '加载图片' }))
    await frame()
    await userEvent.click(await screen.findByRole('button', { name: '图片加载状态' }))
    const details = await screen.findByRole('dialog', { name: '图片加载状态' })
    expect(details).toHaveTextContent('1 张图片未能加载')
    expect(details).toHaveTextContent('账号代理设置')
    expect(screen.queryByText('部分邮件图片未能显示。')).not.toBeInTheDocument()
    client.imageStatus.mockResolvedValue([{ ...pixel, error: null }])
    await userEvent.click(screen.getByRole('button', { name: '重试图片' }))
    await waitFor(() => expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=retry-document'))
    await frame()
    expect(client.prepareBody).toHaveBeenLastCalledWith('one', true)
    expect(client.retryImages).toHaveBeenCalledExactlyOnceWith('one', 'token-2')
    expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=retry-document')
    expect(client.updateSettings).not.toHaveBeenCalled()
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
    await waitFor(() => expect(screen.queryByLabelText('图片加载状态')).not.toBeInTheDocument())
  })

  it('ignores diagnostics completing after a different message was selected', async () => {
    const { client } = setup()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({ ...initial, settings: { ...initial.settings, security: { remoteImages: 'automatic', senderAvatars: false } } })
    let finish!: (value: RemoteImageStatus[]) => void
    client.imageStatus.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const { rerender } = render(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    await waitFor(() => expect(client.imageStatus).toHaveBeenCalled())
    rerender(<BodyDocument client={client} emailId="two" />)
    await frame()
    await act(async () => { finish([{ index: 0, group: 0, role: 'important', loading: false, error: 'tls' }]) })
    expect(screen.queryByText('部分邮件图片未能显示。')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('图片加载状态')).not.toBeInTheDocument()
  })

  it('announces confirmed failures at the observation deadline without retrying pending resources', async () => {
    const { client } = setup()
    client.imageStatus.mockResolvedValue([
      { index: 0, group: 0, role: 'important', loading: false, error: 'tls' },
      { index: 1, group: 1, role: 'content', loading: true, error: null },
    ])
    render(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    await frame()
    await userEvent.click(screen.getByRole('button', { name: '加载图片' }))
    await screen.findByTitle('邮件 HTML 正文')
    vi.useFakeTimers()
    try {
      fireEvent.load(screen.getByTitle('邮件 HTML 正文'))
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000) })
      expect(screen.queryByText('部分邮件图片未能显示。')).not.toBeInTheDocument()
      await act(async () => { await vi.advanceTimersByTimeAsync(5_000) })
      expect(screen.getByRole('status')).toHaveTextContent('部分邮件图片未能显示。')
      expect(screen.getByRole('button', { name: '重试图片' })).toBeDisabled()
      fireEvent.click(screen.getByRole('button', { name: '关闭图片加载提示' }))
      expect(screen.queryByText('部分邮件图片未能显示。')).not.toBeInTheDocument()
    } finally {
      vi.useRealTimers()
    }
  })

  it('inspects and retries only the visible document, and quiets a banner after partial recovery', async () => {
    const { client } = setup()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({ ...initial, settings: { ...initial.settings, security: { remoteImages: 'automatic', senderAvatars: false } } })
    client.prepareBody.mockImplementation(async (_id, _allowImages, language) => ({ documentToken: language ? 'translated' : 'original' }))
    const small: RemoteImageStatus = { index: 1, group: 1, role: 'decorative', error: 'unsupportedType', loading: false }
    const cover: RemoteImageStatus = { index: 0, group: 0, role: 'important', error: 'tls', loading: false }
    client.imageStatus.mockImplementation(async (_id, token) => token === 'original' ? [small] :
      [{ ...cover, error: token === 'retry-document' ? null : cover.error }, small])
    const documentView = (showing: boolean) => <ImageDetailsSlot.Provider value={document.body}>
      <BodyDocument client={client} emailId="one" hasRemoteImages translated={{ target: 'en', version: 1, showing, onFailed: vi.fn() }} />
    </ImageDetailsSlot.Provider>
    const view = render(documentView(false))
    await frame()
    await screen.findByRole('button', { name: '图片加载状态' })
    expect(screen.queryByText('部分邮件图片未能显示。')).not.toBeInTheDocument()
    view.rerender(documentView(true))
    fireEvent.load(await screen.findByTitle('邮件 HTML 正文（译文）'))
    await screen.findByText('部分邮件图片未能显示。')
    expect(screen.getAllByRole('button', { name: '图片加载状态' })).toHaveLength(1)
    await userEvent.click(screen.getByRole('button', { name: '重试图片' }))
    expect(client.retryImages).toHaveBeenCalledExactlyOnceWith('one', 'translated')
    await waitFor(() => expect(screen.getByTitle('邮件 HTML 正文（译文）')).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=retry-document'))
    fireEvent.load(screen.getByTitle('邮件 HTML 正文（译文）'))
    await userEvent.click(await screen.findByRole('button', { name: '图片加载状态' }))
    expect(await screen.findByRole('dialog', { name: '图片加载状态' })).toHaveTextContent('1 张图片未能加载')
    expect(screen.queryByText('部分邮件图片未能显示。')).not.toBeInTheDocument()
    expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=original')
  })

  it('releases a retry token that arrives after the reader closed', async () => {
    const { client } = setup()
    client.imageStatus.mockResolvedValue([{ index: 0, group: 0, role: 'important', loading: false, error: 'connect' }])
    let finish!: (value: { documentToken: string }) => void
    client.retryImages.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const { unmount } = render(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    await frame()
    await userEvent.click(screen.getByRole('button', { name: '加载图片' }))
    await frame()
    await userEvent.click(await screen.findByRole('button', { name: '重试图片' }))
    unmount()
    await act(async () => { finish({ documentToken: 'late-retry' }) })
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'late-retry')
    expect(screen.queryByTitle('邮件 HTML 正文')).not.toBeInTheDocument()
  })

  it('requests the dark document only when the app is dark and mail follows it', async () => {
    const { client } = setup()
    document.documentElement.classList.add('dark')
    try {
      render(<BodyDocument client={client} emailId="one" />)
      expect(await frame()).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-1&scheme=dark')
      vi.mocked(client.getSettings).mockResolvedValue({
        settings: { profiles: { profiles: [], activeProfileId: null, shortcutSlots: [] }, general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true }, network: { route: { kind: 'system' } }, mail: DEFAULT_MAIL_SETTINGS, appearance: { ...DEFAULT_APPEARANCE, mailTheme: 'light' }, security: { remoteImages: 'ask', senderAvatars: false }, layout: DEFAULT_LAYOUT, notifications: DEFAULT_NOTIFICATIONS, badge: DEFAULT_BADGE, now: DEFAULT_NOW, compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window' }, mcp: { enabled: false, allowTrash: false, readHtml: false, maxConnections: 32, excludedAccounts: [] }, assistant: { enabled: true, model: null, consented: null, excludedAccounts: [], organize: 'direct' as const, aiDrafts: 'direct' as const, send: 'confirm' as const, instructions: '', saveHistory: true, readHtml: false, summary: { auto: false, senders: [], style: 'brief' as const, language: { mode: 'interface' as const }, collapsed: false }, actionItems: { autoExtract: false, promptDismissed: false } }, translation: { provider: null, microsoftRegion: '', route: { kind: 'direct' }, targetLanguage: 'auto', suggest: true, neverSuggest: [], alwaysTranslate: [], includeQuotes: false, comparisonLayout: 'inline', comparisonStyle: 'quote', consentedProvider: null, consentedAi: null } },
        effectiveLocale: 'zh-CN', revision: 0, stored: true, recovered: false,
      })
    } finally {
      document.documentElement.classList.remove('dark')
    }
  })

  it('keeps an opaque sandbox and opens a current inline link once without a list or dialog', async () => {
    const { client, emit } = setup()
    render(<BodyDocument client={client} emailId="one" />)
    const iframe = await frame()
    expect(iframe).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-1')
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts')
    expect(iframe).toHaveAttribute('referrerpolicy', 'no-referrer')
    expect(iframe).not.toHaveAttribute('srcdoc')
    emit('token-1')
    emit('token-1')
    expect(client.openLink).toHaveBeenCalledTimes(1)
    expect(client.openLink).toHaveBeenCalledWith({ emailId: 'one', index: 0, documentToken: 'token-1', requestId: 'request-1' })
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    expect(screen.queryByRole('region', { name: '正文链接' })).not.toBeInTheDocument()
    expect(client.bodyLinks).not.toHaveBeenCalled()
  })

  it('loads the Web body on its isolated origin with scripts disabled', async () => {
    vi.mocked(isTauri).mockReturnValue(false)
    setActiveWebBodyOrigin('https://body.example.test')
    try {
      const { client } = setup()
      render(<BodyDocument client={client} emailId="one" />)
      const iframe = await frame()
      expect(iframe).toHaveAttribute('src', 'https://body.example.test/body/one/token-1/document')
      expect(iframe).toHaveAttribute('sandbox', 'allow-same-origin')
      expect(iframe).toHaveAttribute('referrerpolicy', 'no-referrer')
    } finally {
      setActiveWebBodyOrigin(null)
      vi.mocked(isTauri).mockReturnValue(true)
    }
  })

  it('uses an opaque sandbox on single-port Web when no separate bodyOrigin is configured', async () => {
    vi.mocked(isTauri).mockReturnValue(false)
    setActiveWebBodyOrigin(null)
    try {
      const { client } = setup()
      render(<BodyDocument client={client} emailId="one" />)
      const iframe = await frame()
      expect(iframe).toHaveAttribute('src', `${window.location.origin}/body/one/token-1/document`)
      expect(iframe).toHaveAttribute('sandbox', '')
      expect(iframe).toHaveAttribute('referrerpolicy', 'no-referrer')
    } finally {
      vi.mocked(isTauri).mockReturnValue(true)
    }
  })

  it('rejects events before loading, from previous selections, hidden views and reloaded documents', async () => {
    const { client, emit } = setup()
    const { rerender, unmount } = render(<BodyDocument client={client} emailId="one" />)
    await screen.findByTitle('邮件 HTML 正文')
    emit('token-1', 'before-load')
    expect(client.openLink).not.toHaveBeenCalled()
    await frame()
    rerender(<BodyDocument client={client} emailId="two" />)
    await frame()
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-1')
    rerender(<BodyDocument client={client} emailId="one" />)
    await frame()
    expect(client.releaseBody).toHaveBeenCalledWith('two', 'token-2')
    emit('token-1', 'late')
    expect(client.openLink).not.toHaveBeenCalled()
    emit('token-3', 'current')
    expect(client.openLink).toHaveBeenCalledTimes(1)
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    fireEvent(document, new Event('visibilitychange'))
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-3')
    emit('token-3', 'hidden')
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible')
    fireEvent(document, new Event('visibilitychange'))
    await frame()
    emit('token-3', 'hidden-late')
    fireEvent.load(screen.getByTitle('邮件 HTML 正文'))
    await frame()
    emit('token-4', 'reload-late')
    expect(client.openLink).toHaveBeenCalledTimes(1)
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-4')
    unmount()
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-5')
  })

  it('reuses the document shown last when coming back soon, so it is not prepared again', async () => {
    const { client } = setup()
    const { rerender } = render(<BodyDocument client={client} emailId="one" />)
    await frame()
    await waitFor(() => expect(client.bodyDelivered).toHaveBeenCalledWith('one', 'token-1'))
    rerender(<BodyDocument client={client} emailId="two" />)
    await frame()
    rerender(<BodyDocument client={client} emailId="one" />)
    expect(await screen.findByTitle('邮件 HTML 正文')).toHaveAttribute('src', expect.stringContaining('token=token-1'))
    expect(client.prepareBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(1)
    expect(client.releaseBody).not.toHaveBeenCalledWith('one', 'token-1')
  })

  it('prepares afresh when a reused document fails to load, and never reuses an unconfirmed one', async () => {
    const { client } = setup()
    const { rerender } = render(<BodyDocument client={client} emailId="one" />)
    await frame()
    await waitFor(() => expect(client.bodyDelivered).toHaveBeenCalledWith('one', 'token-1'))
    rerender(<BodyDocument client={client} emailId="two" />)
    await frame()
    // The reused document is no longer served (for example, its body changed).
    client.bodyDelivered.mockResolvedValue(false)
    rerender(<BodyDocument client={client} emailId="one" />)
    await frame()
    await waitFor(() => expect(client.prepareBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(2))
    await waitFor(() => expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-1'))
    // A document never confirmed as shown is released when its reader closes.
    await frame()
    rerender(<BodyDocument client={client} emailId="two" />)
    await waitFor(() => expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-3'))
  })

  it('never reuses a document across an explicit reload of the body', async () => {
    const { client } = setup()
    const { rerender } = render(<BodyDocument client={client} emailId="one" />)
    await frame()
    await waitFor(() => expect(client.bodyDelivered).toHaveBeenCalledWith('one', 'token-1'))
    rerender(<BodyDocument client={client} emailId="one" reloadVersion={1} />)
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(2))
    expect(await screen.findByTitle('邮件 HTML 正文')).toHaveAttribute('src', expect.stringContaining('token=token-2'))
  })

  it('releases a preparation that finishes after its reader has closed', async () => {
    const { client } = setup()
    let finish!: (value: { documentToken: string }) => void
    client.prepareBody.mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const { unmount } = render(<BodyDocument client={client} emailId="one" />)
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(1))
    unmount()
    expect(client.releaseBody).not.toHaveBeenCalled()
    await act(async () => { finish({ documentToken: 'late-token' }) })
    expect(client.releaseBody).toHaveBeenCalledExactlyOnceWith('one', 'late-token')
    expect(screen.queryByTitle('邮件 HTML 正文')).not.toBeInTheDocument()
  })

  it('asks only for remote images and scopes a one-time load to this opening', async () => {
    const { client } = setup()
    const { rerender } = render(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    await frame()
    expect(client.prepareBody).toHaveBeenLastCalledWith('one', false)
    await userEvent.click(screen.getByRole('button', { name: '加载图片' }))
    await frame()
    expect(client.prepareBody).toHaveBeenLastCalledWith('one', true)
    expect(client.updateSettings).not.toHaveBeenCalled()
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
    rerender(<BodyDocument client={client} emailId="two" />)
    await frame()
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
    rerender(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    await frame()
    // Coming back soon reuses the document prepared without images: the
    // one-time grant belongs to the earlier opening and is not reused.
    expect(client.prepareBody.mock.calls.filter(([id, images]) => id === 'one' && !images)).toHaveLength(1)
    expect(screen.getByTitle('邮件 HTML 正文')).toHaveAttribute('src', expect.stringContaining('token=token-1'))
    expect(screen.getByLabelText('远程图片提示')).toBeInTheDocument()
  })

  it('loads once on primary click without saving settings, and reopening asks again', async () => {
    const { client } = setup()
    const { rerender } = render(<BodyDocument client={client} emailId="one" senderAddress="alice@example.com" hasRemoteImages />)
    await frame()
    expect(screen.queryByRole('checkbox', { name: '不再提示' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '关闭远程图片提示' }))
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
    expect(client.prepareBody).toHaveBeenCalledTimes(1)
    rerender(<BodyDocument client={client} emailId="two" senderAddress="bob@example.com" />)
    await frame()
    rerender(<BodyDocument client={client} emailId="one" senderAddress="alice@example.com" hasRemoteImages />)
    await frame()
    expect(await screen.findByLabelText('远程图片提示')).toBeInTheDocument()
    expect(client.updateSettings).not.toHaveBeenCalled()
  })

  it('persists sender and domain trust from the split button only after a successful save', async () => {
    const { client } = setup()
    render(<BodyDocument client={client} emailId="one" senderAddress="Alice@News.Example.com" hasRemoteImages />)
    await frame()
    client.updateSettings.mockRejectedValueOnce(new Error('disk error'))
    await userEvent.click(screen.getByRole('button', { name: '更多图片加载选项' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '始终信任 alice@news.example.com' }))
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    await userEvent.click(screen.getByRole('button', { name: '更多图片加载选项' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '始终信任 @news.example.com' }))
    await waitFor(() => expect(client.prepareBody).toHaveBeenLastCalledWith('one', true))
    // The document shown without images stays reusable for a short while.
    expect(client.releaseBody).not.toHaveBeenCalledWith('one', 'token-1')
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      security: {
        remoteImages: 'ask',
        senderAvatars: true,
        trustedImageSenders: [],
        trustedImageDomains: ['news.example.com'],
      },
    })
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
  })

  it('automatically loads images for trusted senders and domains in ask mode, but still respects blocked senders and never policy', async () => {
    const { client } = setup()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...initial,
      settings: {
        ...initial.settings,
        security: {
          remoteImages: 'ask',
          senderAvatars: false,
          trustedImageSenders: ['vip@one.example'],
          trustedImageDomains: ['trusted.example'],
        },
      },
    })

    const { rerender } = render(<BodyDocument client={client} emailId="one" senderAddress="VIP@one.example" hasRemoteImages />)
    await frame()
    expect(client.prepareBody).toHaveBeenLastCalledWith('one', true)
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()

    rerender(<BodyDocument client={client} emailId="two" senderAddress="news@trusted.example" hasRemoteImages />)
    await frame()
    expect(client.prepareBody).toHaveBeenLastCalledWith('two', true)
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()

    // Locally blocked sender always overrides trusted whitelist.
    rerender(<BodyDocument client={client} emailId="three" senderAddress="news@trusted.example" hasRemoteImages forceBlockRemoteImages />)
    await frame()
    expect(client.prepareBody).toHaveBeenLastCalledWith('three', false)
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()

    // Never policy overrides trusted whitelist too.
    client.getSettings.mockResolvedValue({
      ...initial,
      revision: initial.revision + 1,
      settings: {
        ...initial.settings,
        security: {
          remoteImages: 'never',
          senderAvatars: false,
          trustedImageSenders: ['vip@one.example'],
          trustedImageDomains: ['trusted.example'],
        },
      },
    })
    const { client: neverClient } = setup()
    neverClient.getSettings.mockResolvedValue({
      ...initial,
      settings: {
        ...initial.settings,
        security: {
          remoteImages: 'never',
          senderAvatars: false,
          trustedImageSenders: ['vip@one.example'],
          trustedImageDomains: ['trusted.example'],
        },
      },
    })
    render(<BodyDocument client={neverClient} emailId="four" senderAddress="vip@one.example" hasRemoteImages />)
    await waitFor(() => expect(neverClient.prepareBody).toHaveBeenCalledWith('four', false))
  })

  it('persists automatic policy when choosing allow-all from the split button only after a successful save', async () => {
    const { client } = setup()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...initial,
      settings: {
        ...initial.settings,
        security: {
          remoteImages: 'ask',
          senderAvatars: false,
          trustedImageSenders: ['vip@keep.example'],
          trustedImageDomains: ['keep.example'],
        },
      },
    })
    render(<BodyDocument client={client} emailId="one" senderAddress="alice@news.example.com" hasRemoteImages />)
    await frame()
    client.updateSettings.mockRejectedValueOnce(new Error('disk error'))
    await userEvent.click(screen.getByRole('button', { name: '更多图片加载选项' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '始终信任所有来源' }))
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    await userEvent.click(screen.getByRole('button', { name: '更多图片加载选项' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '始终信任所有来源' }))
    await waitFor(() => expect(client.prepareBody).toHaveBeenLastCalledWith('one', true))
    // The document shown without images stays reusable for a short while.
    expect(client.releaseBody).not.toHaveBeenCalledWith('one', 'token-1')
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      security: {
        remoteImages: 'automatic',
        senderAvatars: false,
        trustedImageSenders: ['vip@keep.example'],
        trustedImageDomains: ['keep.example'],
      },
    })
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
  })

  it('offers only global allow-all in dropdown when senderAddress is missing or malformed', async () => {
    const { client } = setup()
    render(<BodyDocument client={client} emailId="one" senderAddress="malformed-address" hasRemoteImages />)
    await frame()
    expect(screen.getByRole('button', { name: '加载图片' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '更多图片加载选项' }))
    expect(await screen.findByRole('menuitem', { name: '始终信任所有来源' })).toBeInTheDocument()
    expect(screen.getAllByRole('menuitem')).toHaveLength(1)
    await userEvent.keyboard('{Escape}')
    await userEvent.click(screen.getByRole('button', { name: '加载图片' }))
    await waitFor(() => expect(client.prepareBody).toHaveBeenLastCalledWith('one', true))
    expect(client.updateSettings).not.toHaveBeenCalled()
  })

  it('hides persistent trust dropdown when settings failed to load so saved preferences cannot be overwritten', async () => {
    const { client } = setup()
    client.getSettings.mockRejectedValue(new Error('settings unreadable'))
    render(<BodyDocument client={client} emailId="one" senderAddress="alice@example.com" hasRemoteImages />)
    await frame()
    expect(screen.getByRole('button', { name: '加载图片' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '更多图片加载选项' })).not.toBeInTheDocument()
  })

  it.each(['automatic', 'never'] as const)('obeys %s without a prompt', async (policy) => {
    const { client } = setup()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({ ...initial, settings: { ...initial.settings, security: { remoteImages: policy, senderAvatars: false } } })
    render(<BodyDocument client={client} emailId="one" hasRemoteImages />)
    await frame()
    expect(client.prepareBody).toHaveBeenCalledWith('one', policy === 'automatic')
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
  })

  it('keeps the skeleton that showed while the message was read when its body starts preparing', async () => {
    const { client } = setup()
    client.prepareBody.mockImplementation(() => new Promise(() => undefined))
    const email: EmailDetail = {
      summary: { id: 'one', accountId: 'a', folderId: 'f', subject: 'Synthetic', from: { name: null, address: 'a@example.com' },
        receivedAt: '2026-10-20T00:00:00Z', preview: '', bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', isRead: false, isStarred: false, hasAttachment: false, pendingChanges: false, matchSnippet: null, senderGroup: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false },
      to: [], cc: [], replyTo: [], receivedAs: null, bodyFailure: null, attachments: [],
      body: { text: 'Synthetic', hasHtml: true, truncated: false, remoteImagesBlocked: 0 },
    }
    const props = { client, error: null, downloading: false, onDownload: () => undefined, onFlag: () => undefined, onClose: () => undefined, onRespond: () => undefined }
    vi.useFakeTimers()
    try {
      const { rerender } = render(<EmailView {...props} email={null} fallbackSummary={email.summary} loading />)
      await act(async () => { await vi.advanceTimersByTimeAsync(200) })
      expect(screen.getByRole('status', { name: '正在加载正文' })).toBeInTheDocument()
      rerender(<EmailView {...props} email={email} fallbackSummary={email.summary} loading={false} />)
      await act(async () => { await vi.advanceTimersByTimeAsync(0) })
      // The body shows its own skeleton at once rather than a blank gap of another 150 ms.
      expect(screen.getByRole('status', { name: '正在加载正文' })).toBeInTheDocument()
    } finally {
      vi.useRealTimers()
    }
  })

  it('automatically selects HTML or plain text, preserves notices and releases the previous document', async () => {
    const { client, emit } = setup()
    const email: EmailDetail = {
      summary: { id: 'one', accountId: 'a', folderId: 'f', subject: 'Synthetic', from: { name: null, address: 'a@example.com' },
        receivedAt: '2026-10-20T00:00:00Z', preview: '', bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', isRead: false, isStarred: false, hasAttachment: true, pendingChanges: false, matchSnippet: null, senderGroup: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false },
      to: [], cc: [], replyTo: [], receivedAs: null, bodyFailure: null,
      body: { text: '<script>plain text</script>', hasHtml: true, truncated: true, remoteImagesBlocked: 3 },
      attachments: [{ id: 'part', filename: 'document.pdf', mimeType: 'application/pdf', size: 2048, isInline: false }],
    }
    const { rerender } = render(<EmailView client={client} email={email} loading={false} error={null} downloading={false} onDownload={() => undefined} onFlag={() => undefined} onClose={() => undefined} onRespond={() => undefined} />)
    await frame()
    expect(screen.queryByRole('tablist')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '重新加载正文' })).not.toBeInTheDocument()
    expect(screen.queryByText('<script>plain text</script>')).not.toBeInTheDocument()
    expect(screen.getByLabelText('远程图片提示')).toBeInTheDocument()
    expect(screen.getByText('正文过长，当前仅显示截断后的内容。')).toBeInTheDocument()
    // Name and size are shown; the sender-claimed type is not, since it can lie.
    expect(screen.getByText('document.pdf')).toBeInTheDocument()
    expect(screen.getByText('2 KB')).toBeInTheDocument()
    expect(screen.queryByText('application/pdf')).not.toBeInTheDocument()
    emit('token-1')
    const plainEmail: EmailDetail = { ...email, summary: { ...email.summary, id: 'two' },
      body: { text: '<script>plain text</script>', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }
    rerender(<EmailView client={client} email={plainEmail} loading={false} error={null} downloading={false} onDownload={() => undefined} onFlag={() => undefined} onClose={() => undefined} onRespond={() => undefined} />)
    expect(await screen.findByText('<script>plain text</script>')).toBeInTheDocument()
    expect(screen.queryByTitle('邮件 HTML 正文')).not.toBeInTheDocument()
    expect(client.releaseBody).toHaveBeenCalledWith('one', 'token-1')
    emit('token-1', 'old')
    expect(client.openLink).toHaveBeenCalledTimes(1)
    expect(client.prepareBody).toHaveBeenCalledTimes(1)
  })
})

describe('auto-height body document and feedback guard', () => {
  afterEach(() => {
    vi.useRealTimers()
    window.localStorage.removeItem('mailx.disableBodyAutosize')
  })

  it('guards against A<->B oscillation and constant-step drift while allowing organic image growth', () => {
    const osc = createHeightGuard()
    expect(osc.accept(200)).toEqual({ accept: true, height: 200, locked: false })
    expect(osc.accept(201)).toEqual({ accept: false }) // <=1px jitter ignored
    expect(osc.accept(220)).toEqual({ accept: true, height: 220, locked: false })
    expect(osc.accept(200)).toEqual({ accept: true, height: 200, locked: false })
    expect(osc.accept(220)).toEqual({ accept: true, height: 220, locked: false })
    expect(osc.accept(200)).toEqual({ accept: true, height: 200, locked: false })
    expect(osc.accept(220)).toEqual({ accept: true, height: 220, locked: true })
    expect(osc.accept(200)).toEqual({ accept: false })

    let clock = 0
    const drift = createHeightGuard(() => clock)
    for (let i = 1; i <= 7; i += 1) {
      clock += 100
      expect(drift.accept(i * 100)).toEqual({ accept: true, height: i * 100, locked: false })
    }
    clock += 100
    expect(drift.accept(800)).toEqual({ accept: true, height: 800, locked: true })
    expect(drift.accept(900)).toEqual({ accept: false })
    // Resizing the container unlocks the guard cleanly.
    drift.noteWidthChange()
    expect(drift.isLocked()).toBe(false)
    expect(drift.accept(450)).toEqual({ accept: true, height: 450, locked: false })

    // Equal-height product images loading slowly across >2s must NOT lock.
    let slowClock = 0
    const slowImages = createHeightGuard(() => slowClock)
    for (let i = 1; i <= 9; i += 1) {
      slowClock += 500
      expect(slowImages.accept(i * 100)).toEqual({ accept: true, height: i * 100, locked: false })
    }

    // Multi-image loading with irregular deltas must never lock.
    const images = createHeightGuard()
    for (const h of [120, 310, 415, 890, 950, 1420, 1510, 2100, 2240]) {
      expect(images.accept(h)).toEqual({ accept: true, height: h, locked: false })
    }

    // Scrollbar-gutter W_a <-> W_b width bounces interleaved with height flips must
    // not reset the guard; it locks at the taller height and still unlocks on a real resize.
    let sbClock = 0
    const sb = createHeightGuard(() => sbClock)
    expect(sb.accept(760)).toEqual({ accept: true, height: 760, locked: false })
    sbClock += 16
    sb.noteWidthChange(590, 605)
    expect(sb.accept(740)).toEqual({ accept: true, height: 740, locked: false })
    sbClock += 16
    sb.noteWidthChange(605, 590)
    expect(sb.accept(760)).toEqual({ accept: true, height: 760, locked: false })
    sbClock += 16
    sb.noteWidthChange(590, 605)
    expect(sb.accept(740)).toEqual({ accept: true, height: 740, locked: false })
    sbClock += 16
    sb.noteWidthChange(605, 590)
    expect(sb.accept(760)).toEqual({ accept: true, height: 760, locked: false })
    sbClock += 16
    sb.noteWidthChange(590, 605)
    expect(sb.accept(740)).toEqual({ accept: true, height: 760, locked: true })
    // A trailing bounce back to the paired scrollbar width stays locked.
    sbClock += 16
    sb.noteWidthChange(605, 590)
    expect(sb.isLocked()).toBe(true)
    expect(sb.accept(740)).toEqual({ accept: false })
    // A genuine user pane resize unlocks cleanly.
    sbClock += 16
    sb.noteWidthChange(720, 605)
    expect(sb.isLocked()).toBe(false)
    expect(sb.accept(680)).toEqual({ accept: true, height: 680, locked: false })

    // Sub-pixel rounding drift (<= 1px) across A <-> B cycles still locks at the maximum.
    let roundClock = 0
    const rounded = createHeightGuard(() => roundClock)
    expect(rounded.accept(760)).toEqual({ accept: true, height: 760, locked: false })
    roundClock += 16
    expect(rounded.accept(740)).toEqual({ accept: true, height: 740, locked: false })
    roundClock += 16
    expect(rounded.accept(761)).toEqual({ accept: true, height: 761, locked: false })
    roundClock += 16
    expect(rounded.accept(740)).toEqual({ accept: true, height: 740, locked: false })
    roundClock += 16
    expect(rounded.accept(760)).toEqual({ accept: true, height: 760, locked: false })
    roundClock += 16
    expect(rounded.accept(739)).toEqual({ accept: true, height: 761, locked: true })

    // Incremental drag to an unseen width unlocks even when delta <= 32px.
    roundClock += 16
    rounded.noteWidthChange(590, 605)
    expect(rounded.isLocked()).toBe(false)
    // Slow manual resize back to 605 after DRIFT_WINDOW_MS also unlocks cleanly.
    for (const [h, nextW, prevW] of [
      [760, 590, 605],
      [740, 605, 590],
      [760, 590, 605],
      [740, 605, 590],
      [760, 590, 605],
      [740, 605, 590],
    ] as const) {
      roundClock += 16
      rounded.noteWidthChange(nextW, prevW)
      rounded.accept(h)
    }
    expect(rounded.isLocked()).toBe(true)
    roundClock += 2500
    rounded.noteWidthChange(590, 605)
    expect(rounded.isLocked()).toBe(false)
  })

  it('enables allow-scripts + autosize=1, validates source/origin, clamps height, forwards focus, and ignores forged messages', async () => {
    const { client } = setup()
    const onHeightChange = vi.fn()
    const onFocus = vi.fn()
    render(<BodyDocument client={client} emailId="one" autoHeight onHeightChange={onHeightChange} onFocus={onFocus} />)
    const iframe = await frame() as HTMLIFrameElement
    const postSpy = vi.spyOn(iframe.contentWindow!, 'postMessage')
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts')
    expect(iframe).toHaveAttribute('scrolling', 'no')
    expect(iframe).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-1&autosize=1')
    expect(iframe.className).not.toContain('opacity-0')
    expect(iframe.className).not.toContain('transition-opacity')
    expect(screen.getByTestId('body-autosize-mask')).toBeInTheDocument()

    // Wrong origin or wrong source is ignored (and receives no ACK or focus).
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'https://evil.example',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-height', height: 999 },
      }))
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: window,
        data: { type: 'mailx:body-height', height: 888 },
      }))
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'https://evil.example',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-focus' },
      }))
    })
    expect(onHeightChange).not.toHaveBeenCalled()
    expect(onFocus).not.toHaveBeenCalled()
    expect(postSpy).not.toHaveBeenCalledWith({ type: 'mailx:body-height-ack', overflow: 'hidden' }, '*')

    // Valid focus message activates the card cleanly.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-focus' },
      }))
    })
    expect(onFocus).toHaveBeenCalledTimes(1)

    // Valid opaque-sandbox message from the iframe updates height, reveals the frame, and sends ACK.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-height', height: 342.4, clamped: false },
      }))
    })
    expect(iframe.style.height).toBe('343px')
    expect(iframe.className).not.toContain('opacity-0')
    expect(screen.queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
    expect(iframe).toHaveAttribute('scrolling', 'no')
    expect(onHeightChange).toHaveBeenLastCalledWith(343)
    expect(postSpy).toHaveBeenCalledWith({ type: 'mailx:body-height-ack', overflow: 'hidden' }, '*')

    // Clamped height replies with overflow:'auto' and removes scrolling="no" so internal scrolling stays usable.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-height', height: 999_999, clamped: true },
      }))
    })
    expect(iframe.style.height).toBe(`${MAX_AUTO_HEIGHT}px`)
    expect(iframe).not.toHaveAttribute('scrolling', 'no')
    expect(postSpy).toHaveBeenCalledWith({ type: 'mailx:body-height-ack', overflow: 'auto' }, '*')
  })

  it('shows a reopened message at its remembered height without a mask', async () => {
    const { client } = setup()
    localStorage.setItem('mailx.bodyHeights.v1', JSON.stringify([['one:orig', 333]]))
    render(<BodyDocument client={client} emailId="one" autoHeight />)
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    expect(screen.queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
    expect(iframe.style.height).toBe('333px')
  })

  it('falls back to a visible scrollable height after timeout and still upgrades when a late height arrives', async () => {
    const { client } = setup()
    render(<BodyDocument client={client} emailId="one" autoHeight />)
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    vi.useFakeTimers()
    fireEvent.load(iframe)
    expect(iframe.className).not.toContain('opacity-0')
    expect(iframe.className).not.toContain('transition-opacity')
    expect(screen.getByTestId('body-autosize-mask')).toBeInTheDocument()
    act(() => { vi.advanceTimersByTime(AUTOSIZE_TIMEOUT_MS + 10) })
    expect(iframe.className).not.toContain('opacity-0')
    expect(screen.queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
    expect(iframe.style.height).toBe(`${FALLBACK_AUTO_HEIGHT}px`)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-height', height: 260 },
      }))
    })
    expect(iframe.style.height).toBe('260px')
  })

  it('falls back to a fixed-height non-autosize frame when the autosize kill-switch is set', async () => {
    window.localStorage.setItem('mailx.disableBodyAutosize', '1')
    const { client } = setup()
    render(<BodyDocument client={client} emailId="one" autoHeight />)
    const iframe = await frame()
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts')
    expect(iframe).not.toHaveAttribute('scrolling', 'no')
    expect(iframe).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-1')
  })

  it('opens a trusted link menu to copy or open the real URL without exposing mailx-body addresses', async () => {
    const { client } = setup()
    render(<BodyDocument client={client} emailId="one" />)
    const iframe = await frame() as HTMLIFrameElement

    // Wrong origin, wrong source, or invalid index is ignored.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'https://evil.example',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 2, x: 40, y: 20, selection: '' },
      }))
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: window,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 2, x: 40, y: 20, selection: '' },
      }))
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: -1, x: 40, y: 20, selection: '' },
      }))
    })
    expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument()

    // Valid opaque-sandbox message opens the menu with Open link and Copy link.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 2, x: 40, y: 20, selection: '' },
      }))
    })
    const copyItem = await screen.findByRole('menuitem', { name: '复制链接' })
    expect(screen.getByRole('menuitem', { name: '打开链接' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '复制' })).not.toBeInTheDocument()

    fireEvent.click(copyItem)
    await waitFor(() => expect(client.copyLink).toHaveBeenCalledExactlyOnceWith({
      emailId: 'one',
      index: 2,
      documentToken: 'token-1',
    }))
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Opening from the menu invokes openContextLink with the active document token.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 1, x: 10, y: 10, selection: 'selected phrase' },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '复制' })).toBeInTheDocument()
    fireEvent.click(screen.getByRole('menuitem', { name: '打开链接' }))
    await waitFor(() => expect(client.openContextLink).toHaveBeenCalledExactlyOnceWith({
      emailId: 'one',
      index: 1,
      documentToken: 'token-1',
    }))
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Detected action links never offer Copy link or Open link; empty selection still offers Select all.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'action', index: 0, x: 10, y: 10, selection: '' },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '全选' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '复制链接' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '打开链接' })).not.toBeInTheDocument()

    // Detected action links with selection only offer Copy, and iframe dismiss closes it.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'action', index: 0, x: 10, y: 10, selection: 'tomorrow at 3pm' },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '复制' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '复制链接' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '打开链接' })).not.toBeInTheDocument()

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-dismiss-menu' },
      }))
    })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())
  })

  it('routes confirmed mailto body links to onMailto instead of leaving the app', async () => {
    const client = testClient()
    let serial = 0
    client.prepareBody.mockImplementation(async () => ({ documentToken: `token-${++serial}` }))
    const listeners = new Set<(event: BodyLinkRequest) => void>()
    client.onLinkRequest.mockImplementation((listener) => { listeners.add(listener); return () => { listeners.delete(listener) } })
    client.openLink.mockResolvedValue({ mailto: 'mailto:alice@example.com?subject=Hi' })
    const onMailto = vi.fn()

    render(<BodyDocument client={client} emailId="one" onMailto={onMailto} />)
    await frame()

    act(() => {
      listeners.forEach((listener) => listener({
        emailId: 'one', documentToken: 'token-1', requestId: 'req-mailto', index: 3, url: 'mailto:alice@example.com?subject=Hi',
      }))
    })

    await waitFor(() => expect(onMailto).toHaveBeenCalledExactlyOnceWith('mailto:alice@example.com?subject=Hi'))
  })

  it('shows compose and copy email address in context menu for mailto links', async () => {
    const { client } = setup()
    const successToast = vi.spyOn(toast, 'success').mockImplementation(() => '')
    const onMailto = vi.fn()
    client.linkKind.mockResolvedValue({ kind: 'mailto' })
    client.copyLink.mockResolvedValue({ kind: 'mailto' })
    client.openContextLink.mockResolvedValue({ mailto: 'mailto:alice@example.com' })

    render(<BodyDocument client={client} emailId="one" onMailto={onMailto} />)
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 4, x: 24, y: 32, selection: '' },
      }))
    })

    expect(await screen.findByRole('menuitem', { name: '撰写邮件' })).toBeInTheDocument()
    const copyEmailItem = await screen.findByRole('menuitem', { name: '复制邮箱地址' })
    expect(screen.queryByRole('menuitem', { name: '打开链接' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '复制链接' })).not.toBeInTheDocument()

    fireEvent.click(copyEmailItem)
    await waitFor(() => expect(client.copyLink).toHaveBeenCalledWith({
      emailId: 'one', index: 4, documentToken: 'token-1',
    }))
    await waitFor(() => expect(successToast).toHaveBeenCalledWith('已复制邮箱地址'))

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 4, x: 24, y: 32, selection: '' },
      }))
    })
    fireEvent.click(await screen.findByRole('menuitem', { name: '撰写邮件' }))
    await waitFor(() => expect(client.openContextLink).toHaveBeenCalledWith({
      emailId: 'one', index: 4, documentToken: 'token-1',
    }))
    await waitFor(() => expect(onMailto).toHaveBeenCalledWith('mailto:alice@example.com'))
  })

  it('opens the link menu before iframe load finishes, reports copy/open failures, and copies selection text', async () => {
    const { client } = setup()
    const errorToast = vi.spyOn(toast, 'error').mockImplementation(() => '')
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error('denied'))
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    try {
      render(<BodyDocument client={client} emailId="one" />)
      // Do NOT fire iframe load yet (simulating slow remote images still loading).
      const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 20, y: 20, selection: 'hello link' },
        }))
      })
      fireEvent.click(await screen.findByRole('menuitem', { name: '复制' }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('hello link'))

      // Clipboard failure on selection copy reports a toast error.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 20, y: 20, selection: 'second' },
        }))
      })
      fireEvent.click(await screen.findByRole('menuitem', { name: '复制' }))
      await waitFor(() => expect(errorToast).toHaveBeenCalledWith('无法复制所选文本。'))

      // copyLink failure reports a toast error.
      client.copyLink.mockRejectedValueOnce(new Error('clipboard busy'))
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 20, y: 20, selection: '' },
        }))
      })
      fireEvent.click(await screen.findByRole('menuitem', { name: '复制链接' }))
      await waitFor(() => expect(errorToast).toHaveBeenCalledWith('无法复制此链接。', expect.objectContaining({ description: expect.any(String) })))

      // openContextLink failure displays the inline link error notice.
      client.openContextLink.mockRejectedValueOnce(new Error('opener failed'))
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 20, y: 20, selection: '' },
        }))
      })
      fireEvent.click(await screen.findByRole('menuitem', { name: '打开链接' }))
      expect(await screen.findByText('无法打开此链接。')).toBeInTheDocument()

      // Window scroll immediately after the menu commits dismisses it without waiting on passive effects.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 20, y: 20, selection: '' },
        }))
      })
      await screen.findByRole('menuitem', { name: '复制链接' })
      act(() => { window.dispatchEvent(new Event('scroll')) })
      await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())
    } finally {
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
      else Reflect.deleteProperty(navigator, 'clipboard')
    }
  })

  it('dismisses an open link menu across sibling body iframes and clears it across translation switches', async () => {
    const { client } = setup()
    const { rerender } = render(
      <>
        <BodyDocument
          client={client}
          emailId="one"
          translated={{ target: 'zh-CN', version: 1, showing: false, onFailed: () => undefined }}
        />
        <BodyDocument client={client} emailId="two" />
      </>,
    )
    const frames = await screen.findAllByTitle('邮件 HTML 正文') as HTMLIFrameElement[]
    expect(frames).toHaveLength(2)

    // Open menu in first iframe.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: frames[0].contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 10, y: 10, selection: '' },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '复制链接' })).toBeInTheDocument()

    // Dismiss event from the second iframe closes the first iframe's menu.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: frames[1].contentWindow,
        data: { type: 'mailx:body-dismiss-menu' },
      }))
    })
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    // Reopen in first iframe, toggle showing false -> true: menu must NOT resurrect.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: frames[0].contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 10, y: 10, selection: '' },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '复制链接' })).toBeInTheDocument()

    rerender(
      <>
        <BodyDocument
          client={client}
          emailId="one"
          translated={{ target: 'zh-CN', version: 1, showing: true, onFailed: () => undefined }}
        />
        <BodyDocument client={client} emailId="two" />
      </>,
    )
    await waitFor(() => expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument())

    rerender(
      <>
        <BodyDocument
          client={client}
          emailId="one"
          translated={{ target: 'zh-CN', version: 1, showing: false, onFailed: () => undefined }}
        />
        <BodyDocument client={client} emailId="two" />
      </>,
    )
    expect(screen.queryByRole('menu', { name: '正文菜单' })).not.toBeInTheDocument()
  })

  it('reports the combined comparison height, then restores single-document measurements', async () => {
    const { client } = setup()
    const onHeightChange = vi.fn()
    const reader = (comparing: boolean) => (
      <BodyDocument client={client} emailId="one" autoHeight onHeightChange={onHeightChange}
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing, comparisonLayout: 'stacked', onFailed: vi.fn() }} />
    )
    const { rerender } = render(reader(false))
    await screen.findByTitle('邮件 HTML 正文（译文）')
    const disconnect = vi.fn()
    let resize = () => {}
    let height = 650
    vi.stubGlobal('ResizeObserver', class {
      constructor(callback: () => void) { resize = callback }
      observe(stack: HTMLElement) { Object.defineProperty(stack, 'offsetHeight', { get: () => height }) }
      disconnect = disconnect
    })
    try {
      rerender(reader(true))
      act(() => resize())
      expect(onHeightChange).toHaveBeenLastCalledWith(650)
      height = 780
      act(() => resize())
      expect(onHeightChange).toHaveBeenLastCalledWith(780)
      height = 310
      rerender(reader(false))
      expect(disconnect).toHaveBeenCalledOnce()
      expect(onHeightChange).toHaveBeenLastCalledWith(310)
    } finally {
      vi.unstubAllGlobals()
    }
  })

  it('keeps hidden translation out of flow in auto-height mode so it never stretches the card', async () => {
    const { client } = setup()
    const { rerender } = render(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, onFailed: () => undefined }}
      />,
    )
    const original = await screen.findByTitle('邮件 HTML 正文')
    const translated = await screen.findByTitle('邮件 HTML 正文（译文）')
    expect(original.closest('div.absolute')).not.toBeNull()
    expect(translated.closest('div.absolute')).toBeNull()
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: false, onFailed: () => undefined }}
      />,
    )
    expect(original.closest('div.absolute')).toBeNull()
    expect(translated.closest('div.absolute')).not.toBeNull()
  })

  it('portals only one image-status button into ImageDetailsSlot while comparing translation and original', async () => {
    const { client } = setup()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...initial,
      settings: { ...initial.settings, security: { remoteImages: 'automatic', senderAvatars: false } },
    })
    client.prepareBody.mockImplementation(async (_id, _allowImages, language) => ({
      documentToken: language ? 'translated' : 'original',
    }))
    const failed: RemoteImageStatus = { index: 0, group: 0, role: 'decorative', error: 'tls', loading: false }
    client.imageStatus.mockResolvedValue([failed])
    const slot = document.createElement('span')
    document.body.appendChild(slot)
    try {
      render(
        <ImageDetailsSlot.Provider value={slot}>
          <BodyDocument
            client={client}
            emailId="one"
            autoHeight
            hasRemoteImages
            translated={{ target: 'zh-CN', version: 1, showing: true, comparing: true, comparisonLayout: 'stacked', onFailed: vi.fn() }}
          />
        </ImageDetailsSlot.Provider>,
      )
      await screen.findByTitle('邮件 HTML 正文')
      await screen.findByTitle('邮件 HTML 正文（译文）')
      await waitFor(() => expect(within(slot).getAllByRole('button', { name: '图片加载状态' })).toHaveLength(1))
      await waitFor(() => expect(client.imageStatus).toHaveBeenCalledWith('one', 'original'))
      expect(within(slot).getAllByRole('button', { name: '图片加载状态' })).toHaveLength(1)
    } finally {
      slot.remove()
    }
  })

  it('applies bilingual styles only during comparison and switches inline styles via URL without re-preparing', async () => {
    const { client } = setup()
    const { rerender } = render(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing: false, comparisonLayout: 'inline', comparisonStyle: 'quote', onFailed: vi.fn() }}
      />,
    )
    const translated = await screen.findByTitle('邮件 HTML 正文（译文）')
    // Single-view translation never adds bilingual query or comparison rails.
    expect(translated.getAttribute('src')).not.toContain('bilingual=')
    expect(screen.queryByTestId('translation-compare-rail')).not.toBeInTheDocument()
    const prepareCount = client.prepareBody.mock.calls.length

    // Inline comparison adds bilingual=<style> on the existing prepared token.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing: true, comparisonLayout: 'inline', comparisonStyle: 'quote', onFailed: vi.fn() }}
      />,
    )
    expect(translated.getAttribute('src')).toContain('bilingual=quote')
    expect(screen.queryByTestId('translation-compare-rail')).not.toBeInTheDocument()
    expect(client.prepareBody).toHaveBeenCalledTimes(prepareCount)

    // Switching inline style updates only the query parameter.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing: true, comparisonLayout: 'inline', comparisonStyle: 'dashed', onFailed: vi.fn() }}
      />,
    )
    expect(translated.getAttribute('src')).toContain('bilingual=dashed')
    expect(client.prepareBody).toHaveBeenCalledTimes(prepareCount)

    // Stacked comparison drops bilingual= and reflects the chosen style on the upper translated block.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing: true, comparisonLayout: 'stacked', comparisonStyle: 'dashed', onFailed: vi.fn() }}
      />,
    )
    expect(translated.getAttribute('src')).not.toContain('bilingual=')
    expect(screen.getByTestId('translation-compare-rail')).toHaveClass('border-dashed')

    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing: true, comparisonLayout: 'stacked', comparisonStyle: 'tint', onFailed: vi.fn() }}
      />,
    )
    expect(screen.queryByTestId('translation-compare-rail')).not.toBeInTheDocument()
    expect(translated.closest('[data-compare-style="tint"]')).toHaveClass('bg-primary/[0.05]')

    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-CN', version: 1, showing: true, comparing: true, comparisonLayout: 'stacked', comparisonStyle: 'plain', onFailed: vi.fn() }}
      />,
    )
    expect(screen.queryByTestId('translation-compare-rail')).not.toBeInTheDocument()
    expect(translated.closest('[data-compare-style="plain"]')).not.toHaveClass('bg-primary/[0.05]')
  })

  it('portals remote-image pill into ImageDetailsSlot when provided', async () => {
    const { client } = setup()
    const slot = document.createElement('span')
    document.body.appendChild(slot)
    try {
      render(
        <ImageDetailsSlot.Provider value={slot}>
          <BodyDocument client={client} emailId="one" hasRemoteImages senderAddress="news@example.com" />
        </ImageDetailsSlot.Provider>,
      )
      await frame()
      const loadBtn = await screen.findByRole('button', { name: '加载图片' })
      expect(slot.contains(loadBtn)).toBe(true)
    } finally {
      slot.remove()
    }
  })

  it('toggles forceLight dark-mode override via URL without re-calling prepareBody', async () => {
    document.documentElement.classList.add('dark')
    try {
      const { client } = setup()
      const { rerender } = render(<BodyDocument client={client} emailId="one" forceLight={false} />)
      const iframe = await frame()
      expect(iframe.getAttribute('src')).toContain('scheme=dark')
      expect(client.prepareBody).toHaveBeenCalledTimes(1)

      rerender(<BodyDocument client={client} emailId="one" forceLight />)
      await waitFor(() => expect(iframe.getAttribute('src')).not.toContain('scheme=dark'))
      expect(client.prepareBody).toHaveBeenCalledTimes(1)
    } finally {
      document.documentElement.classList.remove('dark')
    }
  })

  it('recalls cached auto-height immediately when remounting the same email with the same client', async () => {
    const { client } = setup()
    const first = render(<BodyDocument client={client} emailId="cached-mail" autoHeight />)
    const iframe1 = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe1.contentWindow,
        data: { type: 'mailx:body-height', height: 612, clamped: false },
      }))
    })
    await waitFor(() => expect(iframe1.style.height).toBe('612px'))
    first.unmount()

    render(<BodyDocument client={client} emailId="cached-mail" autoHeight />)
    const iframe2 = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    expect(iframe2.style.height).toBe('612px')
    expect(screen.queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
  })

  it('hands off seamlessly from a visible download skeleton to the opaque autosize mask without hiding the iframe', async () => {
    const { client } = setup()
    let resolvePrepare!: (prepared: { documentToken: string }) => void
    client.prepareBody.mockReturnValueOnce(new Promise<{ documentToken: string }>((resolve) => { resolvePrepare = resolve }))
    const missingEmail: EmailDetail = {
      summary: {
        id: 'fresh-mail', accountId: 'a', folderId: 'f', subject: 'Fresh', from: { name: null, address: 'a@example.com' },
        receivedAt: '2026-12-10T00:43:00Z', preview: '', bodyState: 'missing', previewState: 'missing', offlineState: 'headersOnly',
        isRead: false, isStarred: false, hasAttachment: false, pendingChanges: false, matchSnippet: null, senderGroup: null,
        to: { addresses: [], total: 0 }, localOnly: false, archived: false,
      },
      to: [], cc: [], replyTo: [], receivedAs: null, bodyFailure: null,
      body: null, attachments: [],
    }
    const readyEmail: EmailDetail = {
      ...missingEmail,
      summary: { ...missingEmail.summary, bodyState: 'ready', offlineState: 'offlineReady' },
      body: { text: 'hello', hasHtml: true, truncated: false, remoteImagesBlocked: 0 },
    }
    vi.useFakeTimers()
    const { rerender } = render(
      <EmailView client={client} email={missingEmail} loading={false} error={null} downloading onDownload={() => undefined} onFlag={() => undefined} onClose={() => undefined} onRespond={() => undefined} />,
    )
    // Wait past the 150ms download skeleton delay so the download skeleton becomes visible.
    await act(async () => { await vi.advanceTimersByTimeAsync(160) })
    expect(screen.getByRole('status', { name: '正在加载正文' })).toBeInTheDocument()

    // Download completes while prepareBody is still pending: skeleton stays visible immediately (no blank delay).
    rerender(
      <EmailView client={client} email={readyEmail} loading={false} error={null} downloading={false} onDownload={() => undefined} onFlag={() => undefined} onClose={() => undefined} onRespond={() => undefined} />,
    )
    await act(async () => { await Promise.resolve() })
    expect(screen.getByRole('status', { name: '正在加载正文' })).toBeInTheDocument()

    // prepareBody resolves: iframe mounts at opacity: 1 behind the opaque mask with immediate skeletons until height arrives.
    await act(async () => { resolvePrepare({ documentToken: 'fresh-token' }) })
    const iframe = screen.getByTitle('邮件 HTML 正文') as HTMLIFrameElement
    expect(iframe.className).not.toContain('opacity-0')
    expect(iframe.className).not.toContain('transition-opacity')
    const mask = screen.getByTestId('body-autosize-mask')
    expect(mask.querySelectorAll('[data-slot="skeleton"]')).toHaveLength(3)

    // Once height arrives, the mask unmounts immediately and reveals the full-height iframe.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-height', height: 520, clamped: false },
      }))
    })
    expect(iframe.style.height).toBe('520px')
    expect(screen.queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
  })

  it('proactively hydrates images and shows a session-dismissible WebView2 update notice on legacy runtimes', async () => {
    const { client } = setup()
    client.prepareBody.mockResolvedValue({
      documentToken: 'legacy-token',
      hydrateImages: true,
      legacyWebviewVersion: '120.0.2210.144',
    })
    client.hydrateBodyImage.mockResolvedValue({
      mimeType: 'image/png',
      dataUrl: 'data:image/png;base64,iVBORw0KGgo=',
    })

    render(<BodyDocument client={client} emailId="one" />)
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    const postSpy = vi.spyOn(iframe.contentWindow!, 'postMessage')

    fireEvent.load(iframe)

    expect(postSpy).toHaveBeenCalledWith({ type: 'mailx:body-collect-images' }, '*')
    expect(screen.getByRole('status')).toHaveTextContent('120.0.2210.144')

    await userEvent.click(screen.getByRole('button', { name: '更新 WebView2' }))
    expect(client.openExternalLink).toHaveBeenCalledWith('https://developer.microsoft.com/microsoft-edge/webview2/')

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: {
          type: 'mailx:body-hydrate-slots',
          slots: [{ slotId: 0, source: { kind: 'part', cid: 'hero' } }],
        },
      }))
    })

    await waitFor(() => expect(client.hydrateBodyImage).toHaveBeenCalledWith({
      emailId: 'one',
      documentToken: 'legacy-token',
      source: { kind: 'part', cid: 'hero' },
    }))
    await waitFor(() => expect(postSpy).toHaveBeenCalledWith({
      type: 'mailx:body-hydrate-image',
      slotId: 0,
      dataUrl: 'data:image/png;base64,iVBORw0KGgo=',
    }, '*'))

    await userEvent.click(screen.getByRole('button', { name: '关闭 WebView2 更新提示' }))
    expect(screen.queryByText(/120\.0\.2210\.144/)).not.toBeInTheDocument()
  })

  it('activates reactive hydration only when allowed with zero subresourceHits, and never on non-Windows/modern runtimes', async () => {
    const { client: legacyClient } = setup()
    legacyClient.bodySubresourceStatus.mockResolvedValue({
      boundImageSlots: 2,
      subresourceHits: 0,
      hydrateImages: false,
      reactiveFallbackAllowed: true,
    })
    legacyClient.hydrateBodyImage.mockResolvedValue({
      mimeType: 'image/png',
      dataUrl: 'data:image/png;base64,iVBORw0KGgo=',
    })

    const first = render(<BodyDocument client={legacyClient} emailId="one" />)
    const legacyFrame = await frame() as HTMLIFrameElement
    const legacyPost = vi.spyOn(legacyFrame.contentWindow!, 'postMessage')

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: legacyFrame.contentWindow,
        data: { type: 'mailx:body-subresource-error', slotId: 0, source: { kind: 'part', cid: 'p1' } },
      }))
    })

    await waitFor(() => expect(legacyClient.bodySubresourceStatus).toHaveBeenCalledWith('one', 'token-1'))
    await waitFor(() => expect(legacyClient.hydrateBodyImage).toHaveBeenCalledWith({
      emailId: 'one',
      documentToken: 'token-1',
      source: { kind: 'part', cid: 'p1' },
    }))
    await waitFor(() => expect(legacyPost).toHaveBeenCalledWith({ type: 'mailx:body-collect-images' }, '*'))
    first.unmount()

    // Non-Windows or confirmed modern WebView2 (reactiveFallbackAllowed: false) must never hydrate or show WebView2 notice even if subresourceHits === 0.
    const { client: modernClient } = setup()
    modernClient.bodySubresourceStatus.mockResolvedValue({
      boundImageSlots: 2,
      subresourceHits: 0,
      hydrateImages: false,
      reactiveFallbackAllowed: false,
    })

    render(<BodyDocument client={modernClient} emailId="two" />)
    const modernFrame = await frame() as HTMLIFrameElement
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: modernFrame.contentWindow,
        data: { type: 'mailx:body-subresource-error', slotId: 0, source: { kind: 'remote', index: 0 } },
      }))
    })

    await waitFor(() => expect(modernClient.bodySubresourceStatus).toHaveBeenCalledWith('two', 'token-1'))
    expect(modernClient.hydrateBodyImage).not.toHaveBeenCalled()
    expect(screen.queryByRole('button', { name: '更新 WebView2' })).not.toBeInTheDocument()
  })

  it('drains queued hydrations after a scheme reload even when all concurrency slots were busy', async () => {
    document.documentElement.classList.add('dark')
    try {
      const { client } = setup()
      client.prepareBody.mockResolvedValue({
        documentToken: 'legacy-reload-token',
        hydrateImages: true,
        legacyWebviewVersion: '120.0.2210.144',
      })
      const pendingResolvers: Array<(value: { mimeType: string; dataUrl: string }) => void> = []
      client.hydrateBodyImage.mockImplementation(
        () => new Promise((resolve) => { pendingResolvers.push(resolve) }),
      )

      const { rerender } = render(<BodyDocument client={client} emailId="one" forceLight={false} />)
      const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
      fireEvent.load(iframe)

      // Saturate all 4 concurrency slots in generation 1.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: {
            type: 'mailx:body-hydrate-slots',
            slots: [
              { slotId: 0, source: { kind: 'part', cid: 'a' } },
              { slotId: 1, source: { kind: 'part', cid: 'b' } },
              { slotId: 2, source: { kind: 'part', cid: 'c' } },
              { slotId: 3, source: { kind: 'part', cid: 'd' } },
            ],
          },
        }))
      })
      await waitFor(() => expect(client.hydrateBodyImage).toHaveBeenCalledTimes(4))

      // Reload the same document token with forceLight=true while all 4 gen-1 requests are in flight.
      rerender(<BodyDocument client={client} emailId="one" forceLight />)
      const reloadedPostSpy = vi.spyOn(iframe.contentWindow!, 'postMessage')
      fireEvent.load(iframe)
      reloadedPostSpy.mockClear()

      // Generation 2 queues a fresh slot while gen-1 requests are still busy.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: iframe.contentWindow,
          data: {
            type: 'mailx:body-hydrate-slots',
            slots: [{ slotId: 0, source: { kind: 'part', cid: 'fresh' } }],
          },
        }))
      })
      expect(client.hydrateBodyImage).toHaveBeenCalledTimes(4)

      // Settle the 4 stale generation-1 requests: they must not post to gen-2, AND must drain gen-2's queue.
      await act(async () => {
        for (const resolve of pendingResolvers.splice(0, 4)) {
          resolve({ mimeType: 'image/png', dataUrl: 'data:image/png;base64,STALE=' })
        }
      })

      await waitFor(() => expect(client.hydrateBodyImage).toHaveBeenCalledTimes(5))
      expect(client.hydrateBodyImage).toHaveBeenLastCalledWith({
        emailId: 'one',
        documentToken: 'legacy-reload-token',
        source: { kind: 'part', cid: 'fresh' },
      })
      expect(reloadedPostSpy).not.toHaveBeenCalledWith({
        type: 'mailx:body-hydrate-image',
        slotId: 0,
        dataUrl: 'data:image/png;base64,STALE=',
      }, '*')

      // Settle generation 2's request and verify it hydrates cleanly.
      await act(async () => {
        pendingResolvers.shift()?.({ mimeType: 'image/png', dataUrl: 'data:image/png;base64,FRESH=' })
      })
      await waitFor(() => expect(reloadedPostSpy).toHaveBeenCalledWith({
        type: 'mailx:body-hydrate-image',
        slotId: 0,
        dataUrl: 'data:image/png;base64,FRESH=',
      }, '*'))
    } finally {
      document.documentElement.classList.remove('dark')
    }
  })

  it('holds the already-loaded original iframe visible while a new translation prepares, loads, and measures height', async () => {
    const { client } = setup()
    let resolveTranslatedPrepare!: (value: { documentToken: string }) => void
    client.prepareBody.mockImplementation(async (_id, _images, language) => {
      if (language) return new Promise((resolve) => { resolveTranslatedPrepare = resolve })
      return { documentToken: 'orig-token' }
    })

    const { rerender } = render(<BodyDocument client={client} emailId="one" autoHeight />)
    const original = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    fireEvent.load(original)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: original.contentWindow,
        data: { type: 'mailx:body-height', height: 620, clamped: false },
      }))
    })
    expect(original.style.height).toBe('620px')
    expect(original.closest('div.absolute')).toBeNull()

    // Translation becomes active while prepareBody for translation is still pending:
    // original must stay visible & in-flow at 620px without collapsing to 140px.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-Hans', version: 1, showing: true, onFailed: vi.fn() }}
      />,
    )
    expect(original.closest('div.absolute')).toBeNull()
    expect(original.closest('[inert]')).toBeNull()

    // Translation token resolves and iframe mounts off-screen; original STILL holds foreground until translated loads + measures.
    await act(async () => { resolveTranslatedPrepare({ documentToken: 'tr-token' }) })
    const translated = await screen.findByTitle('邮件 HTML 正文（译文）') as HTMLIFrameElement
    expect(original.closest('div.absolute')).toBeNull()
    expect(translated.closest('div.absolute')).not.toBeNull()

    fireEvent.load(translated)
    // Still waiting for first height measurement of translated frame.
    expect(original.closest('div.absolute')).toBeNull()
    expect(translated.closest('div.absolute')).not.toBeNull()

    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: translated.contentWindow,
        data: { type: 'mailx:body-height', height: 680, clamped: false },
      }))
    })
    expect(translated.style.height).toBe('680px')
    expect(translated.closest('div.absolute')).toBeNull()
    expect(translated.closest('[inert]')).toBeNull()
    expect(original.closest('div.absolute')).not.toBeNull()
    expect(original.closest('[inert]')).not.toBeNull()
  })

  it('retains height without mask on bilingual toggle and double-buffers remote image grants until the new frame settles', async () => {
    const { client } = setup()
    const { rerender } = render(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        hasRemoteImages
        translated={{ target: 'zh-Hans', version: 1, showing: true, comparing: false, comparisonLayout: 'inline', comparisonStyle: 'quote', onFailed: vi.fn() }}
      />,
    )
    const translated = await screen.findByTitle('邮件 HTML 正文（译文）') as HTMLIFrameElement
    fireEvent.load(translated)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: translated.contentWindow,
        data: { type: 'mailx:body-height', height: 540, clamped: false },
      }))
    })
    expect(translated.style.height).toBe('540px')
    expect(within(translated.parentElement!).queryByTestId('body-autosize-mask')).not.toBeInTheDocument()

    // Toggle inline bilingual comparison: must keep 540px (no 140px collapse) and never re-show autosize mask.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        hasRemoteImages
        translated={{ target: 'zh-Hans', version: 1, showing: true, comparing: true, comparisonLayout: 'inline', comparisonStyle: 'quote', onFailed: vi.fn() }}
      />,
    )
    expect(translated.getAttribute('src')).toContain('bilingual=quote')
    expect(translated.style.height).toBe('540px')
    expect(within(translated.parentElement!).queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
    fireEvent.load(translated)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: translated.contentWindow,
        data: { type: 'mailx:body-height', height: 890, clamped: false },
      }))
    })
    expect(translated.style.height).toBe('890px')

    // Grant remote images: keeps an untitled aria-hidden outgoing backdrop frame at 890px until the new token loads & measures.
    await userEvent.click(screen.getByRole('button', { name: '加载图片' }))
    const updatedTranslated = await screen.findByTitle('邮件 HTML 正文（译文）') as HTMLIFrameElement
    expect(updatedTranslated.style.height).toBe('890px')
    const parent = updatedTranslated.parentElement!
    expect(within(parent).queryByTestId('body-autosize-mask')).not.toBeInTheDocument()
    expect(parent.querySelectorAll('iframe')).toHaveLength(2)
    const outgoing = parent.querySelector('iframe[aria-hidden="true"]')
    expect(outgoing).not.toBeNull()
    expect(outgoing).toHaveAttribute('inert')

    // Even when mailx:body-height fires before load in the same tick, outgoing must clear cleanly.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: updatedTranslated.contentWindow,
        data: { type: 'mailx:body-height', height: 960, clamped: false },
      }))
      fireEvent.load(updatedTranslated)
    })
    expect(updatedTranslated.style.height).toBe('960px')
    expect(parent.querySelectorAll('iframe')).toHaveLength(1)
  })

  it('resets translated readiness after translated session unmounts so a later translation holds original again', async () => {
    const { client } = setup()
    let pendingTranslateResolve: ((value: { documentToken: string }) => void) | null = null
    let translateCount = 0
    client.prepareBody.mockImplementation(async (_id, _images, language) => {
      if (!language) return { documentToken: 'orig-token' }
      translateCount += 1
      if (translateCount === 1) return { documentToken: 'tr-1' }
      return new Promise((resolve) => { pendingTranslateResolve = resolve })
    })

    const { rerender } = render(<BodyDocument client={client} emailId="one" autoHeight />)
    const original = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    fireEvent.load(original)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: original.contentWindow,
        data: { type: 'mailx:body-height', height: 500, clamped: false },
      }))
    })

    // First translation loads and paints.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-Hans', version: 1, showing: true, onFailed: vi.fn() }}
      />,
    )
    const tr1 = await screen.findByTitle('邮件 HTML 正文（译文）') as HTMLIFrameElement
    fireEvent.load(tr1)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: tr1.contentWindow,
        data: { type: 'mailx:body-height', height: 520, clamped: false },
      }))
    })
    expect(tr1.closest('div.absolute')).toBeNull()

    // Translation clears (e.g. cancelled retranslate) -> translated BodySession unmounts.
    rerender(<BodyDocument client={client} emailId="one" autoHeight translated={null} />)
    expect(screen.queryByTitle('邮件 HTML 正文（译文）')).not.toBeInTheDocument()
    expect(original.closest('div.absolute')).toBeNull()

    // Second translation starts preparing: original must be held visible again until tr-2 settles.
    rerender(
      <BodyDocument
        client={client}
        emailId="one"
        autoHeight
        translated={{ target: 'zh-Hans', version: 2, showing: true, onFailed: vi.fn() }}
      />,
    )
    expect(original.closest('div.absolute')).toBeNull()
    expect(original.closest('[inert]')).toBeNull()

    await act(async () => { pendingTranslateResolve?.({ documentToken: 'tr-2' }) })
    const tr2 = await screen.findByTitle('邮件 HTML 正文（译文）') as HTMLIFrameElement
    expect(original.closest('div.absolute')).toBeNull()
    expect(tr2.closest('div.absolute')).not.toBeNull()

    fireEvent.load(tr2)
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: tr2.contentWindow,
        data: { type: 'mailx:body-height', height: 560, clamped: false },
      }))
    })
    expect(tr2.closest('div.absolute')).toBeNull()
    expect(original.closest('div.absolute')).not.toBeNull()
  })

  it('synchronizes forceLight white wrapper background with iframe onLoad instead of flashing before load', async () => {
    document.documentElement.classList.add('dark')
    try {
      const { client } = setup()
      const { rerender, container } = render(<BodyDocument client={client} emailId="one" forceLight={false} />)
      const iframe = await frame()
      expect(iframe.getAttribute('src')).toContain('scheme=dark')
      expect(container.querySelector('.bg-white')).toBeNull()

      rerender(<BodyDocument client={client} emailId="one" forceLight />)
      await waitFor(() => expect(iframe.getAttribute('src')).not.toContain('scheme=dark'))
      // Before the light document finishes loading, wrapper stays dark (no premature white flash).
      expect(container.querySelector('.bg-white')).toBeNull()

      fireEvent.load(iframe)
      expect(container.querySelector('.bg-white')).not.toBeNull()
    } finally {
      document.documentElement.classList.remove('dark')
    }
  })

  it('opens links and actions via mailx:body-link-click immediately before iframe onLoad settles (e.g. while remote images load)', async () => {
    const { client } = setup()
    const onMailto = vi.fn()
    const onActionItemClick = vi.fn()
    client.openContextLink
      .mockResolvedValueOnce({ mailto: null })
      .mockResolvedValueOnce({ mailto: 'mailto:support@example.com' })
    client.listDocumentActions.mockResolvedValue({
      documentToken: 'token-1',
      items: [{
        id: 'act-1',
        kind: 'event',
        source: 'rule',
        status: 'pending',
        title: 'Launch review',
        startAt: '2026-12-28T10:00:00Z',
        endAt: null,
        allDay: false,
        rrule: null,
        cancelled: false,
        location: null,
        url: null,
        notes: null,
        matchedText: 'Tomorrow 10:00',
      }],
    })

    render(
      <BodyDocument
        client={client}
        emailId="one"
        onMailto={onMailto}
        onActionItemClick={onActionItemClick}
      />,
    )
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement

    // Notice fireEvent.load(iframe) has NOT been called yet (simulating slow remote images blocking onload).
    // Forged origin or wrong source must still be ignored.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'https://evil.example',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-click', kind: 'link', index: 2 },
      }))
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: window,
        data: { type: 'mailx:body-link-click', kind: 'link', index: 2 },
      }))
    })
    expect(client.openContextLink).not.toHaveBeenCalled()

    // Valid opaque-origin link click opens immediately via openContextLink.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-click', kind: 'link', index: 2 },
      }))
    })
    await waitFor(() => expect(client.openContextLink).toHaveBeenCalledWith({
      emailId: 'one',
      index: 2,
      documentToken: 'token-1',
    }))

    // mailto: link click forwards to onMailto.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-click', kind: 'link', index: 3 },
      }))
    })
    await waitFor(() => expect(onMailto).toHaveBeenCalledExactlyOnceWith('mailto:support@example.com'))

    // /action/ click before onLoad lazily fetches listDocumentActions and triggers onActionItemClick.
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-click', kind: 'action', index: 0 },
      }))
    })
    await waitFor(() => expect(client.listDocumentActions).toHaveBeenCalledWith('one', 'token-1'))
    await waitFor(() => expect(onActionItemClick).toHaveBeenCalledWith(expect.objectContaining({ title: 'Launch review' })))
  })

  it('re-prepares the body document when appearance.foldQuotedReplies changes', async () => {
    const { client } = setup()
    let emitSettingsChanged: ((change: { revision: number }) => void) | undefined
    client.onSettingsChanged.mockImplementation(async (listener) => {
      emitSettingsChanged = listener
      return () => { emitSettingsChanged = undefined }
    })
    render(<BodyDocument client={client} emailId="one" />)
    const initialFrame = await frame()
    expect(initialFrame).toHaveAttribute('src', expect.stringContaining('token-1'))
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    const current = await client.getSettings()
    const nextRevision = current.revision + 1
    client.getSettings.mockResolvedValue({
      ...current,
      revision: nextRevision,
      settings: {
        ...current.settings,
        appearance: { ...current.settings.appearance, foldQuotedReplies: 'never' },
      },
    })
    act(() => {
      emitSettingsChanged?.({ revision: nextRevision })
    })
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(2))
    await waitFor(() => {
      const frames = screen.getAllByTitle('邮件 HTML 正文')
      expect(frames.some((el) => el.getAttribute('src')?.includes('token-2'))).toBe(true)
    })
  })

  it('waits for updateSettings persistence instead of racing on optimistic appearance.foldQuotedReplies edits', async () => {
    const { client } = setup()
    const current = await client.getSettings()
    let resolveSave!: (snapshot: typeof current) => void
    client.updateSettings.mockImplementation(() => new Promise((resolve) => {
      resolveSave = resolve
    }))

    function Harness() {
      const updateAppearance = useUpdateAppearance(client)
      return (
        <>
          <button type="button" onClick={() => updateAppearance.mutate({ foldQuotedReplies: 'never' })}>
            disable-fold
          </button>
          <BodyDocument client={client} emailId="one" />
        </>
      )
    }

    render(<Harness />)
    const initialFrame = await frame()
    expect(initialFrame).toHaveAttribute('src', expect.stringContaining('token-1'))
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    fireEvent.click(screen.getByRole('button', { name: 'disable-fold' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledTimes(1))
    // Optimistic cache update must not fire a premature prepareBody before backend persistence finishes.
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    await act(async () => {
      resolveSave({
        ...current,
        revision: current.revision + 1,
        settings: {
          ...current.settings,
          appearance: { ...current.settings.appearance, foldQuotedReplies: 'never' },
        },
      })
    })
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(2))
    await waitFor(() => {
      const frames = screen.getAllByTitle('邮件 HTML 正文')
      expect(frames.some((el) => el.getAttribute('src')?.includes('token-2'))).toBe(true)
    })
  })

  it('preserves active translation view while re-preparing both original and translated frames when foldQuotedReplies changes', async () => {
    const { client } = setup()
    let emitSettingsChanged: ((change: { revision: number }) => void) | undefined
    client.onSettingsChanged.mockImplementation(async (listener) => {
      emitSettingsChanged = listener
      return () => { emitSettingsChanged = undefined }
    })

    render(
      <BodyDocument
        client={client}
        emailId="one"
        translated={{ target: 'zh-Hans', version: 1, showing: true, onFailed: vi.fn() }}
      />,
    )
    const originalFrame = await frame()
    const translatedFrame = await screen.findByTitle('邮件 HTML 正文（译文）')
    fireEvent.load(translatedFrame)
    expect(originalFrame).toBeInTheDocument()
    expect(translatedFrame).toBeInTheDocument()
    await waitFor(() => expect(translatedFrame.closest('[inert]')).toBeNull())
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(2))

    const current = await client.getSettings()
    const nextRevision = current.revision + 1
    client.getSettings.mockResolvedValue({
      ...current,
      revision: nextRevision,
      settings: {
        ...current.settings,
        appearance: { ...current.settings.appearance, foldQuotedReplies: 'never' },
      },
    })
    act(() => {
      emitSettingsChanged?.({ revision: nextRevision })
    })

    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(4))
    expect(client.prepareBody).toHaveBeenCalledWith('one', false, 'zh-Hans')
    const translatedFrames = screen.getAllByTitle('邮件 HTML 正文（译文）')
    expect(translatedFrames.some((el) => el.getAttribute('src')?.includes('token-3') || el.getAttribute('src')?.includes('token-4'))).toBe(true)
    // Translated container stays visible (not inert/hidden) across the generation transition.
    expect(translatedFrames[translatedFrames.length - 1].closest('[inert]')).toBeNull()
  })

  it('passes conversation=1 and folds only in Conversation view when foldQuotedReplies is conversationOnly', async () => {
    const { client } = setup()
    let emitSettingsChanged: ((change: { revision: number }) => void) | undefined
    client.onSettingsChanged.mockImplementation(async (listener) => {
      emitSettingsChanged = listener
      return () => { emitSettingsChanged = undefined }
    })

    const { rerender } = render(<BodyDocument client={client} emailId="one" inConversation />)
    const convFrame = await frame()
    expect(convFrame).toHaveAttribute('src', expect.stringContaining('conversation=1'))
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    // Switching to conversationOnly keeps Conversation view folded (same effective state -> no redundant prepare).
    const current = await client.getSettings()
    const nextRevision = current.revision + 1
    client.getSettings.mockResolvedValue({
      ...current,
      revision: nextRevision,
      settings: {
        ...current.settings,
        appearance: { ...current.settings.appearance, foldQuotedReplies: 'conversationOnly' },
      },
    })
    act(() => {
      emitSettingsChanged?.({ revision: nextRevision })
    })
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(client.prepareBody).toHaveBeenCalledTimes(1)

    // Switching from Conversation view to Single-message view under conversationOnly re-prepares without conversation=1.
    rerender(<BodyDocument client={client} emailId="one" inConversation={false} />)
    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledTimes(2))
    await waitFor(() => {
      const frames = screen.getAllByTitle('邮件 HTML 正文')
      expect(frames.some((el) => el.getAttribute('src')?.includes('token-2') && !el.getAttribute('src')?.includes('conversation=1'))).toBe(true)
    })
  })
})
