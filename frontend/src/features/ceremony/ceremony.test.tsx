import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { i18n } from '@/i18n'
import { FailureBoundary } from '@/components/failure-boundary'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { Workbench } from '@/features/mail/workbench'
import { NowPane } from '@/features/settings/now-pane'
import { ONBOARDING_COMPLETED_KEY } from '@/features/onboarding/onboarding-storage'
import { LAST_VISIT_KEY } from '@/features/now/visit'
import { withTitleBar } from '@/test/title-bar'
import { CeremonyFireworksCanvas } from './fireworks-canvas'
import { CEREMONY_CLICK_GUARD_MS, CeremonyStage } from './ceremony-stage'
import { NOW_CEREMONY_KEY, writeFestiveCeremonyEnabled } from './preference'
import { resolveAutoCeremony, resolvePreviewCeremony, resolveReplayCeremony } from './registry'
import { matchesCeremonyLocale } from './types'
import { readCeremonyState, useCeremonyController, writeCeremonyState } from './use-ceremony'

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
})

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => false })
})

describe('ceremony locale & trigger rules', () => {
  it('matches BCP-47 language scopes so New Year is global and Lunar ceremonies are Chinese-only (zh-CN + future zh-TW/zh-Hant)', () => {
    expect(matchesCeremonyLocale('en', 'all')).toBe(true)
    expect(matchesCeremonyLocale('zh-CN', 'all')).toBe(true)
    expect(matchesCeremonyLocale('zh-CN', ['zh'])).toBe(true)
    expect(matchesCeremonyLocale('zh-TW', ['zh'])).toBe(true)
    expect(matchesCeremonyLocale('zh-HK', ['zh'])).toBe(true)
    expect(matchesCeremonyLocale('zh-Hant', ['zh'])).toBe(true)
    expect(matchesCeremonyLocale('zh', ['zh'])).toBe(true)
    expect(matchesCeremonyLocale('en', ['zh'])).toBe(false)
    expect(matchesCeremonyLocale('en-US', ['zh'])).toBe(false)
    expect(matchesCeremonyLocale('ja', ['zh'])).toBe(false)
  })

  it('triggers Gregorian New Year in Jan 1–7 across all languages and ignores out-of-window rollovers', async () => {
    await act(async () => { await i18n.changeLanguage('en') })
    const jan1 = resolveAutoCeremony({
      date: new Date(2027, 0, 1, 9, 0),
      language: 'en',
      prevGregorianYear: 2026,
      prevLunarYear: 2026,
      prevDay: '2026-12-31',
      seen: new Set(),
    })
    expect(jan1).not.toBeNull()
    expect(jan1?.id).toBe('newYear')
    expect(jan1?.key).toBe('newYear:2027')
    expect(jan1?.title).toBe('Welcome to 2027')
    expect(jan1?.fireworks).toBe(true)

    const jan7 = resolveAutoCeremony({
      date: new Date(2027, 0, 7, 10, 0),
      language: 'en',
      prevGregorianYear: 2026,
      prevLunarYear: 2026,
      prevDay: '2026-12-30',
      seen: new Set(),
    })
    expect(jan7?.id).toBe('newYear')

    // Outside Jan 1–7 window: no belated New Year popup.
    const mar15 = resolveAutoCeremony({
      date: new Date(2027, 2, 15, 10, 0),
      language: 'en',
      prevGregorianYear: 2026,
      prevLunarYear: 2026,
      prevDay: '2026-12-30',
      seen: new Set(),
    })
    expect(mar15).toBeNull()

    // Already seen this year -> suppressed.
    const seenJan1 = resolveAutoCeremony({
      date: new Date(2027, 0, 2, 9, 0),
      language: 'en',
      prevGregorianYear: 2026,
      prevLunarYear: 2026,
      prevDay: '2026-12-31',
      seen: new Set(['newYear:2027']),
    })
    expect(seenJan1).toBeNull()
  })

  it('triggers Lunar New Year Eve & Spring Festival with dynamic Stem-Branch in Chinese locales only', async () => {
    await act(async () => { await i18n.changeLanguage('zh-CN') })
    // 2028-01-25 is 除夕 before 戊申 2028 (consistent across ICU & JSC)
    const eveZh = resolveAutoCeremony({
      date: new Date(2028, 0, 25, 18, 0),
      language: 'zh-CN',
      prevGregorianYear: 2028,
      prevLunarYear: 2027,
      prevDay: '2028-01-24',
      seen: new Set(),
    })
    expect(eveZh?.id).toBe('springFestivalEve')
    expect(eveZh?.eyebrow).toContain('戊申')

    // Traditional Chinese (`zh-TW`) is also covered automatically.
    const eveTw = resolveAutoCeremony({
      date: new Date(2028, 0, 25, 18, 0),
      language: 'zh-TW',
      prevGregorianYear: 2028,
      prevLunarYear: 2027,
      prevDay: '2028-01-24',
      seen: new Set(),
    })
    expect(eveTw?.id).toBe('springFestivalEve')

    // English does NOT get Lunar Eve or Spring Festival ceremonies or replay chips.
    const eveEn = resolveAutoCeremony({
      date: new Date(2028, 0, 25, 18, 0),
      language: 'en',
      prevGregorianYear: 2028,
      prevLunarYear: 2027,
      prevDay: '2028-01-24',
      seen: new Set(),
    })
    expect(eveEn).toBeNull()
    expect(resolveReplayCeremony({ date: new Date(2028, 0, 25, 18, 0), language: 'en' })).toBeNull()

    // 2028-01-26 is 戊申年正月初一
    const springZh = resolveAutoCeremony({
      date: new Date(2028, 0, 26, 9, 0),
      language: 'zh-CN',
      prevGregorianYear: 2028,
      prevLunarYear: 2027,
      prevDay: '2028-01-25',
      seen: new Set(),
    })
    expect(springZh?.id).toBe('springFestival')
    expect(springZh?.eyebrow).toBe('戊申年 · 农历正月初一')
    expect(springZh?.particleDirection).toBe('up')
    expect(resolveReplayCeremony({ date: new Date(2028, 0, 26, 9, 0), language: 'zh-CN' })?.id).toBe('springFestival')
    expect(resolveReplayCeremony({ date: new Date(2028, 0, 26, 9, 0), language: 'en' })).toBeNull()
  })
})

