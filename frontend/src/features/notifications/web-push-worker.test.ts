import { describe, expect, it, vi } from 'vitest'
import script from '../../../mailx-push.js?raw'

const displayId = '8ae75605-add1-4207-b60d-627b98de0420'
const sample = { version: 1, kind: 'newMail', count: 2, displayId }
const verification = () => ({ version: 2, kind: 'verificationCode', count: 1, displayId, code: '00aB19', expiresAt: Date.now() + 60_000 })

function worker(language = 'en', maxActions?: number) {
  const handlers = new Map<string, (event: unknown) => void>()
  const showNotification = vi.fn()
  const openWindow = vi.fn()
  const matchAll = vi.fn().mockResolvedValue([])
  new Function('self', script)({
    navigator: { language }, Notification: { maxActions }, location, registration: { showNotification }, clients: { openWindow, matchAll },
    addEventListener: handlers.set.bind(handlers),
  })
  async function dispatch(name: string, props: object) {
    const waitUntil = vi.fn()
    handlers.get(name)?.({ ...props, waitUntil })
    await waitUntil.mock.calls[0]?.[0]
  }
  const push = (message: unknown) => dispatch('push', { data: { json: () => message } })
  const click = (id: string, action = '') => dispatch('notificationclick', { action, notification: { data: { displayId: id }, close: vi.fn() } })
  const clickCount = (tag: string) => dispatch('notificationclick', { notification: { tag, close: vi.fn() } })
  return { handlers, dispatch, push, click, clickCount, showNotification, openWindow, matchAll }
}

