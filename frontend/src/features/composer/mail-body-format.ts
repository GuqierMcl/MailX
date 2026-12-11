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
