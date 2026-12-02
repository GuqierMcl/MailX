import { useEffect, useEffectEvent, useRef, type ReactNode } from 'react'
import { FailureBoundary } from '@/components/failure-boundary'
import type { SwipeReaderAction } from './inbox-swipe'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import type { EmailDetail, EmailSummary, UiArea } from '@/generated/accounts'
import { ClearedAddon } from '@/components/addon-value'
import { useAddonValue, usePublishAddon, type AddonSlot } from '@/lib/addon-slot'
import type { MailxClient } from '@/lib/mailx-client'
import type { ReaderAddonSlots } from './reader-addon-slots'
import { useEmailSummary, type EmailSummaryState } from './summary/use-email-summary'
import { useEmailTranslation, type EmailTranslation } from './translation/use-email-translation'
import { useVerificationCodes, type VerificationCodes } from './use-verification-codes'

type SwipeRequest = { id: string; swipeAction?: SwipeReaderAction } | null

// Opening the row and downloading its body can take separate renders. Consume
// only the request for this reader, once, even if its add-on publishes again.
function useReaderSwipe(request: SwipeRequest, ready: boolean, run: () => void) {
  const handled = useRef<SwipeRequest>(null)
  const execute = useEffectEvent(run)
  useEffect(() => {
    if (!request || !ready || handled.current === request) return
    handled.current = request
    execute()
  }, [request, ready])
}

function TranslationSource({ slot, client, email, openSettings, request }: {
  slot: AddonSlot<EmailTranslation>; client: MailxClient; email: EmailDetail | null; openSettings: () => void; request: SwipeRequest
}) {
  const translation = useEmailTranslation(client, email, openSettings)
  usePublishAddon(slot, translation, true)
  useReaderSwipe(request, Boolean(email?.body) && !translation.loadingAiModel, () => {
    if (!translation.available) toast.info(t('mail:swipeTranslationNoBody'))
    else if (!translation.aiProvider || !translation.configured) openSettings()
    else if (translation.status?.translation) translation.showTranslation()
    else if (translation.phase !== 'translating' && !translation.consentService) translation.translate()
  })
  return null
}

function SummarySource({ slot, client, email, request }: {
  slot: AddonSlot<EmailSummaryState>; client: MailxClient; email: EmailDetail | null; request: SwipeRequest
}) {
  const summary = useEmailSummary(client, email)
  usePublishAddon(slot, summary, true)
  useReaderSwipe(request, summary.available, () => {
    if (summary.phase !== 'working' && summary.phase !== 'consent') summary.generate(summary.preferredStyle, summary.preferredLanguage)
  })
  return null
}

function VerificationSource({ slot, client, reader, sourceIdentity, onHidden }: {
  slot: AddonSlot<VerificationCodes>; client: MailxClient; reader: EmailSummary | null; sourceIdentity: string
  onHidden: (email: { id: string }) => void
}) {
  // `useVerificationCodes` keeps its result stable; its functions read state.
  usePublishAddon(slot, useVerificationCodes(client, reader, sourceIdentity, onHidden), false)
  return null
}

/**
 * Runs the hooks of the reader's add-ons, each in its own component under its
 * own boundary. A hook that throws takes only its add-on away (the slot turns
 * `null`); the workbench, the list and the body keep working. The next email
 * gives it a fresh try.
 */
export function ReaderAddonSources({ slots, client, email, swipeRequest, codesReader, sourceIdentity, onCodeHidden, openTranslationSettings, onFailure }: {
  slots: ReaderAddonSlots; client: MailxClient
  /** The opened email, or `null`. */
  email: EmailDetail | null
  swipeRequest?: SwipeRequest
  /** The email whose verification code the reader shows, when the reader is on screen. */
  codesReader: EmailSummary | null
  sourceIdentity: string
  onCodeHidden: (email: { id: string }) => void
  openTranslationSettings: () => void
  onFailure: (area: UiArea) => void
}) {
  const resetKey = email?.summary.id ?? null
  return <>
    <FailureBoundary area="translation" onFailure={onFailure} resetKey={resetKey} fallback={() => <ClearedAddon slot={slots.translation} />}>
      <TranslationSource slot={slots.translation} client={client} email={email} openSettings={openTranslationSettings} request={swipeRequest?.swipeAction === 'aiTranslate' ? swipeRequest : null} />
    </FailureBoundary>
    <FailureBoundary area="summary" onFailure={onFailure} resetKey={resetKey} fallback={() => <ClearedAddon slot={slots.summary} />}>
      <SummarySource slot={slots.summary} client={client} email={email} request={swipeRequest?.swipeAction === 'summary' ? swipeRequest : null} />
    </FailureBoundary>
    <FailureBoundary area="verificationCode" onFailure={onFailure} resetKey={resetKey} fallback={() => <ClearedAddon slot={slots.verification} />}>
      <VerificationSource slot={slots.verification} client={client} reader={codesReader} sourceIdentity={sourceIdentity} onHidden={onCodeHidden} />
    </FailureBoundary>
  </>
}

export type ReaderAddonValues = {
  translation: EmailTranslation | null
  summary: EmailSummaryState | null
  verification: VerificationCodes | null
}

/**
 * Reads the add-ons where they are shown. Only this wrapper renders again when
 * an add-on changes; the workbench itself never reads the slots, which would
 * re-run the sources and publish again.
 */
export function ReaderAddons({ slots, children }: { slots: ReaderAddonSlots; children: (values: ReaderAddonValues) => ReactNode }) {
  const translation = useAddonValue(slots.translation)
  const summary = useAddonValue(slots.summary)
  const verification = useAddonValue(slots.verification)
  return children({ translation, summary, verification })
}
