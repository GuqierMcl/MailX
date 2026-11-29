import type { ReactNode } from 'react'
import { FailureBoundary } from '@/components/failure-boundary'
import type { EmailDetail, EmailSummary, UiArea } from '@/generated/accounts'
import { useAddonValue, useClearAddon, usePublishAddon, type AddonSlot } from '@/lib/addon-slot'
import type { MailxClient } from '@/lib/mailx-client'
import type { ReaderAddonSlots } from './reader-addon-slots'
import { useEmailSummary, type EmailSummaryState } from './summary/use-email-summary'
import { useEmailTranslation, type EmailTranslation } from './translation/use-email-translation'
import { useVerificationCodes, type VerificationCodes } from './use-verification-codes'

function Cleared<T>({ slot }: { slot: AddonSlot<T> }) {
  useClearAddon(slot)
  return null
}

function TranslationSource({ slot, client, email, openSettings }: {
  slot: AddonSlot<EmailTranslation>; client: MailxClient; email: EmailDetail | null; openSettings: () => void
}) {
  usePublishAddon(slot, useEmailTranslation(client, email, openSettings), true)
  return null
}

function SummarySource({ slot, client, email }: { slot: AddonSlot<EmailSummaryState>; client: MailxClient; email: EmailDetail | null }) {
  usePublishAddon(slot, useEmailSummary(client, email), true)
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
export function ReaderAddonSources({ slots, client, email, codesReader, sourceIdentity, onCodeHidden, openTranslationSettings, onFailure }: {
  slots: ReaderAddonSlots; client: MailxClient
  /** The opened email, or `null`. */
  email: EmailDetail | null
  /** The email whose verification code the reader shows, when the reader is on screen. */
  codesReader: EmailSummary | null
  sourceIdentity: string
  onCodeHidden: (email: { id: string }) => void
  openTranslationSettings: () => void
  onFailure: (area: UiArea) => void
}) {
  const resetKey = email?.summary.id ?? null
  return <>
    <FailureBoundary area="translation" onFailure={onFailure} resetKey={resetKey} fallback={() => <Cleared slot={slots.translation} />}>
      <TranslationSource slot={slots.translation} client={client} email={email} openSettings={openTranslationSettings} />
    </FailureBoundary>
    <FailureBoundary area="summary" onFailure={onFailure} resetKey={resetKey} fallback={() => <Cleared slot={slots.summary} />}>
      <SummarySource slot={slots.summary} client={client} email={email} />
    </FailureBoundary>
    <FailureBoundary area="verificationCode" onFailure={onFailure} resetKey={resetKey} fallback={() => <Cleared slot={slots.verification} />}>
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
