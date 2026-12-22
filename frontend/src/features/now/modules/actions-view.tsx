import { useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Calendar03Icon, Cancel01Icon, TaskDaily01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorDetail } from '@/i18n/errors'
import type { DetectedActionItem, OverviewActionItem } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import { AiMark } from '@/features/ai/ai-mark'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { ActionItemDialog } from '@/features/mail/action-items/action-item-dialog'
import { displayName } from '@/features/mail/format'
import { mailKeys } from '@/lib/query-client'
import type { NowRenderEnv } from './types'

function formatItemTime(item: DetectedActionItem, language: string): string | null {
  if (!item.startAt) return null
  if (item.allDay || item.startAt.length <= 10) {
    const date = item.startAt.slice(0, 10)
    const parsed = new Date(`${date}T00:00:00`)
    if (Number.isNaN(parsed.getTime())) return date
    return `${new Intl.DateTimeFormat(language, { month: 'short', day: 'numeric' }).format(parsed)} · ${t('now:actionAllDay')}`
  }
  const parsed = new Date(item.startAt)
  if (Number.isNaN(parsed.getTime())) return item.startAt
  return new Intl.DateTimeFormat(language, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(parsed)
}

export function ActionsView({ env }: { env: NowRenderEnv }) {
  const { data, language, client, actions } = env
  const contactDirectory = useContactDirectory()
  const queryClient = useQueryClient()
  const [editing, setEditing] = useState<OverviewActionItem | null>(null)
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(() => new Set())
  const items = data.actionItems ?? []

  if (items.length === 0) return null

  const invalidate = () => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
  }

  const dismiss = async (entry: OverviewActionItem) => {
    const key = `${entry.email.id}:${entry.item.id}`
    if (busyKeys.has(key)) return
    setBusyKeys((current) => new Set(current).add(key))
    try {
      await client.setActionItemStatus(entry.email.id, entry.item.id, 'dismissed')
      invalidate()
      toast.info(t('now:actionDismissed', { title: entry.item.title }), {
        action: {
          label: t('now:undo'),
          onClick: () => {
            void client.setActionItemStatus(entry.email.id, entry.item.id, 'pending')
              .then(invalidate)
              .catch((error) => toast.error(t('now:actionUndoFailed'), { description: errorDetail(error) }))
          },
        },
      })
    } catch (error) {
      toast.error(t('now:actionDismissFailed'), { description: errorDetail(error) })
    } finally {
      setBusyKeys((current) => {
        if (!current.has(key)) return current
        const next = new Set(current)
        next.delete(key)
        return next
      })
    }
  }

  return (
    <>
      <ul data-slot="now-action-items" className="flex flex-col rounded-2xl bg-muted/50 p-1.5">
        {items.map((entry) => {
          const { email, item } = entry
          const key = `${email.id}:${item.id}`
          const isBusy = busyKeys.has(key)
          const sender = displayName(withContactName(contactDirectory, email.from))
          const timeLabel = formatItemTime(item, language)
          return (
            <li key={key}>
              <div className="group/action-row relative flex items-center gap-2 rounded-lg px-3 py-2 text-sm transition-colors duration-150 hover:bg-foreground/5 focus-within:bg-foreground/5 motion-reduce:transition-none">
                <button
                  type="button"
                  onClick={() => actions.onOpenEmail(email)}
                  className="flex min-w-0 flex-1 items-center gap-3 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring rounded-md"
                >
                  <HugeiconsIcon
                    icon={item.kind === 'event' ? Calendar03Icon : TaskDaily01Icon}
                    className="size-4 shrink-0 text-muted-foreground"
                    aria-hidden
                  />
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-1.5">
                      <span className="min-w-0 truncate font-medium">{item.title}</span>
                      {item.source === 'ai' && (
                        <AiMark className="size-3 shrink-0" />
                      )}
                    </span>
                    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
                      {timeLabel && <span className="shrink-0 tabular-nums">{timeLabel}</span>}
                      {timeLabel && <span aria-hidden>·</span>}
                      <span className="min-w-0 truncate">{sender}</span>
                    </span>
                  </span>
                </button>
                <div className="flex shrink-0 items-center gap-1">
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    disabled={isBusy}
                    onClick={() => setEditing(entry)}
                    className="h-7 px-2 text-xs font-medium text-foreground"
                  >
                    {item.kind === 'event' ? t('now:actionAddCalendar') : t('now:actionAddTask')}
                  </Button>
                  <IconButton
                    label={t('now:actionDismissLabel', { title: item.title })}
                    size="icon-xs"
                    disabled={isBusy}
                    className="text-muted-foreground hover:text-foreground"
                    onClick={() => void dismiss(entry)}
                  >
                    <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" aria-hidden />
                  </IconButton>
                </div>
              </div>
            </li>
          )
        })}
      </ul>
      {editing && (
        <ActionItemDialog
          client={client}
          emailSummary={editing.email}
          item={editing.item}
          onClose={() => setEditing(null)}
          onAdded={() => {
            invalidate()
            setEditing(null)
          }}
        />
      )}
    </>
  )
}
