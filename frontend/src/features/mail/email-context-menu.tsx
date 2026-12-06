import { Fragment, useMemo } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Calendar03Icon, Cancel01Icon, Clock01Icon } from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import type { EmailSummary } from '@/generated/accounts'
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from '@/components/ui/context-menu'
import { t } from '@/i18n'
import { formatScheduledTime } from './format'
import { emailMenuActions, type EmailMenuCallbacks } from './email-menu-actions'
import { buildSnoozePresets, snoozePresetLabelKey } from './snooze-presets'

type EmailContextMenuContentProps = EmailMenuCallbacks & {
  email: EmailSummary
  /** Where focus goes when the menu closes; see Base UI `finalFocus`. */
  finalFocus?: React.ComponentProps<typeof ContextMenuContent>['finalFocus']
}

/** The popup of the message list's right-click menu, for one message. */
export function EmailContextMenuContent({ email, finalFocus, ...callbacks }: EmailContextMenuContentProps) {
  useTranslation()
  const groups = emailMenuActions(email, callbacks)
  const canSnooze = Boolean(
    !email.localOnly
    && !email.senderGroup
    && callbacks.onSnooze
    && (callbacks.canSnooze?.(email) ?? callbacks.canArchive?.(email)),
  )
  const openedAt = useMemo(() => new Date(), [])
  const presets = useMemo(() => (canSnooze ? buildSnoozePresets(openedAt) : []), [canSnooze, openedAt])
  const snoozeGroupIndex = groups.findIndex((group) =>
    group.some((action) => action.kind === 'archive' || action.kind === 'unarchive' || action.kind === 'move' || action.kind === 'saveToLocal'),
  )

  const snoozeSubmenu = canSnooze && (
    <ContextMenuSub>
      <ContextMenuSubTrigger>
        <HugeiconsIcon icon={Clock01Icon} />
        {email.snoozedUntil ? t('mail:snoozeChange') : t('mail:snooze')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent className="w-56">
        {presets.map((preset) => (
          <ContextMenuItem
            key={preset.id}
            onClick={() => callbacks.onSnooze?.(email, preset.date)}
            className="justify-between"
          >
            <span>{t(snoozePresetLabelKey(preset.id))}</span>
            <span className="text-xs text-muted-foreground tabular-nums">
              {formatScheduledTime(preset.date, openedAt)}
            </span>
          </ContextMenuItem>
        ))}
        {callbacks.onOpenCustomSnooze && (
          <ContextMenuItem onClick={() => callbacks.onOpenCustomSnooze?.(email)}>
            <HugeiconsIcon icon={Calendar03Icon} />
            {t('mail:snoozeCustom')}
          </ContextMenuItem>
        )}
        {email.snoozedUntil && callbacks.onUnsnooze && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem variant="destructive" onClick={() => callbacks.onUnsnooze?.(email)}>
              <HugeiconsIcon icon={Cancel01Icon} />
              {t('mail:unsnooze')}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )

  return (
    <ContextMenuContent aria-label={t('mail:messageMenu')} finalFocus={finalFocus} className="min-w-40">
      {groups.map((group, index) => (
        <Fragment key={group[0].kind}>
          {index > 0 && <ContextMenuSeparator />}
          {group.map((action) => (
            <Fragment key={action.kind}>
              <ContextMenuItem
                variant={action.destructive ? 'destructive' : 'default'}
                onClick={action.run}
              >
                <HugeiconsIcon
                  icon={action.icon}
                  fill={action.kind === 'unstar' ? 'currentColor' : 'none'}
                />
                {t(action.label)}
              </ContextMenuItem>
              {index === snoozeGroupIndex && (action.kind === 'archive' || action.kind === 'unarchive') && snoozeSubmenu}
            </Fragment>
          ))}
          {index === snoozeGroupIndex && !group.some((action) => action.kind === 'archive' || action.kind === 'unarchive') && snoozeSubmenu}
        </Fragment>
      ))}
      {snoozeGroupIndex < 0 && snoozeSubmenu && (
        <>
          {groups.length > 0 && <ContextMenuSeparator />}
          {snoozeSubmenu}
        </>
      )}
    </ContextMenuContent>
  )
}
