import { afterEach, describe, expect, it, onTestFinished, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import { Toaster, toast } from '@/components/ui/toast'
import { removedByUser } from '@/features/mail/own-removals'
import { useVerificationCodes } from '@/features/mail/use-verification-codes'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { createHttpClient } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'
import { t } from '@/i18n'
import { watchPushClicks } from './web-push-notices'

const displayId = '8ae75605-add1-4207-b60d-627b98de0420'
const target = { emailId: 'mail', recognitionId: 'recognition' }
const status = { ...target, state: 'ready', code: '00aB19' }
const outcome = { emailId: target.emailId, accountId: 'account', markedRead: true, cleanup: 'disabled', deletion: null }
const success = (data: unknown) => Response.json({ ok: true, data })
const prepare = '/api/v1/rpc/instance_prepare_web_push_copy'
const lookup = '/api/v1/rpc/emails_verification_code_status'
const complete = '/api/v1/rpc/instance_complete_web_push_copy'

function setup() {
  setActiveCsrfToken('token')
  const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(true)
  const writeText = vi.fn(async () => {})
  const addEventListener = vi.fn<(name: string, listener: (event: unknown) => void) => void>()
  vi.stubGlobal('navigator', { clipboard: { writeText }, serviceWorker: { addEventListener, removeEventListener: vi.fn() } })
  const fetch = vi.fn<typeof window.fetch>(async url => {
    if (url === prepare) return success(target)
    if (url === lookup) return success(status)
    if (url === complete) return success(outcome)
    return success(null)
  })
  vi.stubGlobal('fetch', fetch)
  const client = createHttpClient()
  const stop = watchPushClicks(client, 'token')
  onTestFinished(stop)
  const send = (overrides: object = {}) => addEventListener.mock.calls[0][1]({
    origin: location.origin, source: { scriptURL: location.origin + '/mailx-push.js' }, isTrusted: true,
    data: { type: 'mailx-push-copy', displayId }, ...overrides,
  })
  return { client, fetch, focus, writeText, send, stop }
}

function Workbench({ client, hidden }: { client: MailxClient; hidden: () => void }) {
  useVerificationCodes(client, null, 'source', hidden)
  return <Toaster />
}

afterEach(() => {
  setActiveCsrfToken(null)
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  history.replaceState(null, '', '/')
})

describe('Web Push copy action', () => {
  it.each(['first', 'poll'])('includes a slow %s request in the 12 second receipt budget', async phase => {
    const { send, fetch, writeText } = setup()
    const info = vi.spyOn(toast, 'info').mockReturnValue('waiting')
    const timers = vi.useFakeTimers()
    try {
      const expiresAt = Date.now() + 60_000
      if (phase === 'poll') fetch.mockImplementationOnce(() => new Promise(resolve => {
        setTimeout(() => resolve(success({ pending: true, emailId: null, recognitionId: null, expiresAt })), 8000)
      }))
      let late!: (response: Response) => void
      fetch.mockImplementationOnce(() => new Promise(resolve => { late = resolve }))
      send()
      await timers.advanceTimersByTimeAsync(12_000)
      expect(info.mock.calls.at(-1)?.[1]?.action?.label).toBe(t('notifications:pushCopyRetry'))
      expect(fetch.mock.calls.at(-1)?.[1]?.signal?.aborted).toBe(true)
      await timers.advanceTimersByTimeAsync(2000)
      late(success(target))
      await timers.advanceTimersByTimeAsync(0)
      expect(fetch.mock.calls.every(([url]) => url === prepare)).toBe(true)
      expect(writeText).not.toHaveBeenCalled()
    } finally {
      timers.useRealTimers()
    }
  })

  it('offers a manual retry without extending the automatic wait across repeated pending replies', async () => {
    const { send, fetch, writeText } = setup()
    const info = vi.spyOn(toast, 'info').mockReturnValue('waiting')
    const timers = vi.useFakeTimers()
    try {
      const expiresAt = Date.now() + 60_000
      fetch.mockImplementation(async () => success({ pending: true, emailId: null, recognitionId: null, expiresAt }))
      send()
      await timers.advanceTimersByTimeAsync(12_000)
      expect(info.mock.calls.at(-1)?.[1]?.action?.label).toBe(t('notifications:pushCopyRetry'))
      const count = fetch.mock.calls.length
      expect(count).toBeGreaterThan(1)
      expect(count).toBeLessThanOrEqual(24)
      await timers.advanceTimersByTimeAsync(5000)
      expect(fetch).toHaveBeenCalledTimes(count)
      expect(fetch.mock.calls.every(([url]) => url === prepare)).toBe(true)
      expect(writeText).not.toHaveBeenCalled()
    } finally {
      timers.useRealTimers()
    }
  })

  it.each(['accepted', 'rejected', 'superseded', 'refocused', 'expired', 'timeout'])(
    'waits only for a pending receipt and handles %s without early access', async result => {
      const { send, fetch, writeText } = setup()
      const info = vi.spyOn(toast, 'info').mockReturnValue('waiting')
      const close = vi.spyOn(toast, 'close')
      const error = vi.spyOn(toast, 'error').mockReturnValue('error')
      const timers = vi.useFakeTimers()
      try {
        fetch.mockResolvedValueOnce(success({ pending: true, emailId: null, recognitionId: null,
          expiresAt: Date.now() + (result === 'expired' ? 100 : 60_000) }))
        if (result === 'rejected') fetch.mockResolvedValueOnce(success({ emailId: null, recognitionId: null }))
        if (result === 'timeout') fetch.mockImplementationOnce(() => new Promise(() => {}))
        send()
        await timers.advanceTimersByTimeAsync(0)
        expect(info).toHaveBeenCalledTimes(1)
        expect(fetch).toHaveBeenCalledTimes(1)
        if (result === 'superseded') document.dispatchEvent(new Event('copy'))
        if (result === 'refocused') window.dispatchEvent(new Event('blur'))
        await timers.advanceTimersByTimeAsync(12_000)
        expect(close).toHaveBeenCalledWith('waiting')
        if (result === 'timeout' || result === 'refocused') {
          expect(writeText).not.toHaveBeenCalled()
          expect(fetch.mock.calls.map(([url]) => url)).toEqual([prepare, prepare])
          if (result === 'timeout') expect(fetch.mock.calls[1][1]?.signal?.aborted).toBe(true)
          info.mock.calls[1][1]!.action!.onClick()
          await timers.advanceTimersByTimeAsync(0)
        } else if (result !== 'accepted') {
          expect(error).toHaveBeenCalledTimes(result === 'superseded' ? 0 : 1)
          expect(fetch).toHaveBeenCalledTimes(result === 'rejected' ? 2 : 1)
          expect(writeText).not.toHaveBeenCalled()
          return
        }
        expect(writeText).toHaveBeenCalledExactlyOnceWith(status.code)
        expect(fetch.mock.calls.map(([url]) => url).slice(-4)).toEqual([prepare, lookup, prepare, complete])
      } finally {
        timers.useRealTimers()
      }
    })

  it('rechecks the recognition, completes only after copying and reuses mail cleanup and undo', async () => {
    const { client, fetch, send, writeText } = setup()
    const hidden = vi.fn()
    render(<Workbench client={client} hidden={hidden} />)
    const deletion = { batchId: 'batch', undoUntil: new Date(Date.now() + 5000).toISOString(), permanent: false, skippedIds: [] }
    fetch.mockResolvedValueOnce(success(target)).mockResolvedValueOnce(success(status)).mockResolvedValueOnce(success(target))
      .mockResolvedValueOnce(success({ ...outcome, cleanup: 'queued', deletion }))
    let finish!: () => void
    writeText.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve }))
    const port = { postMessage: vi.fn() }
    send({ data: { type: 'mailx-push-copy-probe' }, ports: [port] })
    expect(port.postMessage).toHaveBeenCalledExactlyOnceWith('ready')
    send()
    await waitFor(() => expect(writeText).toHaveBeenCalledExactlyOnceWith(status.code))
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([prepare, lookup, prepare])
    expect(fetch.mock.calls[1][1]?.body).toBe(JSON.stringify({ emailId: target.emailId, allowFetch: false }))
    expect(hidden).not.toHaveBeenCalled()
    // A write already handed off to the browser can still succeed after another click.
    send({ data: { type: 'mailx-push-click', displayId: null } })
    await act(async () => finish())
    expect(fetch).toHaveBeenLastCalledWith(complete, expect.objectContaining({
      body: JSON.stringify({ displayId, recognitionId: target.recognitionId }),
    }))
    expect(hidden).toHaveBeenCalledExactlyOnceWith({ id: target.emailId })
    const mail = { id: target.emailId, folderId: 'inbox' }
    expect(removedByUser(client, mail)).toBe(true)
    fireEvent.click(await screen.findByRole('button', { name: t('mail:undo') }))
    await waitFor(() => expect(removedByUser(client, mail)).toBe(false))
    expect(fetch).toHaveBeenLastCalledWith('/api/v1/rpc/emails_undo_verification_code_delete',
      expect.objectContaining({ body: JSON.stringify({ batchId: deletion.batchId }) }))
    expect(JSON.stringify(fetch.mock.calls)).not.toContain(status.code)
  })

  it.each(['manual', 'copy', 'cut'])('cancels a delayed push before a newer %s in the same tab', async action => {
    const { client, send, fetch, writeText } = setup()
    let release!: (response: Response) => void
    fetch.mockResolvedValueOnce(success(target)).mockResolvedValueOnce(success(status))
      .mockImplementationOnce(() => new Promise(resolve => { release = resolve }))
    send()
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    if (action === 'manual') {
      fetch.mockResolvedValueOnce(success({ ...status, emailId: 'second', code: '876543' }))
        .mockResolvedValueOnce(success({ ...outcome, emailId: 'second' }))
      await client.copyVerificationCode('second', target.recognitionId)
    } else document.dispatchEvent(new Event(action))
    await act(async () => release(success(target)))
    expect(writeText.mock.calls).toEqual(action === 'manual' ? [['876543']] : [])
    expect(fetch.mock.calls.map(([url]) => url)).not.toContain(complete)
  })

  it.each(['before', 'after'])('ignores an earlier manual lookup that finishes %s the newer push', async when => {
    const { client, send, fetch, writeText } = setup()
    let releaseManual!: (response: Response) => void
    let releasePush!: (response: Response) => void
    fetch.mockImplementationOnce(() => new Promise(resolve => { releaseManual = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { releasePush = resolve }))
    const manual = client.copyVerificationCode('old', 'old-id').catch((error: unknown) => error)
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1))
    send()
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    const finishManual = () => releaseManual(success({ ...status, emailId: 'old', recognitionId: 'old-id', code: '234567' }))
    if (when === 'before') await act(async () => finishManual())
    await act(async () => releasePush(success(target)))
    if (when === 'after') await act(async () => finishManual())
    expect(await manual).toMatchObject({ name: 'AbortError' })
    expect(writeText).toHaveBeenCalledExactlyOnceWith(status.code)
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([lookup, prepare, lookup, prepare, complete])
  })

  it.each(['timeout', 'superseded'])('interrupts a stuck status lookup on %s', async reason => {
    const { send, fetch, writeText } = setup()
    const error = vi.spyOn(toast, 'error').mockReturnValue('failed')
    const timers = vi.useFakeTimers()
    try {
      fetch.mockResolvedValueOnce(success(target)).mockImplementationOnce(() => new Promise(() => {}))
      send()
      await timers.advanceTimersByTimeAsync(0)
      expect(fetch).toHaveBeenCalledTimes(2)
      const signal = fetch.mock.calls[1][1]?.signal
      if (reason === 'superseded') send({ data: { type: 'mailx-push-click', displayId: null } })
      await timers.advanceTimersByTimeAsync(15_000)
      expect(signal?.aborted).toBe(true)
      expect(error).toHaveBeenCalledTimes(reason === 'timeout' ? 1 : 0)
      expect(writeText).not.toHaveBeenCalled()
      expect(fetch).toHaveBeenCalledTimes(2)
    } finally {
      timers.useRealTimers()
    }
  })

  it('never retries a delayed clipboard rejection via the DOM after losing focus', async () => {
    const { send, writeText, fetch } = setup()
    let reject!: () => void
    writeText.mockImplementationOnce(() => new Promise<void>((_, fail) => { reject = () => fail(new Error('denied')) }))
    const fallback = vi.fn(() => true)
    const previous = Object.getOwnPropertyDescriptor(document, 'execCommand')
    Object.defineProperty(document, 'execCommand', { configurable: true, value: fallback })
    onTestFinished(() => {
      if (previous) Object.defineProperty(document, 'execCommand', previous)
      else Reflect.deleteProperty(document, 'execCommand')
    })
    send()
    await waitFor(() => expect(writeText).toHaveBeenCalledOnce())
    window.dispatchEvent(new Event('blur'))
    window.dispatchEvent(new Event('focus'))
    await act(async () => reject())
    expect(fallback).not.toHaveBeenCalled()
    expect(fetch.mock.calls.map(([url]) => url)).not.toContain(complete)
  })

  it.each([true, false])('preserves only a live undo action when the tab loses focus before confirmation (%s)', async live => {
    const { client, fetch, send, focus } = setup()
    const hidden = vi.fn()
    render(<WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
      <Workbench client={client} hidden={hidden} />
    </WebInstanceSecurityContext.Provider>)
    const deletion = { batchId: 'batch', undoUntil: new Date(Date.now() + (live ? 5000 : -1)).toISOString(), permanent: false, skippedIds: [] }
    fetch.mockResolvedValueOnce(success(target)).mockResolvedValueOnce(success(status)).mockResolvedValueOnce(success(target))
      .mockImplementationOnce(async () => {
        focus.mockReturnValue(false)
        return success({ ...outcome, cleanup: 'queued', deletion })
      })
    send()
    await waitFor(() => expect(hidden).toHaveBeenCalledOnce())
    focus.mockReturnValue(true)
    expect(!!screen.queryByRole('button', { name: t('mail:undo') })).toBe(live)
  })

  it('blocks a late push undo click even before the pending toast timer runs', async () => {
    const { client, fetch, send } = setup()
    render(<WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
      <Workbench client={client} hidden={vi.fn()} />
    </WebInstanceSecurityContext.Provider>)
    const deadline = Date.now() + 5000
    const deletion = { batchId: 'batch', undoUntil: new Date(deadline).toISOString(), permanent: false, skippedIds: [] }
    fetch.mockResolvedValueOnce(success(target)).mockResolvedValueOnce(success(status)).mockResolvedValueOnce(success(target))
      .mockResolvedValueOnce(success({ ...outcome, cleanup: 'queued', deletion }))
    send()
    const undo = await screen.findByRole('button', { name: t('mail:undo') })
    fireEvent.mouseEnter(undo)
    vi.spyOn(Date, 'now').mockReturnValue(deadline)
    fireEvent.click(undo)
    expect(fetch.mock.calls.map(([url]) => url)).not.toContain('/api/v1/rpc/emails_undo_verification_code_delete')
  })

  it('ignores synthetic actions, other origins and other scripts', async () => {
    const { send, fetch, writeText } = setup()
    send({ isTrusted: false })
    send({ origin: 'https://example.test' })
    send({ source: { scriptURL: location.origin + '/wrong.js' } })
    send({ data: { type: 'mailx-push-copy', displayId: null } })
    await Promise.resolve()
    expect(fetch).not.toHaveBeenCalled()
    expect(writeText).not.toHaveBeenCalled()
  })

  it('clears the cold-start fragment and waits for a real page click before starting the deferred write', async () => {
    history.replaceState(null, '', '/#mailx-push=copy.' + displayId)
    const { client, fetch, writeText } = setup()
    let item!: Promise<Blob>
    vi.stubGlobal('ClipboardItem', class {
      constructor(data: Record<string, Promise<Blob>>) { item = data['text/plain'] }
    })
    const write = vi.fn(async () => { await item })
    Object.assign(navigator.clipboard, { write })
    render(<Workbench client={client} hidden={vi.fn()} />)
    const button = await screen.findByRole('button', { name: t('notifications:copyVerificationCode') })
    expect(location.hash).toBe('')
    expect(fetch).toHaveBeenCalledExactlyOnceWith(prepare, expect.objectContaining({ body: JSON.stringify({ displayId }) }))
    expect(write).not.toHaveBeenCalled()
    fireEvent.click(button)
    expect(write).toHaveBeenCalledOnce()
    expect(writeText).not.toHaveBeenCalled()
    expect(await item).toMatchObject({ size: status.code.length, type: 'text/plain' })
    expect(await screen.findByText(t('mail:verificationCopied'))).toBeInTheDocument()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([prepare, prepare, lookup, prepare, complete])
    expect(document.body.textContent).not.toContain(status.code)
  })

  it('offers one retry after a denied write and never confirms an unsuccessful copy', async () => {
    const { send, writeText, fetch } = setup()
    writeText.mockRejectedValueOnce(new Error('denied'))
    const prompt = vi.spyOn(toast, 'info').mockReturnValue('prompt')
    send()
    await waitFor(() => expect(prompt).toHaveBeenCalledOnce())
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([prepare, lookup, prepare])
    const action = prompt.mock.calls[0][1]!.action!
    action.onClick()
    action.onClick()
    await waitFor(() => expect(fetch).toHaveBeenLastCalledWith(complete, expect.anything()))
    expect(writeText).toHaveBeenCalledTimes(2)
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([prepare, lookup, prepare, prepare, lookup, prepare, complete])
  })

  it('rejects a deferred clipboard item if authorization expires, and opens the message only on request', async () => {
    history.replaceState(null, '', '/#mailx-push=copy.' + displayId)
    const { client, fetch, writeText } = setup()
    const prompt = vi.spyOn(toast, 'info').mockReturnValue('prompt')
    const failure = vi.spyOn(toast, 'error').mockReturnValue('error')
    const open = vi.fn()
    onTestFinished(client.onNotificationOpen(open))
    let item!: Promise<Blob>
    vi.stubGlobal('ClipboardItem', class {
      constructor(data: Record<string, Promise<Blob>>) { item = data['text/plain'] }
    })
    const store = vi.fn()
    Object.assign(navigator.clipboard, { write: () => item.then(store) })
    await waitFor(() => expect(prompt).toHaveBeenCalledOnce())
    fetch.mockResolvedValueOnce(success({ emailId: null, recognitionId: null }))
    prompt.mock.calls[0][1]!.action!.onClick()
    await waitFor(() => expect(failure).toHaveBeenCalledOnce())
    await expect(item).rejects.toThrow()
    expect(store).not.toHaveBeenCalled()
    expect(writeText).not.toHaveBeenCalled()
    expect(open).not.toHaveBeenCalled()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([prepare, prepare])
    fetch.mockResolvedValueOnce(success({ accountId: 'account', emailId: target.emailId }))
    failure.mock.calls[0][1]!.action!.onClick()
    await waitFor(() => expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: 'account', emailId: target.emailId }))
  })

  it.each(['first', 'lookup', 'recheck', 'still blurred'])('requires a fresh click after losing focus during %s', async phase => {
    const { send, fetch, writeText, focus } = setup()
    const prompt = vi.spyOn(toast, 'info').mockReturnValue('copy')
    if (phase === 'lookup' || phase === 'recheck') fetch.mockResolvedValueOnce(success(target))
    if (phase === 'recheck') fetch.mockResolvedValueOnce(success(status))
    fetch.mockImplementationOnce(async () => {
      window.dispatchEvent(new Event('blur'))
      if (phase === 'still blurred') focus.mockReturnValue(false)
      return success(phase === 'lookup' ? status : target)
    })
    send()
    await waitFor(() => expect(prompt).toHaveBeenCalledOnce())
    expect(writeText).not.toHaveBeenCalled()
    expect(fetch.mock.calls.map(([url]) => url)).not.toContain(complete)
    focus.mockReturnValue(true)
    prompt.mock.calls[0][1]!.action!.onClick()
    await waitFor(() => expect(writeText).toHaveBeenCalledExactlyOnceWith(status.code))
    expect(fetch.mock.calls.map(([url]) => url).slice(-4)).toEqual([prepare, lookup, prepare, complete])
  })

  it.each(['stale', 'ambiguous', 'empty', 'wrong email', 'rotated recognition', 'revoked'])(
    'leaves clipboard and mail untouched if %s', async reason => {
      const { send, writeText, fetch } = setup()
      const failure = vi.spyOn(toast, 'error').mockReturnValue('error')
      const unavailable = { emailId: null, recognitionId: null }
      const result = { ...status }
      if (reason === 'ambiguous') result.state = 'ambiguous'
      if (reason === 'empty') result.code = ''
      if (reason === 'wrong email') result.emailId = 'other'
      if (reason === 'rotated recognition') result.recognitionId = 'other'
      fetch.mockResolvedValueOnce(success(reason === 'stale' ? unavailable : target)).mockResolvedValueOnce(success(result))
        .mockImplementationOnce(async () => {
          if (reason === 'revoked') window.dispatchEvent(new Event('blur'))
          return success(reason === 'revoked' ? unavailable : target)
        })
      send()
      await waitFor(() => expect(failure).toHaveBeenCalledOnce())
      expect(writeText).not.toHaveBeenCalled()
      expect(fetch.mock.calls.map(([url]) => url)).not.toContain(complete)
    })

  it('never writes on background wake and invalidates the pending button on session change', async () => {
    const { send, writeText, fetch, stop } = setup()
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    const prompt = vi.spyOn(toast, 'info').mockReturnValue('prompt')
    const close = vi.spyOn(toast, 'close').mockImplementation(() => {})
    send()
    expect(fetch).not.toHaveBeenCalled()
    visibility.mockReturnValue('visible')
    document.dispatchEvent(new Event('visibilitychange'))
    await waitFor(() => expect(prompt).toHaveBeenCalledOnce())
    setActiveCsrfToken('new')
    stop()
    expect(close).toHaveBeenCalledWith('prompt')
    prompt.mock.calls[0][1]!.action!.onClick()
    expect(fetch).toHaveBeenCalledOnce()
    expect(writeText).not.toHaveBeenCalled()
  })

  it.each(['offline', 'missing undo'])('reports a successful write separately from an unconfirmed mail update (%s)', async reason => {
    const { send, writeText, fetch } = setup()
    const failure = vi.spyOn(toast, 'error').mockReturnValue('error')
    fetch.mockResolvedValueOnce(success(target)).mockResolvedValueOnce(success(status)).mockResolvedValueOnce(success(target))
    if (reason === 'offline') fetch.mockRejectedValueOnce(new Error('offline'))
    else fetch.mockResolvedValueOnce(success({ ...outcome, cleanup: 'queued' }))
    send()
    await waitFor(() => expect(failure).toHaveBeenCalledExactlyOnceWith(t('notifications:pushCopyUnconfirmed')))
    expect(writeText).toHaveBeenCalledExactlyOnceWith(status.code)
  })
})
