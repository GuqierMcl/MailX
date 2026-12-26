import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Clock01Icon,
  MailReply01Icon,
  Notification01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type { ReminderItem, WeekStartsOn } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { SnoozePopover } from '@/features/mail/snooze-picker'
import { relativeTime } from '@/features/now/relative-time'
import { useMinuteClock } from '@/features/now/visit'
import { t } from '@/i18n'

type RemindersTitleButtonProps = {
  items: readonly ReminderItem[]
  open: boolean
  onOpenChange: (open: boolean) => void
  weekStartsOn?: WeekStartsOn
  busy?: boolean
  onOpenItem: (item: ReminderItem) => void
  onFollowUp: (item: ReminderItem) => void
  onSnooze: (item: ReminderItem, until: Date) => void
  onDismiss: (items: readonly ReminderItem[]) => void
  onOpenAllRemindersView: () => void
}

function counterpartLabel(item: ReminderItem): string {
  const base = item.counterpart.name?.trim() || item.counterpart.address.trim()
  if (!base) return ''
  return item.additionalRecipients && item.additionalRecipients > 0
    ? `${base} +${item.additionalRecipients}`
    : base
}

/**
 * Dynamic Titlebar capsule that stays completely hidden when 0 reminders are due
 * and persists in warm amber while any due Snooze or overdue Watch-for-Reply
 * reminder awaits action.
 */
export function RemindersTitleButton({
  items,
  open,
  onOpenChange,
  weekStartsOn = 'monday',
  busy = false,
  onOpenItem,
  onFollowUp,
  onSnooze,
  onDismiss,
  onOpenAllRemindersView,
}: RemindersTitleButtonProps) {
  const { i18n } = useTranslation()
  const now = useMinuteClock()
  const count = items.length
  const [lastCount, setLastCount] = useState(count)
  if (count > 0 && count !== lastCount) {
    setLastCount(count)
  }
  const visible = count > 0
  const displayCount = visible ? count : lastCount
  const label = t('mail:remindersTitleButton', { count: displayCount })

  return (
    <TitleBarActions
      side="trailing"
      order={-2}
      visible={visible}
      overflow={{
        id: 'reminders',
        priority: 5,
        label,
        icon: <HugeiconsIcon icon={Notification01Icon} strokeWidth={2} className="text-amber-600 dark:text-amber-400" />,
        dot: 'bg-amber-500',
        dotSeverity: 'warning',
        onSelect: () => onOpenChange(true),
      }}
    >
      <Popover open={open && visible} onOpenChange={onOpenChange}>
        <Tooltip>
          <TooltipTrigger
            render={
              <PopoverTrigger
                render={
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    data-slot="reminders-title-button"
                    aria-label={label}
                    className="h-7 gap-1.5 rounded-full bg-amber-500/12 px-2.5 text-xs font-medium text-amber-700 hover:bg-amber-500/18 dark:bg-amber-400/15 dark:text-amber-300 dark:hover:bg-amber-400/22"
                  />
                }
              />
            }
          >
            <HugeiconsIcon icon={Notification01Icon} className="size-3.5 shrink-0" aria-hidden="true" />
            <span className="tabular-nums">{t('mail:remindersTitleShort', { count: displayCount })}</span>
          </TooltipTrigger>
          <TooltipContent side="bottom">{label}</TooltipContent>
        </Tooltip>

        <PopoverContent align="end" className="w-96 gap-2 p-2.5">
          <div className="flex items-center justify-between gap-2 px-1">
            <span className="text-xs font-medium text-foreground">
              {t('mail:remindersPopoverTitle', { count })}
            </span>
            {count >= 2 && (
              <Button
                type="button"
                variant="ghost"
                size="xs"
                disabled={busy}
                onClick={() => onDismiss(items)}
              >
                {t('mail:remindersDismissAll')}
              </Button>
            )}
          </div>

          <ul
            data-slot="reminders-popover-list"
            className="flex max-h-80 flex-col gap-1 overflow-y-auto"
          >
            {items.map((item) => {
              const isWatch = item.kind === 'watchReply'
              const subject = item.subject.trim() || t('mail:noSubject')
              const person = counterpartLabel(item)
              const when = relativeTime(item.dueAt, i18n.language, now)
              return (
                <li
                  key={item.id}
                  className="flex flex-col gap-1.5 rounded-lg bg-muted/50 px-2.5 py-2 transition-colors hover:bg-muted"
                >
                  <button
                    type="button"
                    className="flex w-full items-start gap-2 text-left outline-none"
                    onClick={() => {
                      onOpenChange(false)
                      onOpenItem(item)
                    }}
                  >
                    <HugeiconsIcon
                      icon={isWatch ? MailReply01Icon : Clock01Icon}
                      className="mt-0.5 size-3.5 shrink-0 text-amber-600 dark:text-amber-400"
                      aria-hidden="true"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate text-[11px] font-medium text-amber-700 dark:text-amber-300">
                          {isWatch ? t('mail:watchReplyDueBadge') : t('mail:snoozeAwakenedBadge')}
                          {person ? ` · ${person}` : ''}
                        </span>
                        {when && (
                          <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">
                            {when}
                          </span>
                        )}
                      </div>
                      <p className="truncate text-xs text-foreground">{subject}</p>
                    </div>
                  </button>

                  <div className="flex items-center justify-end gap-1">
                    {isWatch ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="xs"
                        disabled={busy}
                        onClick={() => {
                          onOpenChange(false)
                          onFollowUp(item)
                        }}
                      >
                        {t('mail:watchReplyFollowUp')}
                      </Button>
                    ) : (
                      <Button
                        type="button"
                        variant="secondary"
                        size="xs"
                        disabled={busy}
                        onClick={() => {
                          onOpenChange(false)
                          onOpenItem(item)
                        }}
                      >
                        {t('mail:openMessage')}
                      </Button>
                    )}
                    <SnoozePopover
                      weekStartsOn={weekStartsOn}
                      disabled={busy}
                      onPick={(until) => onSnooze(item, until)}
                      trigger={(
                        <Button type="button" variant="ghost" size="xs" disabled={busy}>
                          {t('mail:reminderSnoozeAgain')}
                        </Button>
                      )}
                    />
                    <Button
                      type="button"
                      variant="ghost"
                      size="xs"
                      disabled={busy}
                      onClick={() => onDismiss([item])}
                    >
                      <HugeiconsIcon icon={Tick02Icon} className="size-3" aria-hidden="true" />
                      <span>{isWatch ? t('mail:watchReplyEnd') : t('mail:reminderAcknowledge')}</span>
                    </Button>
                  </div>
                </li>
              )
            })}
          </ul>

          <div className="flex justify-end pt-0.5">
            <Button
              type="button"
              variant="ghost"
              size="xs"
              className="text-muted-foreground"
              onClick={() => {
                onOpenChange(false)
                onOpenAllRemindersView()
              }}
            >
              {t('mail:remindersOpenFullView')}
            </Button>
          </div>
        </PopoverContent>
      </Popover>
    </TitleBarActions>
  )
}
