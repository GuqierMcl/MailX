import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft02Icon,
  Attachment01Icon,
  Calendar03Icon,
  Cancel01Icon,
  Mail01Icon,
  Search01Icon,
  StarIcon,
} from '@hugeicons/core-free-icons'
import type { Contact, MailCategoryDef, MailTag } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { matchesTextOrPinyinInitials } from '@/lib/pinyin-match'
import { cn } from '@/lib/utils'
import { categoryDisplayName } from './category-utils'
import { dateSearchLabel, type DateSearchFilter, type MailSearchQuery, type SearchScopeMode } from './date-search'
import {
  hasActiveMailSearch,
  normalizeMailSearch,
  type AdvancedFocusField,
} from './search-operators'
import { TagDot } from './tag-badge'

const SEARCH_MAX_CHARS = 256
const DATE_PRESETS: DateSearchFilter[] = [
  { kind: 'today' },
  { kind: 'lastDays', days: 7 },
  { kind: 'lastDays', days: 30 },
]

type ContactOption = {
  id: string
  displayName: string
  address: string
  company: string
}

function sameDatePreset(a: DateSearchFilter | null, b: DateSearchFilter): boolean {
  if (!a || a.kind !== b.kind) return false
  if (a.kind === 'lastDays' && b.kind === 'lastDays') return a.days === b.days
  return true
}

function matchContactOptions(contacts: readonly Contact[], rawQuery: string): ContactOption[] {
  const q = rawQuery.trim().toLowerCase()
  if (!q) return []
  const out: ContactOption[] = []
  for (const contact of contacts) {
    const primary = contact.emails.find((email) => email.isPrimary) ?? contact.emails[0]
    if (!primary) continue
    const matched = matchesTextOrPinyinInitials(contact.displayName, q)
      || matchesTextOrPinyinInitials(contact.company, q)
      || contact.emails.some((email) => email.address.toLowerCase().includes(q))
    if (!matched) continue
    // Hide exact already-entered address so the dropdown closes cleanly after selection.
    if (primary.address.toLowerCase() === q) continue
    out.push({
      id: contact.id,
      displayName: contact.displayName,
      address: primary.address,
      company: contact.company.trim(),
    })
    if (out.length >= 5) break
  }
  return out
}

export type AdvancedSearchPanelProps = {
  draft: MailSearchQuery
  scope: string
  allScope?: string
  canSwitchScope: boolean
  scopeMode: SearchScopeMode
  onScopeModeChange: (mode: SearchScopeMode) => void
  categoriesById: ReadonlyMap<string, MailCategoryDef>
  tagsById: ReadonlyMap<string, MailTag>
  contacts: readonly Contact[]
  initialFocus?: AdvancedFocusField | null
  closeOnEscape?: boolean
  onBack: () => void
  onClose: () => void
  onOpenCalendar: (currentDraft: MailSearchQuery) => void
  onApply: (next: MailSearchQuery) => void
}

const INPUT_CLASS = 'h-8 w-full rounded-md border border-input bg-background/70 px-2.5 text-xs text-foreground outline-hidden transition-colors placeholder:text-muted-foreground/75 focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/30'
const LABEL_CLASS = 'block text-[11px] font-medium text-muted-foreground'
const CHIP_CLASS = 'inline-flex items-center gap-1 rounded-md border border-input bg-background/60 px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground aria-pressed:border-primary/40 aria-pressed:bg-primary/10 aria-pressed:font-medium aria-pressed:text-foreground'

