import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffectEvent, useId, useLayoutEffect } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Search01Icon, SlidersHorizontalIcon } from '@hugeicons/core-free-icons'
import type { MailCategoryDef, MailTag } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { isMac } from '@/lib/host'
import { cn } from '@/lib/utils'
import { categoryDisplayName } from './category-utils'
import { dateSearchLabel, type MailSearchQuery } from './date-search'
import { advancedFieldLabels, hasActiveMailSearch } from './search-operators'
import { TagDot } from './tag-badge'

type MailSearchProps = {
  /** The search applied to the list; empty when the list is not filtered. */
  value: MailSearchQuery
  /** What is searched, e.g. "工作邮箱 · 收件箱". */
  scope: string
  /** Label shown in the pill when searching across all mail, e.g. "全部邮件" or "工作组 · 全部邮件". */
  allScope?: string
  categoriesById?: ReadonlyMap<string, MailCategoryDef>
  tagsById?: ReadonlyMap<string, MailTag>
  onOpen: () => void
  onOpenAdvanced?: () => void
  onClear: () => void
}

const SHORTCUT = isMac ? '⌘K' : 'Ctrl K'

type PillItem = {
  key: string
  label: string
  tagColor?: string
}

/** The title-bar search entry: it opens the command palette and shows the applied search. */
export function MailSearch({ value, scope, allScope, categoriesById, tagsById, onOpen, onOpenAdvanced, onClear }: MailSearchProps) {
  const { i18n } = useTranslation()
  const descriptionId = useId()
  const dateLabel = value.date ? dateSearchLabel(value.date, i18n.resolvedLanguage ?? 'zh-CN') : ''
  const categoryLabel = value.category ? categoryDisplayName(value.category, categoriesById) : ''
  const activeTags = (value.tagIds ?? [])
    .map((id) => tagsById?.get(id))
    .filter((tag): tag is MailTag => Boolean(tag))
  const fieldLabels = advancedFieldLabels(value)
  const active = hasActiveMailSearch(value)
  const isAllScope = active && value.scope === 'all'
  const globalLabel = isAllScope ? (allScope || t('mail:allMail')) : ''
  const handleOpen = useEffectEvent(onOpen)
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.key === 'k' || event.key === 'f') && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey) {
        event.preventDefault()
        handleOpen()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  const pills: PillItem[] = [
    ...fieldLabels.map((label, idx) => ({ key: `field:${idx}:${label}`, label })),
    ...(categoryLabel ? [{ key: `cat:${value.category}`, label: categoryLabel }] : []),
    ...activeTags.map((tag) => ({ key: `tag:${tag.id}`, label: tag.name, tagColor: tag.color })),
    ...(dateLabel ? [{ key: `date:${dateLabel}`, label: dateLabel }] : []),
  ]
  const maxVisiblePills = value.text.trim() ? 1 : 2
  const visiblePills = pills.slice(0, maxVisiblePills)
  const hiddenCount = Math.max(0, pills.length - visiblePills.length)
  const summaryText = [globalLabel, ...pills.map((pill) => pill.label), value.text.trim()].filter(Boolean).join(' · ')

  return (
    <div className="@container relative w-full max-w-md">
      <button
        type="button"
        aria-label={t('mail:searchMail')}
        aria-describedby={active ? descriptionId : undefined}
        title={active ? summaryText : t('mail:searchTooltip')}
        aria-haspopup="dialog"
        onClick={onOpen}
        className={cn(
          'flex h-7 w-full items-center gap-1.5 overflow-hidden rounded-md border border-input bg-background/60 pl-2 text-left text-xs outline-hidden transition-colors hover:bg-background focus-visible:ring-2 focus-visible:ring-ring',
          active ? 'pr-12 text-foreground' : 'pr-7 text-muted-foreground',
        )}
      >
        <HugeiconsIcon icon={Search01Icon} className="size-3.5 shrink-0" />
        {globalLabel && <span className="max-w-[30%] shrink-0 truncate rounded-full bg-muted px-2 text-muted-foreground">{globalLabel}</span>}
        {visiblePills.map((pill) => (
          <span
            key={pill.key}
            className="inline-flex max-w-[36%] shrink-0 items-center gap-1 truncate rounded-full bg-muted px-2 text-muted-foreground"
          >
            {pill.tagColor && <TagDot color={pill.tagColor} className="size-1.5" />}
            <span className="truncate">{pill.label}</span>
          </span>
        ))}
        {hiddenCount > 0 && (
          <span
            data-slot="search-overflow-pill"
            className="shrink-0 rounded-full bg-muted px-1.5 text-[11px] text-muted-foreground tabular-nums"
          >
            {t('mail:moreSearchFilters', { count: hiddenCount })}
          </span>
        )}
        <span className="min-w-0 flex-1 truncate">{active ? value.text : t('mail:searchIn', { scope })}</span>
        {!active && <kbd className="hidden shrink-0 font-sans text-[0.65rem] text-muted-foreground/70 @[220px]:inline">{SHORTCUT}</kbd>}
      </button>
      {active && <span id={descriptionId} className="sr-only">{summaryText}</span>}
      <Button
        variant="ghost"
        size="icon-xs"
        aria-label={t('mail:openAdvancedSearch')}
        title={t('mail:openAdvancedSearch')}
        aria-haspopup="dialog"
        className={cn(
          'absolute top-1/2 size-5 -translate-y-1/2 text-muted-foreground hover:text-foreground',
          active ? 'right-6' : 'right-1',
        )}
        onClick={onOpenAdvanced ?? onOpen}
      >
        <HugeiconsIcon icon={SlidersHorizontalIcon} strokeWidth={2} className="size-3.5" />
      </Button>
      {active && (
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={t('mail:clearSearch')}
          className="absolute top-1/2 right-1 size-5 -translate-y-1/2"
          onClick={onClear}
        >
          <HugeiconsIcon icon={Cancel01Icon} strokeWidth={2} />
        </Button>
      )}
    </div>
  )
}