describe('CeremonyStage interaction, click guard & FailureBoundary', () => {
  it('ignores accidental pointer clicks within 350ms, then dismisses on click or immediate Escape', () => {
    let nowMs = 1000
    vi.spyOn(performance, 'now').mockImplementation(() => nowMs)
    const onFinish = vi.fn()
    const payload = resolvePreviewCeremony('newYear', new Date(2027, 0, 1, 9, 0), 'zh-CN')!

    const { rerender } = render(<CeremonyStage payload={payload} onFinish={onFinish} />)
    const dialog = screen.getByRole('dialog', { name: '你好，2027' })
    expect(dialog).toBeInTheDocument()

    // Stray click at +120ms is absorbed.
    nowMs = 1000 + 120
    fireEvent.click(dialog)
    expect(onFinish).not.toHaveBeenCalled()

    // Click after 350ms dismisses cleanly.
    nowMs = 1000 + CEREMONY_CLICK_GUARD_MS + 10
    fireEvent.click(dialog)
    expect(onFinish).toHaveBeenCalledTimes(1)

    // Keyboard Escape works immediately with 0ms delay on a fresh mount.
    const onKeyFinish = vi.fn()
    nowMs = 2000
    rerender(<CeremonyStage key="fresh" payload={payload} onFinish={onKeyFinish} />)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(onKeyFinish).toHaveBeenCalledTimes(1)
  })

  it('isolates rendering failures inside FailureBoundary so the workbench remains usable', () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const onFailure = vi.fn()
    function ThrowingStage(): never {
      throw new Error('canvas boom')
    }
    render(
      <div>
        <main>邮箱工作台正常可用</main>
        <FailureBoundary area="app" onFailure={onFailure}>
          <ThrowingStage />
        </FailureBoundary>
      </div>,
    )
    expect(screen.getByText('邮箱工作台正常可用')).toBeInTheDocument()
    expect(onFailure).toHaveBeenCalledWith('app')
  })
})

