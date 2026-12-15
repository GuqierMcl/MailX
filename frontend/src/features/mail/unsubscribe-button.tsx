import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { EmailUnsubscribe } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import { describeUnsubscribe } from './unsubscribe-utils'

export type UnsubscribeButtonProps = {
  client: MailxClient
  accountId: string
  unsubscribe?: EmailUnsubscribe | null
  localOnly?: boolean
  isOwnSender?: boolean
  onMailto?: (mailtoUrl: string, accountId: string) => void
  className?: string
}

/**
 * Lightweight inline unsubscribe trigger shown beside the sender in the reader
 * header when `List-Unsubscribe` provides a validated target. Always requires
 * explicit user confirmation and never performs silent background requests.
 */
export function UnsubscribeButton({
  client,
  accountId,
  unsubscribe,
  localOnly = false,
  isOwnSender = false,
  onMailto,
  className,
}: UnsubscribeButtonProps) {
  useTranslation()
  const [open, setOpen] = useState(false)
  const [opening, setOpening] = useState(false)
  const [modeOverride, setModeOverride] = useState<'web' | 'mailto' | null>(null)

  if (localOnly || isOwnSender) return null
  const described = describeUnsubscribe(unsubscribe)
  if (!described) return null

  const canMailto = Boolean(described.mailto && onMailto)
  const defaultPrimary: 'web' | 'mailto' | null =
    described.primary === 'web' && described.web
      ? 'web'
      : canMailto
        ? 'mailto'
        : described.web
          ? 'web'
          : null

  const effectivePrimary: 'web' | 'mailto' | null =
    modeOverride === 'web' && described.web
      ? 'web'
      : modeOverride === 'mailto' && canMailto
        ? 'mailto'
        : defaultPrimary

  if (!effectivePrimary) return null

  const closeDialog = () => {
    setOpen(false)
    setModeOverride(null)
  }

  const openWeb = () => {
    const web = described.web
    if (!web || opening) return
    setOpening(true)
    void client
      .openExternalLink(web.url)
      .then(
        () => {
          closeDialog()
        },
        (error: unknown) => {
          toast.error(t('mail:unsubscribeOpenFailed'), { description: errorText(error) })
        },
      )
      .finally(() => {
        setOpening(false)
      })
  }

  const openMailto = () => {
    const mailto = described.mailto
    if (!mailto || !onMailto) return
    closeDialog()
    onMailto(mailto.url, accountId)
  }

  const primaryWeb = effectivePrimary === 'web' ? described.web : null
  const primaryMailto = effectivePrimary === 'mailto' ? described.mailto : null

  return (
    <>
      <button
        type="button"
        onClick={(event) => {
          event.stopPropagation()
          setModeOverride(null)
          setOpen(true)
        }}
        className={cn(
          'shrink-0 rounded px-1.5 py-0.5 text-xs font-normal text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
          className,
        )}
      >
        {t('mail:unsubscribe')}
      </button>
      <AlertDialog
        open={open}
        onOpenChange={(next) => {
          if (opening) return
          setOpen(next)
          if (!next) setModeOverride(null)
        }}
      >
        <AlertDialogContent onClick={(event) => event.stopPropagation()}>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {primaryWeb
                ? t('mail:unsubscribeWebTitle')
                : t('mail:unsubscribeMailtoTitle')}
            </AlertDialogTitle>
            <AlertDialogDescription className="select-text">
              {primaryWeb
                ? t('mail:unsubscribeWebDescription', { host: primaryWeb.host })
                : t('mail:unsubscribeMailtoDescription', { recipient: primaryMailto?.recipient ?? '' })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {primaryWeb && (
            <div className="flex flex-col gap-1.5">
              <div
                className="max-h-24 overflow-y-auto rounded-md bg-muted px-2.5 py-1.5 font-mono text-[11px] break-all text-muted-foreground select-all"
                title={primaryWeb.url}
              >
                {primaryWeb.url}
              </div>
              {primaryWeb.isHttp && (
                <p className="text-xs text-amber-600 dark:text-amber-400">
                  {t('mail:unsubscribeHttpWarning')}
                </p>
              )}
            </div>
          )}
          <AlertDialogFooter className="flex-wrap">
            <AlertDialogCancel disabled={opening}>{t('mail:cancel')}</AlertDialogCancel>
            {primaryWeb && canMailto && (
              <Button type="button" variant="outline" disabled={opening} onClick={openMailto}>
                {t('mail:unsubscribeUseEmail')}
              </Button>
            )}
            {primaryMailto && described.web && (
              <Button
                type="button"
                variant="outline"
                disabled={opening}
                onClick={() => setModeOverride('web')}
              >
                {t('mail:unsubscribeUseWeb')}
              </Button>
            )}
            <AlertDialogAction
              disabled={opening}
              onClick={primaryWeb ? openWeb : openMailto}
            >
              {primaryWeb ? t('mail:unsubscribeOpenBrowser') : t('mail:unsubscribeOpenDraft')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
