import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon } from '@hugeicons/core-free-icons'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { MailTag, TagIndicatorStyle } from '@/generated/accounts'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { resolveOrderedTags, tagColorStyle } from './tag-utils'

export function TagDot({ color, className }: { color: string; className?: string }) {
  return (
    <span
      aria-hidden="true"
      style={tagColorStyle(color)}
      className={cn('mail-tag-dot inline-block size-2 shrink-0 rounded-full', className)}
    />
  )
}

const MAX_ROW_DOTS = 4

/**
 * Fixed-height single-line tag indicator for EmailCard subject rows:
 * - `dotAndName`: 1 borderless light-tinted micro-pill + `+N`
 * - `dotOnly`: up to 4 side-by-side colored dots + `+N`
 * - `hidden`: omitted from mail lists (still shown in the reading pane)
 * Never changes virtualizer row height. Hides `activeTagId` inside that tag's own view.
 */
export function EmailRowTags({
  tagIds,
  tagsById,
  activeTagId = null,
  style = 'dotAndName',
}: {
  tagIds?: readonly string[]
  tagsById?: ReadonlyMap<string, MailTag>
  activeTagId?: string | null
  style?: TagIndicatorStyle
}) {
  if (style === 'hidden') return null
  const allTags = resolveOrderedTags(tagIds, tagsById)
  const visible = activeTagId ? allTags.filter((tag) => tag.id !== activeTagId) : allTags
  if (visible.length === 0) return null
  const summaryLabel = allTags.map((tag) => tag.name).join(' · ')

  const content = style === 'dotOnly'
    ? (
      <span
        data-slot="email-row-tags"
        data-style="dotOnly"
        role="img"
        aria-label={summaryLabel}
        className="inline-flex shrink-0 items-center gap-1 leading-none"
      >
        {visible.slice(0, MAX_ROW_DOTS).map((tag) => (
          <TagDot key={tag.id} color={tag.color} className="size-2" />
        ))}
        {visible.length > MAX_ROW_DOTS && (
          <span
            data-slot="email-row-tag-overflow"
            className="inline-flex h-4 items-center rounded-sm bg-foreground/6 px-1 text-[10px] font-medium text-muted-foreground tabular-nums leading-none"
          >
            +{visible.length - MAX_ROW_DOTS}
          </span>
        )}
      </span>
    )
    : (() => {
      const primary = visible[0]
      const overflow = visible.length - 1
      return (
        <span data-slot="email-row-tags" data-style="dotAndName" className="inline-flex shrink-0 items-center gap-1 leading-none">
          <span
            data-slot="email-row-tag-pill"
            style={tagColorStyle(primary.color)}
            className="mail-tag-pill inline-flex h-4 max-w-24 items-center gap-1 rounded-sm px-1.5 text-[11px] font-medium leading-none"
          >
            <TagDot color={primary.color} className="size-1.5" />
            <span className="truncate">{primary.name}</span>
          </span>
          {overflow > 0 && (
            <span
              data-slot="email-row-tag-overflow"
              role="img"
              aria-label={visible.slice(1).map((tag) => tag.name).join(' · ')}
              className="inline-flex h-4 items-center rounded-sm bg-foreground/6 px-1 text-[10px] font-medium text-muted-foreground tabular-nums leading-none"
            >
              +{overflow}
            </span>
          )}
        </span>
      )
    })()

  return (
    <Tooltip>
      <TooltipTrigger render={content} />
      <TooltipContent>{summaryLabel}</TooltipContent>
    </Tooltip>
  )
}

/**
 * Full tag chip strip rendered below the subject in EmailView and ConversationView.
 * Returns null when the email carries no tags so untagged mail uses zero extra space.
 */
export function ReaderTagChips({
  tagIds,
  tagsById,
  onSelectTag,
  onRemoveTag,
  busy = false,
  className,
}: {
  tagIds?: readonly string[]
  tagsById?: ReadonlyMap<string, MailTag>
  onSelectTag?: (tagId: string) => void
  onRemoveTag?: (tagId: string) => void
  busy?: boolean
  className?: string
}) {
  useTranslation()
  const resolved = resolveOrderedTags(tagIds, tagsById)
  if (resolved.length === 0) return null

  return (
    <div data-slot="reader-tag-chips" className={cn('flex flex-wrap items-center gap-1.5', className)}>
      {resolved.map((tag) => (
        <span
          key={tag.id}
          data-slot="reader-tag-chip"
          style={tagColorStyle(tag.color)}
          className="mail-tag-pill inline-flex max-w-44 items-center gap-1 rounded-md py-0.5 pr-1 pl-2 text-xs font-medium"
        >
          <TagDot color={tag.color} className="size-1.5" />
          {onSelectTag ? (
            <button
              type="button"
              onClick={() => onSelectTag(tag.id)}
              className="truncate outline-none hover:underline focus-visible:underline"
              title={tag.name}
            >
              {tag.name}
            </button>
          ) : (
            <span className="truncate" title={tag.name}>{tag.name}</span>
          )}
          {onRemoveTag && (
            <button
              type="button"
              disabled={busy}
              aria-label={t('mail:removeTagName', { name: tag.name })}
              onClick={() => onRemoveTag(tag.id)}
              className="ml-0.5 flex size-4 shrink-0 items-center justify-center rounded-sm opacity-70 outline-none transition-opacity hover:bg-foreground/10 hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-40"
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-3" aria-hidden="true" />
            </button>
          )}
        </span>
      ))}
    </div>
  )
}