export function AdvancedSearchPanel({
  draft,
  scope,
  allScope,
  canSwitchScope,
  scopeMode,
  onScopeModeChange,
  categoriesById,
  tagsById,
  contacts,
  initialFocus = 'from',
  closeOnEscape = false,
  onBack,
  onClose,
  onOpenCalendar,
  onApply,
}: AdvancedSearchPanelProps) {
  const { t, i18n } = useTranslation('mail')
  const locale = i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'
  const [form, setForm] = useState<MailSearchQuery>(() => normalizeMailSearch(draft))
  const [openSuggest, setOpenSuggest] = useState<'from' | 'to' | null>(null)
  const [suggestIndex, setSuggestIndex] = useState(0)

  const fromId = useId()
  const fromListId = useId()
  const toId = useId()
  const toListId = useId()
  const subjectId = useId()
  const bodyId = useId()
  const textId = useId()
  const attachmentId = useId()

  const fromRef = useRef<HTMLInputElement>(null)
  const toRef = useRef<HTMLInputElement>(null)
  const subjectRef = useRef<HTMLInputElement>(null)
  const bodyRef = useRef<HTMLInputElement>(null)
  const textRef = useRef<HTMLInputElement>(null)
  const attachmentRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    const map: Record<AdvancedFocusField, HTMLInputElement | null> = {
      from: fromRef.current,
      to: toRef.current,
      subject: subjectRef.current,
      body: bodyRef.current,
      text: textRef.current,
      attachment: attachmentRef.current,
    }
    const target = map[initialFocus ?? 'from'] ?? fromRef.current
    target?.focus()
    target?.select()
  }, [initialFocus])

  const fromSuggestions = useMemo(
    () => (openSuggest === 'from' ? matchContactOptions(contacts, form.from ?? '') : []),
    [contacts, form.from, openSuggest],
  )
  const toSuggestions = useMemo(
    () => (openSuggest === 'to' ? matchContactOptions(contacts, form.to ?? '') : []),
    [contacts, form.to, openSuggest],
  )

  const activeSuggestions = openSuggest === 'from' ? fromSuggestions : openSuggest === 'to' ? toSuggestions : []
  const clampedSuggestIndex = activeSuggestions.length > 0 ? Math.min(suggestIndex, activeSuggestions.length - 1) : 0

  const tooLong = [form.text, form.from, form.to, form.subject, form.body, form.attachment]
    .some((value) => (value?.length ?? 0) > SEARCH_MAX_CHARS)

  const hasAny = hasActiveMailSearch(form)
  const customDateActive = Boolean(form.date && !DATE_PRESETS.some((preset) => sameDatePreset(form.date, preset)))

  const applySuggestion = (field: 'from' | 'to', option: ContactOption) => {
    setForm((current) => ({ ...current, [field]: option.address }))
    setOpenSuggest(null)
    setSuggestIndex(0)
  }

  const handlePeopleKeyDown = (field: 'from' | 'to') => (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return
    const list = field === 'from' ? fromSuggestions : toSuggestions
    if (list.length === 0) return
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      setSuggestIndex((idx) => (idx + 1) % list.length)
      return
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault()
      setSuggestIndex((idx) => (idx - 1 + list.length) % list.length)
      return
    }
    if (event.key === 'Enter' && openSuggest === field) {
      const picked = list[clampedSuggestIndex]
      if (picked) {
        event.preventDefault()
        applySuggestion(field, picked)
      }
      return
    }
    if (event.key === 'Escape' && openSuggest === field) {
      event.preventDefault()
      event.stopPropagation()
      setOpenSuggest(null)
    }
  }

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    if (tooLong) return
    onApply(normalizeMailSearch({ ...form, scope: scopeMode }))
  }

  const handleReset = () => {
    setForm({ text: '', date: null, category: null })
    setOpenSuggest(null)
    fromRef.current?.focus()
  }

  const activeTags = (form.tagIds ?? [])
    .map((id) => tagsById.get(id))
    .filter((tag): tag is MailTag => Boolean(tag))

  return (
    <form
      aria-label={t('advancedSearchTitle')}
      onSubmit={handleSubmit}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return
        if (event.key !== 'Escape') return
        if (openSuggest && activeSuggestions.length > 0) {
          event.preventDefault()
          event.stopPropagation()
          setOpenSuggest(null)
          return
        }
        event.preventDefault()
        event.stopPropagation()
        if (closeOnEscape) onClose()
        else onBack()
      }}
      className="flex max-h-[min(36rem,82svh)] flex-col bg-popover text-popover-foreground"
    >
      <div className="flex items-center justify-between gap-2 border-b px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <IconButton size="icon-sm" label={t('advancedSearchBack')} onClick={onBack}>
            <HugeiconsIcon icon={ArrowLeft02Icon} />
          </IconButton>
          <span className="truncate text-sm font-medium">{t('advancedSearchTitle')}</span>
        </div>
        {canSwitchScope && (
          <div
            role="group"
            aria-label={t('searchScopeLabel')}
            className="inline-flex shrink-0 items-center rounded-md bg-muted/70 p-0.5 text-xs"
          >
            <button
              type="button"
              aria-pressed={scopeMode === 'current'}
              title={scope}
              onClick={() => onScopeModeChange('current')}
              className={cn(
                'max-w-28 truncate rounded-[5px] px-2 py-0.5 transition-colors',
                scopeMode === 'current'
                  ? 'bg-background font-medium text-foreground shadow-2xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {scope}
            </button>
            <button
              type="button"
              aria-pressed={scopeMode === 'all'}
              title={allScope}
              onClick={() => onScopeModeChange('all')}
              className={cn(
                'shrink-0 rounded-[5px] px-2 py-0.5 transition-colors',
                scopeMode === 'all'
                  ? 'bg-background font-medium text-foreground shadow-2xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {t('allMail')}
            </button>
          </div>
        )}
      </div>

      <div className="flex flex-col gap-3 overflow-y-auto px-4 py-3">
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <div className="relative space-y-1">
            <label htmlFor={fromId} className={LABEL_CLASS}>{t('advancedSearchFrom')}</label>
            <input
              ref={fromRef}
              id={fromId}
              type="text"
              role="combobox"
              aria-autocomplete="list"
              aria-expanded={openSuggest === 'from' && fromSuggestions.length > 0}
              aria-controls={openSuggest === 'from' && fromSuggestions.length > 0 ? fromListId : undefined}
              aria-activedescendant={openSuggest === 'from' && fromSuggestions.length > 0 ? `${fromListId}-opt-${clampedSuggestIndex}` : undefined}
              autoComplete="off"
              maxLength={SEARCH_MAX_CHARS}
              value={form.from ?? ''}
              placeholder={t('advancedSearchFromPlaceholder')}
              className={INPUT_CLASS}
              onFocus={() => {
                setOpenSuggest('from')
                setSuggestIndex(0)
              }}
              onBlur={() => setOpenSuggest((current) => (current === 'from' ? null : current))}
              onChange={(event) => {
                setForm((current) => ({ ...current, from: event.target.value }))
                setOpenSuggest('from')
                setSuggestIndex(0)
              }}
              onKeyDown={handlePeopleKeyDown('from')}
            />
            {openSuggest === 'from' && fromSuggestions.length > 0 && (
              <ContactSuggestionList
                listId={fromListId}
                options={fromSuggestions}
                activeIndex={clampedSuggestIndex}
                onSelect={(option) => applySuggestion('from', option)}
              />
            )}
          </div>

          <div className="relative space-y-1">
            <label htmlFor={toId} className={LABEL_CLASS}>{t('advancedSearchTo')}</label>
            <input
              ref={toRef}
              id={toId}
              type="text"
              role="combobox"
              aria-autocomplete="list"
              aria-expanded={openSuggest === 'to' && toSuggestions.length > 0}
              aria-controls={openSuggest === 'to' && toSuggestions.length > 0 ? toListId : undefined}
              aria-activedescendant={openSuggest === 'to' && toSuggestions.length > 0 ? `${toListId}-opt-${clampedSuggestIndex}` : undefined}
              autoComplete="off"
              maxLength={SEARCH_MAX_CHARS}
              value={form.to ?? ''}
              placeholder={t('advancedSearchToPlaceholder')}
              className={INPUT_CLASS}
              onFocus={() => {
                setOpenSuggest('to')
                setSuggestIndex(0)
              }}
              onBlur={() => setOpenSuggest((current) => (current === 'to' ? null : current))}
              onChange={(event) => {
                setForm((current) => ({ ...current, to: event.target.value }))
                setOpenSuggest('to')
                setSuggestIndex(0)
              }}
              onKeyDown={handlePeopleKeyDown('to')}
            />
            {openSuggest === 'to' && toSuggestions.length > 0 && (
              <ContactSuggestionList
                listId={toListId}
                options={toSuggestions}
                activeIndex={clampedSuggestIndex}
                onSelect={(option) => applySuggestion('to', option)}
              />
            )}
          </div>

          <div className="space-y-1">
            <label htmlFor={subjectId} className={LABEL_CLASS}>{t('advancedSearchSubject')}</label>
            <input
              ref={subjectRef}
              id={subjectId}
              type="text"
              autoComplete="off"
              maxLength={SEARCH_MAX_CHARS}
              value={form.subject ?? ''}
              placeholder={t('advancedSearchSubjectPlaceholder')}
              className={INPUT_CLASS}
              onChange={(event) => setForm((current) => ({ ...current, subject: event.target.value }))}
            />
          </div>

          <div className="space-y-1">
            <label htmlFor={bodyId} className={LABEL_CLASS}>{t('advancedSearchBody')}</label>
            <input
              ref={bodyRef}
              id={bodyId}
              type="text"
              autoComplete="off"
              maxLength={SEARCH_MAX_CHARS}
              value={form.body ?? ''}
              placeholder={t('advancedSearchBodyPlaceholder')}
              className={INPUT_CLASS}
              onChange={(event) => setForm((current) => ({ ...current, body: event.target.value }))}
            />
          </div>

          <div className="space-y-1">
            <label htmlFor={textId} className={LABEL_CLASS}>{t('advancedSearchKeywords')}</label>
            <input
              ref={textRef}
              id={textId}
              type="text"
              autoComplete="off"
              maxLength={SEARCH_MAX_CHARS}
              value={form.text}
              placeholder={t('advancedSearchKeywordsPlaceholder')}
              className={INPUT_CLASS}
              onChange={(event) => setForm((current) => ({ ...current, text: event.target.value }))}
            />
          </div>

          <div className="space-y-1">
            <label htmlFor={attachmentId} className={LABEL_CLASS}>{t('advancedSearchAttachment')}</label>
            <input
              ref={attachmentRef}
              id={attachmentId}
              type="text"
              autoComplete="off"
              maxLength={SEARCH_MAX_CHARS}
              value={form.attachment ?? ''}
              placeholder={t('advancedSearchAttachmentPlaceholder')}
              className={INPUT_CLASS}
              onChange={(event) => setForm((current) => ({ ...current, attachment: event.target.value }))}
            />
          </div>
        </div>

        <div className="space-y-1.5">
          <span className={LABEL_CLASS}>{t('advancedSearchDate')}</span>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              aria-pressed={!form.date}
              className={CHIP_CLASS}
              onClick={() => setForm((current) => ({ ...current, date: null }))}
            >
              {t('advancedSearchDateAny')}
            </button>
            {DATE_PRESETS.map((preset) => (
              <button
                key={dateSearchLabel(preset, locale)}
                type="button"
                aria-pressed={sameDatePreset(form.date, preset)}
                className={CHIP_CLASS}
                onClick={() => setForm((current) => ({ ...current, date: preset }))}
              >
                {dateSearchLabel(preset, locale)}
              </button>
            ))}
            <button
              type="button"
              aria-pressed={customDateActive}
              className={CHIP_CLASS}
              onClick={() => onOpenCalendar(normalizeMailSearch({ ...form, scope: scopeMode }))}
            >
              <HugeiconsIcon icon={Calendar03Icon} className="size-3.5" strokeWidth={2} />
              <span>{customDateActive && form.date ? dateSearchLabel(form.date, locale) : t('chooseSearchDate')}</span>
            </button>
          </div>
        </div>

        <div className="space-y-1.5">
          <span className={LABEL_CLASS}>{t('advancedSearchFlags')}</span>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              aria-pressed={Boolean(form.hasAttachment)}
              className={CHIP_CLASS}
              onClick={() => setForm((current) => ({ ...current, hasAttachment: !current.hasAttachment }))}
            >
              <HugeiconsIcon icon={Attachment01Icon} className="size-3.5" strokeWidth={2} />
              <span>{t('advancedSearchHasAttachment')}</span>
            </button>
            <button
              type="button"
              aria-pressed={Boolean(form.unread)}
              className={CHIP_CLASS}
              onClick={() => setForm((current) => ({ ...current, unread: !current.unread }))}
            >
              <HugeiconsIcon icon={Mail01Icon} className="size-3.5" strokeWidth={2} />
              <span>{t('advancedSearchUnread')}</span>
            </button>
            <button
              type="button"
              aria-pressed={Boolean(form.starred)}
              className={CHIP_CLASS}
              onClick={() => setForm((current) => ({ ...current, starred: !current.starred }))}
            >
              <HugeiconsIcon icon={StarIcon} className="size-3.5" strokeWidth={2} />
              <span>{t('advancedSearchStarred')}</span>
            </button>
            {form.category && (
              <span className="inline-flex items-center gap-1 rounded-md bg-muted px-2 py-1 text-xs text-foreground">
                <span>{categoryDisplayName(form.category, categoriesById)}</span>
                <button
                  type="button"
                  aria-label={t('removeSearchToken', { token: categoryDisplayName(form.category, categoriesById) })}
                  className="text-muted-foreground hover:text-foreground"
                  onClick={() => setForm((current) => ({ ...current, category: null }))}
                >
                  <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
                </button>
              </span>
            )}
            {activeTags.map((tag) => (
              <span key={tag.id} className="inline-flex items-center gap-1 rounded-md bg-muted px-2 py-1 text-xs text-foreground">
                <TagDot color={tag.color} className="size-1.5" />
                <span>{tag.name}</span>
                <button
                  type="button"
                  aria-label={t('removeSearchToken', { token: tag.name })}
                  className="text-muted-foreground hover:text-foreground"
                  onClick={() => setForm((current) => {
                    const next = (current.tagIds ?? []).filter((id) => id !== tag.id)
                    return { ...current, tagIds: next.length > 0 ? next : undefined }
                  })}
                >
                  <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
                </button>
              </span>
            ))}
          </div>
        </div>

        {tooLong && (
          <p role="alert" className="text-xs text-destructive">
            {t('advancedSearchTooLong', { max: SEARCH_MAX_CHARS })}
          </p>
        )}
      </div>

      <div className="flex items-center justify-between gap-2 border-t px-4 py-2.5">
        <Button type="button" variant="ghost" size="sm" disabled={!hasAny} onClick={handleReset}>
          {t('advancedSearchReset')}
        </Button>
        <Button type="submit" size="sm" disabled={tooLong}>
          <HugeiconsIcon icon={Search01Icon} className="size-3.5" strokeWidth={2} />
          <span>{t('advancedSearchSubmit')}</span>
        </Button>
      </div>
    </form>
  )
}

function ContactSuggestionList({
  listId,
  options,
  activeIndex,
  onSelect,
}: {
  listId: string
  options: readonly ContactOption[]
  activeIndex: number
  onSelect: (option: ContactOption) => void
}) {
  return (
    <div
      id={listId}
      role="listbox"
      className="absolute top-full right-0 left-0 z-20 mt-1 overflow-hidden rounded-md border bg-popover py-1 shadow-md"
    >
      {options.map((option, index) => (
        <button
          key={option.id}
          id={`${listId}-opt-${index}`}
          type="button"
          role="option"
          aria-selected={index === activeIndex}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onSelect(option)}
          className={cn(
            'flex w-full items-center justify-between gap-2 px-2.5 py-1.5 text-left text-xs transition-colors',
            index === activeIndex ? 'bg-accent text-accent-foreground' : 'hover:bg-muted',
          )}
        >
          <span className="truncate font-medium">{option.displayName}</span>
          <span className="max-w-[55%] truncate text-[11px] text-muted-foreground">{option.address}</span>
        </button>
      ))}
    </div>
  )
}
