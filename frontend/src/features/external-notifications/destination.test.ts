import { describe, expect, it } from 'vitest'
import { clearSubmitted, destinationDraft, destinationError, destinationOrigin } from './destination'
import { templateError } from './notification-model'

const replace = (value: string) => ({ action: 'replace', value } as const)
const keep = { action: 'keep' } as const
const clear = { action: 'clear' } as const

describe('ntfy publishing', () => {
  it('requires a service root with HTTPS on the public service', () => {
    const origin = (url: string) => destinationOrigin({ kind: 'ntfy', url: replace(url), topic: keep, token: clear })
    expect(origin('https://ntfy.sh')).toBe('https://ntfy.sh')
    expect(origin('http://ntfy:8080/')).toBe('http://ntfy:8080')
    for (const value of ['http://ntfy.sh', 'http://ntfy.sh./', 'https://example.test/topic', 'https://example.test/?topic=other']) {
      expect(origin(value)).toBe('')
    }
  })

  it('validates a single non-reserved topic and clears sensitive replacements', () => {
    const ntfy = (topic: string) => ({ kind: 'ntfy' as const, url: keep, topic: replace(topic), token: replace('sample') })
    for (const topic of ['a/b', 'a,b', 'a b', '?other', '中文', 'docs', 'v1', 'metrics', 'a'.repeat(65)]) {
      expect(destinationError(ntfy(topic), 'https://ntfy.sh')).toBe('externalNotifications.invalidTopic')
    }
    expect(destinationError(ntfy('a'.repeat(64)), 'https://ntfy.sh')).toBeNull()
    expect(clearSubmitted(ntfy('work_mail-1'))).toEqual({ kind: 'ntfy', url: keep, topic: replace(''), token: replace('') })
  })
})

describe('group bot destinations', () => {
  it('restricts Feishu and WeCom to their HTTPS bot endpoints', () => {
    const feishu = (url: string) => destinationOrigin({ kind: 'feishu', url: replace(url), signingKey: clear })
    const wecom = (url: string) => destinationOrigin({ kind: 'wecom', url: replace(url) })
    const bot = 'https://open.feishu.cn/open-apis/bot/v2/hook/sample'
    const group = 'https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=sample'
    expect(feishu(bot)).toBe('https://open.feishu.cn')
    expect(wecom(group)).toBe('https://qyapi.weixin.qq.com')
    for (const value of [group, bot.replace('https', 'http'), bot + '?token=another', bot + '/more']) expect(feishu(value)).toBe('')
    for (const value of [bot, group + '&key=other', group.replace('https', 'http'), group.replace('key=', 'other=')]) expect(wecom(value)).toBe('')
  })

  it('applies the group mention and byte limits to automatic and marked messages', () => {
    for (const kind of ['feishu', 'wecom'] as const) {
      expect(templateError({ title: 'MailX', text: '@所有人' }, kind)).toBe('externalNotifications.mentions')
      expect(templateError({ title: '<at', text: 'all>' }, kind)).toBe('externalNotifications.mentions')
    }
    const title = 'M'
    const text = 'a'.repeat(2039)
    expect(templateError({ title, text }, 'wecom')).toBeNull()
    expect(templateError({ title, text: text + 'a' }, 'wecom')).toBe('externalNotifications.wecomLength')
    expect(templateError({ title, text: '{{count}}'.repeat(10) + 'a'.repeat(2017) }, 'wecom')).toBe('externalNotifications.wecomLength')
  })
})

describe('Telegram and Bark destinations', () => {
  it('accepts signed decimal IDs with up to 52 significant bits and counts Unicode characters', () => {
    const error = (chat: string) => destinationError({ kind: 'telegram', chatId: replace(chat), token: keep }, 'https://api.telegram.org')
    expect(error('-4503599627370495')).toBeNull()
    for (const id of ['-4503599627370496', '0', '01', '+1', '1.0', '1e5', 'group']) expect(error(id)).toBe('externalNotifications.invalidChat')
    const title = 'M'
    const text = 'a'.repeat(4087)
    expect(templateError({ title, text }, 'telegram')).toBeNull()
    expect(templateError({ title, text: text + 'x' }, 'telegram')).toBe('externalNotifications.telegramLength')
    expect(templateError({ title, text: '📬'.repeat(1024) }, 'telegram')).toBeNull()
  })

  it('requires a single device key and a service root, including for self-hosted HTTP', () => {
    const origin = (url: string) => destinationOrigin({ kind: 'bark', url: replace(url), deviceKey: keep })
    expect(origin('http://gateway.example.test:8080/')).toBe('http://gateway.example.test:8080')
    expect(origin('https://api.day.app/')).toBe('https://api.day.app')
    for (const url of ['http://api.day.app', 'http://api.day.app.', 'https://api.day.app/push', 'https://api.day.app?key=other']) expect(origin(url)).toBe('')
    expect(destinationError({ kind: 'bark', url: keep, deviceKey: replace('one,two') }, 'https://api.day.app')).toBe('externalNotifications.invalidDevice')
  })

  it('clears only replacements on failure and asks for all required values when stored data is unreadable', () => {
    expect(clearSubmitted({ kind: 'telegram', token: replace('sample'), chatId: keep })).toEqual({ kind: 'telegram', token: replace(''), chatId: keep })
    expect(destinationDraft('bark', { kind: 'bark', origin: '' })).toEqual({ kind: 'bark', url: replace(''), deviceKey: replace('') })
  })
})

describe('mobile payload limits', () => {
  it('counts Bark APS overhead, Go JSON escaping and both renderings', () => {
    const title = 'MailX'
    for (const [token, bytes] of [['📬', 4], ['邮', 3], ['"', 2], ['\\', 2], ['\n', 2], ['<&>', 18], ['\u2028\u2029', 12]] as const) {
      const text = token + 'x'.repeat(3973 - bytes)
      expect(templateError({ title, text }, 'bark')).toBeNull()
      expect(templateError({ title, text: text + 'x' }, 'bark')).toBe('externalNotifications.barkLength')
    }
    const text = '{{count}}'.repeat(10) + 'x'.repeat(3951)
    expect(templateError({ title, text }, 'bark')).toBe('externalNotifications.barkLength')
    expect(templateError({ title, text }, 'webhook')).toBeNull()
  })

  it('checks the serialized ntfy envelope when the topic is available', () => {
    const draft = { title: 'MailX', text: '"'.repeat(4071) + 'a' }
    expect(templateError(draft, 'ntfy', 'x')).toBeNull()
    expect(templateError(draft, 'ntfy', 'xy')).toBe('externalNotifications.ntfyLength')
    expect(templateError(draft, 'ntfy')).toBeNull()
    expect(templateError({ ...draft, text: '"'.repeat(4096) }, 'ntfy')).toBe('externalNotifications.ntfyLength')
    expect(templateError({ ...draft, text: 'x'.repeat(4096) }, 'ntfy', 'xy')).toBeNull()
  })
})
