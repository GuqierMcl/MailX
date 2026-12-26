import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffectEvent, useId, useLayoutEffect } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Search01Icon } from '@hugeicons/core-free-icons'
import type { MailCategoryDef } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { isMac } from '@/lib/host'
import { cn } from '@/lib/utils'
import { categoryDisplayName } from './category-utils'
import { dateSearchLabel, type MailSearchQuery } from './date-search'

type MailSearchProps = {
  /** The search applied to the list; empty when the list is not filtered. */
  value: MailSearchQuery
  /** What is searched, e.g. "工作邮箱 · 收件箱". */
  scope: string
  /** Label shown in the pill when searching across all mail, e.g. "全部邮件" or "工作组 · 全部邮件". */
  allScope?: string
  categoriesById?: ReadonlyMap<string, MailCategoryDef>
  onOpen: () => void
  onClear: () => void
}

const SHORTCUT = isMac ? '⌘K' : 'Ctrl K'

/** The title-bar search entry: it opens the command palette and shows the applied search. */
export function MailSearch({ value, scope, allScope, categoriesById, onOpen, onClear }: MailSearchProps) {
  const { i18n } = useTranslation()
  const descriptionId = useId()
  const dateLabel = value.date ? dateSearchLabel(value.date, i18n.resolvedLanguage ?? 'zh-CN') : ''
  const categoryLabel = value.category ? categoryDisplayName(value.category, categoriesById) : ''
  const active = Boolean(dateLabel || categoryLabel || value.text)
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

  return (
    <div className="@container relative w-full max-w-md">
      <button
        type="button"
        aria-label={t('mail:searchMail')}
        aria-describedby={active ? descriptionId : undefined}
        title={t('mail:searchTooltip')}
        aria-haspopup="dialog"
        onClick={onOpen}
        className={cn(
          'flex h-7 w-full items-center gap-2 overflow-hidden rounded-md border border-input bg-background/60 pr-7 pl-2 text-left text-xs outline-hidden transition-colors hover:bg-background focus-visible:ring-2 focus-visible:ring-ring',
          active ? 'text-foreground' : 'text-muted-foreground',
        )}
      >
        <HugeiconsIcon icon={Search01Icon} className="size-3.5 shrink-0" />
        {globalLabel && <span className="max-w-[35%] shrink-0 truncate rounded-full bg-muted px-2 text-muted-foreground">{globalLabel}</span>}
        {categoryLabel && <span className="max-w-[30%] shrink-0 truncate rounded-full bg-muted px-2 text-muted-foreground">{categoryLabel}</span>}
        {dateLabel && <span className={cn('shrink-0 truncate rounded-full bg-muted px-2 text-muted-foreground', globalLabel || categoryLabel ? 'max-w-[35%]' : 'max-w-[60%]')}>{dateLabel}</span>}
        <span className="min-w-0 flex-1 truncate">{active ? value.text : t('mail:searchIn', { scope })}</span>
        {!active && <kbd className="hidden shrink-0 font-sans text-[0.65rem] text-muted-foreground/70 @[220px]:inline">{SHORTCUT}</kbd>}
      </button>
      {active && <span id={descriptionId} className="sr-only">{[globalLabel, categoryLabel, dateLabel, value.text].filter(Boolean).join(' · ')}</span>}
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