describe('background push worker', () => {
  it('announces version 2 only on the requesting port and never intercepts requests', async () => {
    const { dispatch, handlers } = worker()
    expect([...handlers.keys()]).toEqual(['message', 'push', 'notificationclick'])
    const port = { postMessage: vi.fn() }
    const data = { type: 'mailx-push-capabilities' }
    await dispatch('message', { data: { type: 'mailx-push-click' }, ports: [port] })
    await dispatch('message', { data, ports: [] })
    await dispatch('message', { data, ports: [port] })
    expect(port.postMessage).toHaveBeenCalledExactlyOnceWith({ version: 2 })
  })

  it('renders fixed v1 copy and replaces a repeated display ID', async () => {
    const { push, showNotification } = worker()
    await push(sample)
    await push(sample)
    await push({ ...sample, kind: 'test' })
    expect(showNotification.mock.calls[0]).toEqual(['MailX', {
      body: '2 new messages', tag: 'mailx-push-' + displayId, data: { displayId },
    }])
    expect(showNotification.mock.calls[1]).toEqual(showNotification.mock.calls[0])
    expect(showNotification.mock.calls[2][1].body).toBe('Background push test')
  })

  it.each([['en-US', 'Verification code: 00aB19'], ['zh-CN', '验证码：00aB19']])(
    'shows a fresh single code only in notification text (%s)', async (language, body) => {
      const { push, showNotification } = worker(language)
      await push(verification())
      expect(showNotification).toHaveBeenCalledExactlyOnceWith('MailX', {
        body, tag: 'mailx-push-' + displayId, data: { displayId },
      })
    })

  it('reduces an expired code or excessive clock skew to a count and rejects malformed v2 payloads', async () => {
    const { push, showNotification } = worker('en', 2)
    for (const change of [{ version: 1 }, { version: 3 }, { kind: 'newMail' }, { count: 2 },
      { code: '012' }, { code: '123456789' }, { code: 'abcdef' }, { code: 'A 123' }, { code: 1234 },
      { expiresAt: null }, { expiresAt: '0' }, { unexpected: 'text' }]) await push({ ...verification(), ...change })
    expect(showNotification).not.toHaveBeenCalled()
    await push({ ...verification(), expiresAt: Date.now() })
    await push({ ...verification(), expiresAt: Date.now() + 360_000 })
    expect(showNotification).toHaveBeenCalledTimes(2)
    for (const call of showNotification.mock.calls) expect(call).toEqual(['MailX', {
      body: '1 new message', tag: 'mailx-push-' + displayId, data: { displayId },
    }])
  })

  it.each([['zh-CN', '打开并复制'], ['en', 'Open and copy']])(
    'offers an action only for a fresh code and falls back when the platform rejects it (%s)', async (language, title) => {
      const { push, showNotification } = worker(language, 1)
      showNotification.mockRejectedValueOnce(new Error('Actions unavailable'))
      await push(verification())
      const options = showNotification.mock.calls[0][1]
      expect(options.actions).toEqual([{ action: 'copy', title }])
      expect(options.data).toEqual({ displayId })
      expect(showNotification.mock.calls[1][1]).toEqual({ body: options.body, tag: options.tag, data: { displayId } })
      await push({ ...sample, kind: 'verificationMail', count: 1 })
      expect(showNotification.mock.calls[2][1]).not.toHaveProperty('actions')
    })

  it('checks the deadline again after a delayed platform rejection', async () => {
    const { push, showNotification } = worker('en', 1)
    const message = verification()
    const clock = vi.spyOn(Date, 'now')
    try {
      showNotification.mockImplementationOnce(() => {
        clock.mockReturnValue(message.expiresAt)
        throw new Error('Actions unavailable')
      })
      await push(message)
      expect(showNotification.mock.calls[1][1].body).toBe('1 new message')
    } finally {
      clock.mockRestore()
    }
  })

  it('sends only the opaque ID to a ready copy handler and offers a cold-start fallback to older pages', async () => {
    const { click, openWindow, matchAll } = worker('en', 1)
    const root = { url: location.origin + '/', frameType: 'top-level', focus: vi.fn(), postMessage: vi.fn() }
    root.postMessage.mockImplementationOnce(({ type }, [port]) => {
      if (type === 'mailx-push-copy-probe') port.postMessage('ready')
    })
    matchAll.mockResolvedValueOnce([root])
    await click(displayId, 'copy')
    expect(root.focus).toHaveBeenCalledOnce()
    expect(root.postMessage).toHaveBeenLastCalledWith({ type: 'mailx-push-copy', displayId })
    expect(openWindow).not.toHaveBeenCalled()
    root.postMessage.mockImplementationOnce(({ type }, [port]) => {
      if (type === 'mailx-push-probe') port.postMessage('ready')
    })
    matchAll.mockResolvedValueOnce([root])
    await click(displayId, 'copy')
    expect(root.focus).toHaveBeenCalledOnce()
    expect(openWindow).toHaveBeenCalledExactlyOnceWith('/#mailx-push=copy.' + displayId)
  })

  it('localizes Chinese verification and test notices without displaying a value', async () => {
    const { push, showNotification } = worker('zh-CN')
    await push(sample)
    await push({ ...sample, kind: 'verificationMail' })
    await push({ ...sample, kind: 'test' })
    expect(showNotification.mock.calls.map(([, options]) => options.body)).toEqual([
      '2 封新邮件', '2 封新邮件，有验证码邮件', '后台推送测试',
    ])
  })

  it('drops malformed or extended payloads and does not navigate to arbitrary destinations', async () => {
    const { push, click, showNotification, openWindow } = worker()
    for (const change of [{ version: 2 }, { count: 0 }, { count: 501 }, { count: 0.1 }, { kind: 'other' },
      { displayId: 'https://example.test' }, { subject: 'private' }]) await push({ ...sample, ...change })
    await click('https://example.test')
    expect(showNotification).not.toHaveBeenCalled()
    expect(openWindow).not.toHaveBeenCalled()
  })

  it('focuses only the root workspace and opens a fixed path on cold start', async () => {
    const { click, matchAll, openWindow } = worker()
    const root = { url: location.origin + '/', frameType: 'top-level', focus: vi.fn(), postMessage: vi.fn() }
    matchAll.mockResolvedValueOnce([{ ...root, url: 'https://example.test/' }, { ...root, frameType: 'nested' },
      { ...root, url: location.origin + '/api' }])
    await click(displayId)
    expect(openWindow).toHaveBeenCalledExactlyOnceWith('/#mailx-push=' + displayId)
    const legacy = { ...root, focus: vi.fn(), postMessage: vi.fn() }
    root.postMessage.mockImplementationOnce((_, [port]) => port.postMessage('ready'))
    matchAll.mockResolvedValueOnce([legacy, root])
    await click(displayId)
    expect(legacy.focus).not.toHaveBeenCalled()
    expect(root.focus).toHaveBeenCalledOnce()
    expect(root.postMessage).toHaveBeenLastCalledWith({ type: 'mailx-push-click', displayId })
    expect(openWindow).toHaveBeenCalledOnce()
    matchAll.mockResolvedValueOnce([legacy])
    await click(displayId)
    expect(openWindow).toHaveBeenCalledTimes(2)
  })

  it('opens the inbox for a count-only notification without resolving or forwarding its tag', async () => {
    const { clickCount, matchAll, openWindow } = worker()
    await clickCount('mailx-test')
    await clickCount('mailx-push-https://example.test')
    expect(matchAll).not.toHaveBeenCalled()

    const tag = 'mailx-push-' + displayId
    await clickCount(tag)
    expect(openWindow).toHaveBeenCalledExactlyOnceWith('/#mailx-push=inbox')

    const root = { url: location.origin + '/', frameType: 'top-level', focus: vi.fn(), postMessage: vi.fn() }
    root.postMessage.mockImplementationOnce(({ type }, [port]) => {
      if (type === 'mailx-push-inbox-probe') port.postMessage('ready')
    })
    matchAll.mockResolvedValueOnce([root])
    await clickCount(tag)
    expect(root.focus).toHaveBeenCalledOnce()
    expect(root.postMessage).toHaveBeenLastCalledWith({ type: 'mailx-push-click', displayId: null })
    expect(openWindow).toHaveBeenCalledOnce()
  })
})
