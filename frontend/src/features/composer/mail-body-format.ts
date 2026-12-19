import { t } from '@/i18n'
/** Storage names shared by the editor, toolbar and browser preview client. */
export const MAIL_COLORS = [
  { name: 'gray', get label() { return t('composer:color.gray') } },
  { name: 'red', get label() { return t('composer:color.red') } },
  { name: 'orange', get label() { return t('composer:color.orange') } },
  { name: 'yellow', get label() { return t('composer:color.yellow') } },
  { name: 'green', get label() { return t('composer:color.green') } },
  { name: 'blue', get label() { return t('composer:color.blue') } },
  { name: 'purple', get label() { return t('composer:color.purple') } },
  { name: 'pink', get label() { return t('composer:color.pink') } },
] as const

export const MAIL_HIGHLIGHTS = [
  { name: 'gray', get label() { return t('composer:color.gray') } },
  { name: 'red', get label() { return t('composer:color.red') } },
  { name: 'yellow', get label() { return t('composer:color.yellow') } },
  { name: 'green', get label() { return t('composer:color.green') } },
  { name: 'blue', get label() { return t('composer:color.blue') } },
] as const

/** Cross-platform email-safe font stacks; storage keeps the short key only. */
export const MAIL_FONTS = [
  { name: 'sans', get label() { return t('composer:font.sans') } },
  { name: 'serif', get label() { return t('composer:font.serif') } },
  { name: 'kai', get label() { return t('composer:font.kai') } },
  { name: 'mono', get label() { return t('composer:font.mono') } },
  { name: 'arial', get label() { return t('composer:font.arial') } },
  { name: 'georgia', get label() { return t('composer:font.georgia') } },
  { name: 'times', get label() { return t('composer:font.times') } },
  { name: 'verdana', get label() { return t('composer:font.verdana') } },
] as const

/** Fixed pixel sizes for inline runs; default body (14px) has no stored attribute. */
export const MAIL_FONT_SIZES = [
  { name: '12', label: '12px' },
  { name: '14', label: '14px' },
  { name: '16', label: '16px' },
  { name: '18', label: '18px' },
  { name: '20', label: '20px' },
  { name: '24', label: '24px' },
  { name: '28', label: '28px' },
] as const

export type MailColor = (typeof MAIL_COLORS)[number]['name']
export type MailHighlight = (typeof MAIL_HIGHLIGHTS)[number]['name']
export type MailFont = (typeof MAIL_FONTS)[number]['name']
export type MailFontSize = (typeof MAIL_FONT_SIZES)[number]['name']
export type MailTextAlign = 'left' | 'center' | 'right'
export type MailStoredTextAlign = Exclude<MailTextAlign, 'left'>
export const MAIL_MAX_INDENT = 6
export type MailIndent = 1 | 2 | 3 | 4 | 5 | 6

/**
 * First-line paragraph indent (`text-indent: 2em`), stored as `data-first-indent="1"`.
 * One level only: a paragraph starts two characters in, the way Chinese body text does.
 */
export const MAIL_FIRST_INDENT = '1'
export type MailFirstIndent = typeof MAIL_FIRST_INDENT

export function isMailColor(value: unknown): value is MailColor {
  return MAIL_COLORS.some((color) => color.name === value)
}

export function isMailHighlight(value: unknown): value is MailHighlight {
  return MAIL_HIGHLIGHTS.some((color) => color.name === value)
}

export function isMailFont(value: unknown): value is MailFont {
  return MAIL_FONTS.some((font) => font.name === value)
}

export function isMailFontSize(value: unknown): value is MailFontSize {
  return MAIL_FONT_SIZES.some((size) => size.name === value)
}

/** Left alignment is represented by the absence of a stored attribute. */
export function isMailTextAlign(value: unknown): value is MailStoredTextAlign {
  return value === 'center' || value === 'right'
}

export function isMailIndent(value: unknown): value is MailIndent {
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= MAIL_MAX_INDENT
}

export function parseMailIndent(value: unknown): MailIndent | null {
  if (isMailIndent(value)) return value
  if (typeof value === 'string' && /^[1-6]$/.test(value)) return Number(value) as MailIndent
  return null
}

export function isMailFirstIndent(value: unknown): value is MailFirstIndent {
  return value === MAIL_FIRST_INDENT
}

/** A horizontal rule's colour as `#rrggbb`; hex and `rgb()`/`rgba()` are accepted, anything else is dropped. */
export function normalizeMailRuleColor(value: string | null | undefined): string | null {
  const text = (value ?? '').trim().toLowerCase()
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/.exec(text)
  if (hex) return `#${hex[1].length === 3 ? [...hex[1]].map((character) => character + character).join('') : hex[1]}`
  const rgb = /^rgba?\(\s*(\d{1,3})[\s,]+(\d{1,3})[\s,]+(\d{1,3})(?:\s*[,/]\s*[\d.]+%?)?\s*\)$/.exec(text)
  if (!rgb) return null
  const channels = rgb.slice(1, 4).map(Number)
  if (channels.some((channel) => channel > 255)) return null
  return `#${channels.map((channel) => channel.toString(16).padStart(2, '0')).join('')}`
}

/** A horizontal rule's length: 1–4096 px (a bare number counts as pixels) or 1–100 %. */
export function normalizeMailRuleWidth(value: string | null | undefined): string | null {
  const text = (value ?? '').trim().toLowerCase()
  const percent = /^(\d+)%$/.exec(text)
  if (percent) {
    const number = Number(percent[1])
    return number >= 1 && number <= 100 ? `${number}%` : null
  }
  const pixels = /^(\d+)(?:px)?$/.exec(text)
  if (!pixels) return null
  const number = Number(pixels[1])
  return number >= 1 && number <= 4096 ? `${number}px` : null
}

/** A horizontal rule's thickness: 1–10 px (a bare number counts as pixels). */
export function normalizeMailRuleHeight(value: string | null | undefined): string | null {
  const text = (value ?? '').trim().toLowerCase()
  const pixels = /^(\d+)(?:px)?$/.exec(text)
  if (!pixels) return null
  const number = Number(pixels[1])
  return number >= 1 && number <= 10 ? `${number}px` : null
}
