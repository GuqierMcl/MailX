import { t } from '@/i18n'
import type { TemplateVariable } from '@/generated/accounts'

/** The variables in menu order, grouped as the menu shows them (sending.md section 17.11). */
export const VARIABLE_GROUPS: readonly { readonly id: 'recipient' | 'me' | 'original' | 'date'; readonly keys: readonly TemplateVariable[] }[] = [
  { id: 'recipient', keys: ['recipientName', 'recipientEmail'] },
  { id: 'me', keys: ['myName', 'myEmail'] },
  { id: 'original', keys: ['originalSender', 'originalSubject', 'originalDate'] },
  { id: 'date', keys: ['today'] },
]

/** Plain-text subjects only take values known when new mail starts; the core enforces the same set. */
export const SUBJECT_VARIABLES: readonly TemplateVariable[] = ['today', 'myName', 'myEmail']

const KEYS: ReadonlySet<string> = new Set(VARIABLE_GROUPS.flatMap((group) => group.keys))

/** Values that follow the recipients or the sender; the core fills them again when either changes. */
export const REFRESH_VARIABLES: readonly TemplateVariable[] = ['recipientName', 'recipientEmail', 'myName', 'myEmail']

export function isTemplateVariable(value: unknown): value is TemplateVariable {
  return typeof value === 'string' && KEYS.has(value)
}

export function isRefreshVariable(value: unknown): value is TemplateVariable {
  return isTemplateVariable(value) && REFRESH_VARIABLES.includes(value)
}

export function variableLabel(key: TemplateVariable): string {
  return t(`composer:variable.name.${key}`)
}

export function variableGroupLabel(id: (typeof VARIABLE_GROUPS)[number]['id']): string {
  return t(`composer:variable.group.${id}`)
}

/** `YYYY-MM-DD` in local time, as the core writes it. */
export function localDate(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}

/** A sample value shown beside each menu item, so the user sees what goes in. */
export function variableExample(key: TemplateVariable): string {
  if (key === 'today') return localDate(new Date())
  return t(`composer:variable.example.${key}`)
}

/** At most this many characters, one line; the core trims the same way. */
export const MAX_FALLBACK_CHARS = 100

export function cleanFallback(value: string): string {
  // eslint-disable-next-line no-control-regex
  return Array.from(value.replace(/[\u0000-\u001f\u007f-\u009f]/g, '')).slice(0, MAX_FALLBACK_CHARS).join('').trim()
}

/**
 * The subject a template stores (`{{today}}`) shown in the user's words (`{今天日期}`) and back. Unknown names stay
 * as typed; only subject variables are converted.
 */
export function subjectForDisplay(stored: string): string {
  return stored.replace(/\{\{\s*([A-Za-z]+)\s*\}\}/g, (whole, key: string) => (
    isTemplateVariable(key) && SUBJECT_VARIABLES.includes(key) ? `{${variableLabel(key)}}` : whole
  ))
}

export function subjectForStorage(display: string): string {
  const byLabel = new Map(SUBJECT_VARIABLES.map((key) => [variableLabel(key), key]))
  return display.replace(/\{([^{}]+)\}/g, (whole, label: string) => {
    const key = byLabel.get(label.trim())
    return key ? `{{${key}}}` : whole
  })
}

/** One-line text for lists: variables as `[名称]`, everything else as it reads. */
export function templatePreviewText(html: string): string {
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('span[data-mailx-var]').forEach((node) => {
    const key = node.getAttribute('data-mailx-var')
    node.replaceWith(`[${isTemplateVariable(key) ? variableLabel(key) : node.textContent ?? ''}]`)
  })
  template.content.querySelectorAll('p,li,h1,h2,h3,br').forEach((node) => node.after(' '))
  return (template.content.textContent ?? '').replace(/\s+/g, ' ').trim()
}

/** How many variables in a draft body still wait for a value, outside the signature and the quote. */
export function pendingVariableCount(html: string): number {
  const template = document.createElement('template')
  template.innerHTML = html
  return Array.from(template.content.querySelectorAll('span[data-mailx-var]'))
    .filter((node) => !node.hasAttribute('data-mailx-value') && !node.closest('div[data-mailx-signature], blockquote')).length
}
