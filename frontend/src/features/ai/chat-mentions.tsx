import { useEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { File01Icon, FilterHorizontalIcon, Folder01Icon, Mail01Icon, Tag01Icon, UserIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { UiArea } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { cn } from '@/lib/utils'
import { mentionOptionId, type MentionCandidate, type MentionKind } from './chat-mention-utils'

const KIND_ICON = {
  contact: UserIcon,
  email: Mail01Icon,
  folder: Folder01Icon,
  draft: File01Icon,
  tag: Tag01Icon,
  rule: FilterHorizontalIcon,
} as const

function kindLabel(kind: MentionKind): string {
  switch (kind) {
    case 'contact': return t('ai:mentions.contact')
    case 'email': return t('ai:mentions.email')
    case 'folder': return t('ai:mentions.folder')
    case 'draft': return t('ai:mentions.draft')
    case 'tag': return t('ai:mentions.tag')
    case 'rule': return t('ai:mentions.rule')
  }
}

function ChatMentionsList({
  listboxId,
  items,
  activeIndex,
  onHover,
  onSelect,
}: {
  listboxId: string
  items: readonly MentionCandidate[]
  activeIndex: number
  onHover: (index: number) => void
  onSelect: (item: MentionCandidate) => void
}) {
  useTranslation()
  const activeRef = useRef<HTMLLIElement | null>(null)
  useEffect(() => {
    const el = activeRef.current
    if (el && typeof el.scrollIntoView === 'function') {
      el.scrollIntoView({ block: 'nearest' })
    }
  }, [activeIndex])

  if (items.length === 0) return null
  return (
    <div
      id={listboxId}
      role="listbox"
      aria-label={t('ai:mentions.label')}
      data-slot="chat-mentions"
      className="pointer-events-auto absolute right-0 bottom-full left-0 z-20 mb-2 overflow-hidden rounded-2xl bg-popover p-1.5 text-popover-foreground shadow-md ring-1 ring-foreground/10"
    >
      <ul className="flex max-h-60 flex-col overflow-y-auto">
        {items.map((item, index) => {
          const active = index === activeIndex
          return (
            <li
              key={item.id}
              id={mentionOptionId(listboxId, index)}
              ref={active ? activeRef : undefined}
              role="option"
              aria-selected={active}
            >
              <button
                type="button"
                tabIndex={-1}
                onMouseDown={(event) => {
                  // Keep focus on the textarea when clicking a mention item.
                  event.preventDefault()
                  onSelect(item)
                }}
                onMouseEnter={() => onHover(index)}
                className={cn(
                  'flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-sm outline-none transition-colors duration-100 motion-reduce:transition-none',
                  active ? 'bg-foreground/8 text-foreground' : 'text-foreground/90 hover:bg-foreground/5',
                )}
              >
                {item.kind === 'tag' && item.color ? (
                  <span
                    aria-hidden
                    className="size-2.5 shrink-0 rounded-full"
                    style={{ backgroundColor: item.color }}
                  />
                ) : (
                  <HugeiconsIcon
                    icon={KIND_ICON[item.kind]}
                    aria-hidden
                    className="size-3.5 shrink-0 text-muted-foreground"
                  />
                )}
                <span className="min-w-0 flex-1 truncate font-medium">{item.label}</span>
                {item.detail && (
                  <span className="max-w-44 shrink-0 truncate text-xs text-muted-foreground">
                    {item.detail}
                  </span>
                )}
                <span className="shrink-0 rounded-sm bg-muted px-1.5 py-px text-[10px] text-muted-foreground">
                  {kindLabel(item.kind)}
                </span>
              </button>
            </li>
          )
        })}
      </ul>
    </div>
  )
}

export function ChatMentionsPopover({
  listboxId,
  items,
  activeIndex,
  onHover,
  onSelect,
  onReportFailure,
  resetKey,
}: {
  listboxId: string
  items: readonly MentionCandidate[]
  activeIndex: number
  onHover: (index: number) => void
  onSelect: (item: MentionCandidate) => void
  onReportFailure?: (area: UiArea) => void
  resetKey: string
}) {
  if (items.length === 0) return null
  return (
    <FailureBoundary area="assistant" onFailure={onReportFailure} resetKey={resetKey}>
      <ChatMentionsList
        listboxId={listboxId}
        items={items}
        activeIndex={activeIndex}
        onHover={onHover}
        onSelect={onSelect}
      />
    </FailureBoundary>
  )
}
