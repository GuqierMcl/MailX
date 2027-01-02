import { describe, expect, it } from 'vitest'
import { resultKey, targetOrigin, templatePreview, validTemplate } from './notification-model'

describe('external notification templates', () => {
  it('renders only the synthetic count, preserving literal text and line breaks', () => {
    const template = { title: '邮件 {{count}}', text: '<b>{{count}}</b>\n"{{count}}"' }
    expect(validTemplate(template)).toBe(true)
    expect(templatePreview(template, true)).toEqual({ title: '[Test] 邮件 2', text: '<b>2</b>\n"2"' })
    for (const text of ['', ' ', '{{subject}}', '{{count}', '{{ count }}', '{{{{count}}}}', '{count}', '\0', '{{count.value}}', 'a\tb']) {
      expect(validTemplate({ ...template, text })).toBe(false)
    }
  })

  it('checks both the original template and the test prefix in UTF-8 bytes', () => {
    const title = '邮'.repeat(83)
    const text = '📬'.repeat(1024)
    expect(validTemplate({ title, text })).toBe(true)
    expect(validTemplate({ title: title + 'a', text })).toBe(false)
    expect(validTemplate({ title, text: text + 'a' })).toBe(false)
    expect(validTemplate({ title: '{{count}}'.repeat(29), text })).toBe(false)
  })

  it('shows only the normalized origin when authorizing a destination', () => {
    expect(targetOrigin('HTTP://Receiver.test:8080/path?key=sample')).toBe('http://receiver.test:8080')
    for (const address of ['ftp://receiver.test', 'http://a:b@receiver.test', 'https://', 'http://receiver.test/#key',
      'http://@receiver.test', 'https:///receiver.test', 'http://receiver.test:0']) {
      expect(targetOrigin(address)).toBe('')
    }
  })

  it('names a missing proxy password and keeps unexpected results unknown', () => {
    expect(resultKey('proxyPassword')).toBe('externalNotifications.results.proxyPassword')
    expect(resultKey('later-version')).toBe('externalNotifications.results.unknown')
  })
})
