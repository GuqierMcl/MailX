import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, RefreshIcon, StopIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { Account, Folder } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { AiConsentDialog } from '@/features/ai/ai-consent-dialog'
import { cardErrorNeedsSettings } from '@/features/ai/ai-error-action'
import { AiGeneratedMark, AiMark } from '@/features/ai/ai-mark'
import { AiWorkingLine } from '@/features/ai/ai-working'
import { ChatEnvContext, type ChatEnv } from '@/features/ai/chat-env'
import { Markdown } from '@/features/ai/markdown-view'
import { requestSettings } from '@/features/settings/settings-requests'
import type { Mailbox } from '@/features/mail/mailbox'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { useNowBriefingAvailability, useNowBriefingRun } from './use-now-briefing'

const noop = () => undefined
const EMPTY_SET: ReadonlySet<string> = new Set()

function NowBriefingPanel({
  client,
  since,
  dayStarts,
  accountIds,
  service,
  separateConsent,
  accounts,
  folders,
  onOpenEmail,
  onOpenDraft,
  onOpenContact,
  onSelectMailbox,
}: {
  client: MailxClient
  since: string
  dayStarts: string[]
  accountIds?: string[] | null
  service: string
  separateConsent: boolean
  accounts: Account[]
  folders: Folder[]
  onOpenEmail: (email: { id: string; accountId: string }) => void
  onOpenDraft: (draftId: string) => void
  onOpenContact?: (contactId: string) => void
  onSelectMailbox: (mailbox: Mailbox) => void
}) {
  useTranslation()
  const run = useNowBriefingRun({ client, since, dayStarts, accountIds, separateConsent })
  const [askingConsent, setAskingConsent] = useState(false)
  const chatEnv = useMemo<ChatEnv>(() => ({
    client,
    onOpenEmail,
    onOpenDraft,
    onOpenContact,
    accounts,
    folders,
    onOpenFolder: (folder) => onSelectMailbox({ kind: 'folder', folder }),
    respond: noop,
    retry: run.refresh,
    regenerate: run.refresh,
    continueReply: noop,
    onEdit: noop,
    focusInput: noop,
    undone: EMPTY_SET,
    markUndone: noop,
  }), [client, onOpenEmail, onOpenDraft, onOpenContact, accounts, folders, onSelectMailbox, run.refresh])

  const openLink = (url: string) => {
    void client.openExternalLink(url).catch(() => undefined)
  }

  return (
    <>
      <div
        data-slot="now-briefing-panel"
        className="relative mt-3 overflow-hidden rounded-2xl bg-muted/45 px-4 py-3 text-sm"
      >
        <div className="mb-2 flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
            {run.completedAt ? (
              <AiGeneratedMark at={run.completedAt} />
            ) : (
              <AiMark className="size-3.5 shrink-0" />
            )}
            <span>{t('now:briefingTitle')}</span>
          </div>
          <div className="flex items-center gap-1">
            {run.working ? (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={run.stop}
                className="h-6 px-2 text-xs text-muted-foreground hover:text-foreground"
              >
                <HugeiconsIcon icon={StopIcon} className="size-3" aria-hidden />
                {t('ai:chat.stop')}
              </Button>
            ) : !run.needsConsent && (run.text || run.canceled) ? (
              <IconButton
                label={t('now:briefingRefresh')}
                size="icon-xs"
                disabled={run.refreshing}
                onClick={run.refresh}
                className="text-muted-foreground hover:text-foreground"
              >
                <HugeiconsIcon
                  icon={RefreshIcon}
                  strokeWidth={2}
                  className={cn(run.refreshing && 'motion-safe:animate-spin [animation-duration:2s]')}
                />
              </IconButton>
            ) : null}
          </div>
        </div>

        {run.needsConsent ? (
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span className="min-w-0 flex-1">{t('now:briefingConsent', { service })}</span>
            <Button type="button" size="sm" variant="outline" className="h-7 text-xs" onClick={() => setAskingConsent(true)}>
              {t('now:briefingAllow')}
            </Button>
          </div>
        ) : run.failed ? (
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span role="alert" className="min-w-0 flex-1 select-text">
              {t('now:briefingFailed')}{run.error ? ` · ${errorText({ code: run.error })}` : ''}
            </span>
            {cardErrorNeedsSettings(run.error) ? (
              <Button type="button" size="sm" variant="ghost" className="h-7 px-2 text-xs text-foreground" onClick={() => requestSettings({ section: 'ai' })}>
                {t('ai:chat.openSettings')}
              </Button>
            ) : (
              <Button type="button" size="sm" variant="ghost" className="h-7 px-2 text-xs text-foreground" onClick={run.refresh}>
                {t('now:retry')}
              </Button>
            )}
          </div>
        ) : run.canceled && !run.text ? (
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span className="min-w-0 flex-1">{t('ai:chat.stopped')}</span>
            <Button type="button" size="sm" variant="ghost" className="h-7 px-2 text-xs text-foreground" onClick={run.refresh}>
              {t('now:briefingRefresh')}
            </Button>
          </div>
        ) : run.text ? (
          <ChatEnvContext value={chatEnv}>
            <Markdown
              text={run.text}
              streaming={run.working}
              onOpenLink={openLink}
              className="gap-1.5 text-sm leading-relaxed"
            />
          </ChatEnvContext>
        ) : (
          <p className="text-xs text-muted-foreground">{t('now:briefingLoading')}</p>
        )}

        <AiWorkingLine active={run.working} className="bottom-0" />
      </div>
      <AiConsentDialog
        client={client}
        service={service}
        open={askingConsent}
        onOpenChange={setAskingConsent}
        onGranted={run.refresh}
        grant={separateConsent ? () => client.assistantGrantConsent('summary') : undefined}
      />
    </>
  )
}

