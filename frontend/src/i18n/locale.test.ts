import { waitFor } from '@/test/render'
import { afterEach, describe, expect, it } from 'vitest'
import { i18n } from './index'
import { applyLanguage, installCrossTabLanguageSync, systemLocale } from './locale'

describe('systemLocale detection', () => {
  it('maps Traditional Chinese, Simplified Chinese, Japanese, and fallback English tags', () => {
    expect(systemLocale(['zh-TW'])).toBe('zh-TW')
    expect(systemLocale(['zh-HK'])).toBe('zh-TW')
    expect(systemLocale(['zh-MO'])).toBe('zh-TW')
    expect(systemLocale(['zh-Hant'])).toBe('zh-TW')
    expect(systemLocale(['zh-Hant-CN'])).toBe('zh-TW')
    expect(systemLocale(['zh-Hant-TW'])).toBe('zh-TW')
    expect(systemLocale(['zh_HK.UTF-8'])).toBe('zh-TW')

    expect(systemLocale(['zh'])).toBe('zh-CN')
    expect(systemLocale(['zh-CN'])).toBe('zh-CN')
    expect(systemLocale(['zh-SG'])).toBe('zh-CN')
    expect(systemLocale(['zh-Hans-CN'])).toBe('zh-CN')
    expect(systemLocale(['zh-Hans-HK'])).toBe('zh-CN')
    expect(systemLocale(['zh-Hans-TW'])).toBe('zh-CN')

    expect(systemLocale(['ja'])).toBe('ja')
    expect(systemLocale(['ja-JP'])).toBe('ja')
    expect(systemLocale(['ja_JP.UTF-8'])).toBe('ja')

    expect(systemLocale(['en-US'])).toBe('en')
    expect(systemLocale(['fr-FR'])).toBe('en')
    expect(systemLocale(['ko-KR'])).toBe('en')
    expect(systemLocale([])).toBe('en')
  })
})

describe('cross-tab language sync', () => {
  afterEach(() => {
    localStorage.clear()
    applyLanguage('zh-CN')
  })

  it('updates i18n and document lang on mailx.language storage events and stops after cleanup', async () => {
    applyLanguage('zh-CN', 'zh-CN')
    const stop = installCrossTabLanguageSync()

    localStorage.setItem('mailx.language', JSON.stringify({ language: 'en', effectiveLocale: 'en' }))
    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.unrelated' }))
    expect(i18n.language).toBe('zh-CN')
    expect(document.documentElement.lang).toBe('zh-CN')

    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.language' }))
    expect(i18n.language).toBe('en')
    expect(document.documentElement.lang).toBe('en')

    localStorage.setItem('mailx.language', JSON.stringify({ language: 'zh-TW', effectiveLocale: 'zh-TW' }))
    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.language' }))
    await waitFor(() => expect(i18n.language).toBe('zh-TW'))
    expect(document.documentElement.lang).toBe('zh-TW')
    expect(i18n.t('common:close')).toBe('關閉')

    localStorage.setItem('mailx.language', JSON.stringify({ language: 'ja', effectiveLocale: 'ja' }))
    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.language' }))
    await waitFor(() => expect(i18n.language).toBe('ja'))
    expect(document.documentElement.lang).toBe('ja')
    expect(i18n.t('common:close')).toBe('閉じる')

    stop()
    localStorage.setItem('mailx.language', JSON.stringify({ language: 'zh-CN', effectiveLocale: 'zh-CN' }))
    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.language' }))
    expect(i18n.language).toBe('ja')
  })
})