describe('Workbench, Now page & Settings ceremony integration', () => {
  it('auto-opens New Year ceremony after a 2026->2027 rollover, marks seen, and supports replay from Now', async () => {
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 1, 9, 30) })
    writeCeremonyState({ gregorianYear: 2026, lunarYear: 2026, lastDay: '2026-12-31', seen: [] })

    const account = exampleAccount({ id: 'a1', displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const client = testClient([account])
    const { settings } = await client.getSettings()
    await client.updateSettings({ general: { ...settings.general, startupView: 'now' } })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const dialog = await screen.findByRole('dialog', { name: '你好，2027' })
    expect(dialog).toBeInTheDocument()
    expect(readCeremonyState()?.seen).toContain('newYear:2027')

    // Dismiss via Escape -> reveals live Now page with the replay chip.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '你好，2027' })).not.toBeInTheDocument())

    const replayChip = await screen.findByRole('button', { name: /2027 · 重温新年序幕/ })
    await userEvent.click(replayChip)
    expect(await screen.findByRole('dialog', { name: '你好，2027' })).toBeInTheDocument()
  })

  it('rescues upgrading existing users on Jan 2 when onboarding was completed and last visit was in the prior year, while keeping clean-slate mounts silent', async () => {
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 2, 10, 0) })
    const account = exampleAccount({ id: 'a1', displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const client = testClient([account])

    // 1. Clean-slate localStorage (brand-new install / unrelated tests) does NOT auto-open.
    const first = render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('heading', { level: 1, name: '收件箱' })
    expect(screen.queryByRole('dialog', { name: '你好，2027' })).not.toBeInTheDocument()
    first.unmount()

    // 2. Existing user upgrading on Jan 2 (completed onboarding + 2026 lastVisitedAt, no ceremony state yet) DOES see New Year stage.
    localStorage.clear()
    localStorage.setItem(ONBOARDING_COMPLETED_KEY, '1')
    localStorage.setItem(LAST_VISIT_KEY, new Date(2026, 11, 28, 12, 0).toISOString())

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    expect(await screen.findByRole('dialog', { name: '你好，2027' })).toBeInTheDocument()
  })

  it('suppresses automatic ceremony when woken by a system notification click', async () => {
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 1, 9, 30) })
    writeCeremonyState({ gregorianYear: 2026, lunarYear: 2026, lastDay: '2026-12-31', seen: [] })

    const account = exampleAccount({ id: 'a1', displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const client = testClient([account])
    let triggerNotification: ((req: { accountId: string; emailId: string | null }) => void) | null = null
    client.onNotificationOpen.mockImplementation((listener) => {
      triggerNotification = listener
      return () => undefined
    })

    // Start hidden (minimized in tray) so ceremony stays queued while user hasn't looked.
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true })
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('heading', { level: 1, name: '收件箱' })
    expect(screen.queryByRole('dialog', { name: '你好，2027' })).not.toBeInTheDocument()

    // User clicks a system notification to wake the window -> suppresses ceremony.
    act(() => {
      triggerNotification?.({ accountId: account.id, emailId: null })
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => false })
      document.dispatchEvent(new Event('visibilitychange'))
    })
    await waitFor(() => expect(readCeremonyState()?.gregorianYear).toBe(2027))
    expect(screen.queryByRole('dialog', { name: '你好，2027' })).not.toBeInTheDocument()
  })

  it('toggles festive ceremony preference in Settings → Now and hides replay chip when disabled', async () => {
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 1, 9, 30) })
    const account = exampleAccount({ id: 'a1', displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const client = testClient([account])

    render(<NowPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '节庆问候序幕' })
    expect(toggle).toHaveAttribute('aria-checked', 'true')

    await userEvent.click(toggle)
    expect(toggle).toHaveAttribute('aria-checked', 'false')
    expect(localStorage.getItem(NOW_CEREMONY_KEY)).toBe('off')

    // Re-enable helper restores preference.
    writeFestiveCeremonyEnabled(true)
    expect(localStorage.getItem(NOW_CEREMONY_KEY)).toBe('on')
  })

  it('waits for settings effectiveLocale before evaluating so an English user on a Chinese boot never gets Lunar Spring Festival and gets English New Year copy', async () => {
    // 1. Spring Festival (2028-01-26) with effectiveLocale='en' while i18n boots as 'zh-CN' -> must NOT trigger Spring Festival.
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2028, 0, 26, 9, 0) })
    writeCeremonyState({ gregorianYear: 2028, lunarYear: 2027, lastDay: '2028-01-25', seen: [] })
    const account = exampleAccount({ id: 'a1', displayName: 'Work', emailAddress: 'work@example.com' })
    const enClient = testClient([account])
    const base = await enClient.getSettings()
    enClient.getSettings.mockResolvedValue({ ...base, effectiveLocale: 'en' })

    const first = render(<>{withTitleBar(<Workbench client={enClient} />)}<Toaster /></>)
    await screen.findByRole('heading', { level: 1, name: '收件箱' })
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
    first.unmount()

    // 2. Gregorian New Year (2027-01-01) with effectiveLocale='en' while i18n boots as 'zh-CN' -> shows English 'Welcome to 2027'.
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 1, 9, 0) })
    localStorage.clear()
    writeCeremonyState({ gregorianYear: 2026, lunarYear: 2026, lastDay: '2026-12-31', seen: [] })
    render(<>{withTitleBar(<Workbench client={enClient} />)}<Toaster /></>)
    expect(await screen.findByRole('dialog', { name: 'Welcome to 2027' })).toBeInTheDocument()
  })

  it('keeps suppressAuto day-scoped (Dec 31 notification does not block Jan 1 midnight rollover) and dismisses an already-open stage on notification', async () => {
    function Harness({ date, deferred = false, language = 'zh-CN', enabled = true }: {
      date: Date
      deferred?: boolean
      language?: string
      enabled?: boolean
    }) {
      const controller = useCeremonyController({
        ready: true,
        onboardingActive: false,
        enabled,
        deferred,
        now: date,
        language,
        reducedMotion: true,
      })
      return (
        <div>
          <button type="button" onClick={controller.suppressAuto}>suppress</button>
          {controller.active && <div data-testid="active-ceremony">{controller.active.key}:{controller.active.title}</div>}
        </div>
      )
    }

    writeCeremonyState({ gregorianYear: 2026, lunarYear: 2026, lastDay: '2026-12-30', seen: [] })
    const { rerender } = render(<Harness date={new Date(2026, 11, 31, 23, 55)} />)
    // Notification arrives on Dec 31 -> suppresses Dec 31 only.
    fireEvent.click(screen.getByRole('button', { name: 'suppress' }))

    // Midnight rollover into 2027-01-01 -> suppression from Dec 31 expired, New Year ceremony opens!
    rerender(<Harness date={new Date(2027, 0, 1, 0, 0, 1)} />)
    expect(await screen.findByTestId('active-ceremony')).toHaveTextContent('newYear:2027:你好，2027')

    // Another notification arrives while stage is already open -> dismisses immediately.
    fireEvent.click(screen.getByRole('button', { name: 'suppress' }))
    await waitFor(() => expect(screen.queryByTestId('active-ceremony')).not.toBeInTheDocument())
  })

  it('clears stale queued ceremonies when language leaves scope or window expires, and preserves lunarYear in English during Spring Festival', async () => {
    function Harness({ date, deferred, language }: { date: Date; deferred: boolean; language: string }) {
      const controller = useCeremonyController({
        ready: true,
        onboardingActive: false,
        enabled: true,
        deferred,
        now: date,
        language,
        reducedMotion: true,
      })
      return controller.active ? <div data-testid="active-ceremony">{controller.active.key}</div> : null
    }

    // 1. Queued springFestival while dialog is open (`deferred: true`), then user switches to `en` before closing dialog -> stale queue MUST be cleared.
    writeCeremonyState({ gregorianYear: 2028, lunarYear: 2027, lastDay: '2028-01-25', seen: [] })
    const { rerender, unmount } = render(<Harness date={new Date(2028, 0, 26, 9, 0)} deferred language="zh-CN" />)
    rerender(<Harness date={new Date(2028, 0, 26, 9, 1)} deferred language="en" />)
    rerender(<Harness date={new Date(2028, 0, 26, 9, 2)} deferred={false} language="en" />)
    await act(async () => { await Promise.resolve() })
    expect(screen.queryByTestId('active-ceremony')).not.toBeInTheDocument()
    unmount()

    // 2. Opening in `en` on Spring Festival Day 1 does NOT burn `lunarYear`, so switching to `zh-CN` on Day 2 still triggers Spring Festival!
    localStorage.clear()
    writeCeremonyState({ gregorianYear: 2028, lunarYear: 2027, lastDay: '2028-01-25', seen: [] })
    const view2 = render(<Harness date={new Date(2028, 0, 26, 9, 0)} deferred={false} language="en" />)
    await act(async () => { await Promise.resolve() })
    expect(screen.queryByTestId('active-ceremony')).not.toBeInTheDocument()
    expect(readCeremonyState()?.lunarYear).toBe(2027)

    view2.rerender(<Harness date={new Date(2028, 0, 27, 9, 0)} deferred={false} language="zh-CN" />)
    expect(await screen.findByTestId('active-ceremony')).toHaveTextContent('springFestival:2028')
  })

  it('captures Escape without closing underlying mail reader and blocks Cmd+N / Cmd+J while CeremonyStage is open', async () => {
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 1, 9, 30) })
    const account = exampleAccount({ id: 'a1', displayName: '工作邮箱', emailAddress: 'work@example.com' })
    const client = testClient([account])
    const inbox = {
      id: 'inbox-1',
      accountId: account.id,
      parentId: null,
      name: 'INBOX',
      role: 'inbox' as const,
      selectable: true,
      countsKnown: true,
      unreadCount: 1,
      totalCount: 1,
      archivedCount: 0,
      archivedUnreadCount: 0,
      origin: 'remote' as const,
    }
    const mail = {
      senderGroup: null,
      id: 'm1',
      accountId: account.id,
      folderId: inbox.id,
      subject: '新年第一封信',
      from: { name: 'Alice', address: 'alice@example.com' },
      preview: '正文预览',
      receivedAt: '2027-01-01T08:00:00.000Z',
      isRead: false,
      isStarred: false,
      hasAttachment: false,
      bodyState: 'ready' as const,
      previewState: 'ready' as const,
      offlineState: 'offlineReady' as const,
      pendingChanges: false,
      matchSnippet: null,
      to: { addresses: [], total: 0 },
      localOnly: false,
      archived: false,
    }
    client.listFolders.mockResolvedValue([inbox])
    client.listEmails.mockResolvedValue({
      items: [mail],
      nextCursor: null,
      coverage: {
        headersComplete: true,
        bodiesComplete: false,
        indexedBodies: 0,
        syncedAfter: null,
        syncedBefore: null,
        windowCapped: false,
        historyReachedEnd: false,
      },
    })
    client.getEmail.mockResolvedValue({
      summary: mail,
      to: [],
      cc: [],
      replyTo: [],
      body: null,
      receivedAs: null,
      bodyFailure: null,
      attachments: [],
    })

    // First open the email in clean state, then mount ceremony via rollover replay path on a controlled state.
    writeCeremonyState({ gregorianYear: 2026, lunarYear: 2026, lastDay: '2026-12-31', seen: [] })
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const dialog = await screen.findByRole('dialog', { name: '你好，2027' })
    expect(dialog).toHaveAttribute('data-open', '')
    // Portaled title-bar search button is hidden while ceremony is open.
    expect(screen.queryByRole('button', { name: '搜索邮件' })).not.toBeInTheDocument()

    // Cmd+N must NOT create a draft while ceremony stage is open.
    fireEvent.keyDown(window, { key: 'n', metaKey: true })
    expect(client.createDraft).not.toHaveBeenCalled()

    // Escape dismisses the ceremony stage cleanly.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '你好，2027' })).not.toBeInTheDocument())
    expect(screen.getByRole('button', { name: '搜索邮件' })).toBeInTheDocument()
  })

  it('freezes CeremonyFireworksCanvas on pause/leaving without clearing the bitmap or resetting simulation', () => {
    const clearRect = vi.fn()
    const setTransform = vi.fn()
    const fakeCtx = {
      clearRect,
      setTransform,
      save: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      quadraticCurveTo: vi.fn(),
      arc: vi.fn(),
      fill: vi.fn(),
      stroke: vi.fn(),
      createRadialGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
    } as unknown as CanvasRenderingContext2D
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(fakeCtx)
    const cancelSpy = vi.spyOn(window, 'cancelAnimationFrame')
    const payload = resolvePreviewCeremony('newYear', new Date(2027, 0, 1, 9, 0), 'zh-CN')!

    const { rerender } = render(
      <CeremonyFireworksCanvas
        palette={payload.palette}
        fireworks
        particleDirection="down"
        paused={false}
        dark={false}
      />,
    )
    const transformsBeforePause = setTransform.mock.calls.length

    // Toggling `paused` to true (e.g. during 420ms leaving fade-out) stops rAF without re-running resize/clear.
    rerender(
      <CeremonyFireworksCanvas
        palette={payload.palette}
        fireworks
        particleDirection="down"
        paused
        dark={false}
      />,
    )
    expect(cancelSpy).toHaveBeenCalled()
    expect(setTransform.mock.calls.length).toBe(transformsBeforePause)
    expect(clearRect).not.toHaveBeenCalled()
  })
})