/**
 * Quiet on-demand toggle pill and lazily-mounted expandable AI briefing panel
 * under the Now summary line. Never starts a run or subscribes to assistant
 * events until clicked, and wraps the panel in FailureBoundary.
 */
export function NowBriefing({
  client,
  ready,
  since,
  dayStarts,
  accountIds,
  scopeKey,
  accounts,
  folders,
  onOpenEmail,
  onOpenDraft,
  onOpenContact,
  onSelectMailbox,
}: {
  client: MailxClient
  ready: boolean
  since: string
  dayStarts: string[]
  accountIds?: string[] | null
  scopeKey: string
  accounts: Account[]
  folders: Folder[]
  onOpenEmail: (email: { id: string; accountId: string }) => void
  onOpenDraft: (draftId: string) => void
  onOpenContact?: (contactId: string) => void
  onSelectMailbox: (mailbox: Mailbox) => void
}) {
  useTranslation()
  const { available, service, separateConsent } = useNowBriefingAvailability({ client, ready, accounts, accountIds })
  const [openScope, setOpenScope] = useState<string | null>(null)
  const open = available && openScope === scopeKey
  if (!available) return null
  return (
    <div data-slot="now-briefing" className="mt-2.5">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpenScope((current) => (current === scopeKey ? null : scopeKey))}
        className="inline-flex items-center gap-1.5 rounded-full bg-muted/55 px-3 py-1 text-xs font-medium text-muted-foreground outline-none transition-colors duration-150 hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none"
      >
        <AiMark className="size-3 shrink-0" />
        <span>{open ? t('now:briefingCollapse') : t('now:briefingExpand')}</span>
        <HugeiconsIcon
          icon={ArrowDown01Icon}
          aria-hidden
          className={cn(
            'size-3.5 shrink-0 transition-transform duration-150 motion-reduce:transition-none',
            open && 'rotate-180',
          )}
        />
      </button>
      {open && (
        <FailureBoundary area="summary" onFailure={reportFailureTo(client)} resetKey={scopeKey}>
          <NowBriefingPanel
            client={client}
            since={since}
            dayStarts={dayStarts}
            accountIds={accountIds}
            service={service}
            separateConsent={separateConsent}
            accounts={accounts}
            folders={folders}
            onOpenEmail={onOpenEmail}
            onOpenDraft={onOpenDraft}
            onOpenContact={onOpenContact}
            onSelectMailbox={onSelectMailbox}
          />
        </FailureBoundary>
      )}
    </div>
  )
}
