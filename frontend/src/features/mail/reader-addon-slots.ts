import { useMemo } from 'react'
import { useAddonSlot, type AddonSlot } from '@/lib/addon-slot'
import type { EmailSummaryState } from './summary/use-email-summary'
import type { EmailTranslation } from './translation/use-email-translation'
import type { VerificationCodes } from './use-verification-codes'

/** Where the reader's add-ons publish their state (see `reader-addons.tsx`). */
export type ReaderAddonSlots = {
  translation: AddonSlot<EmailTranslation>
  summary: AddonSlot<EmailSummaryState>
  verification: AddonSlot<VerificationCodes>
}

export function useReaderAddonSlots(): ReaderAddonSlots {
  const translation = useAddonSlot<EmailTranslation>()
  const summary = useAddonSlot<EmailSummaryState>()
  const verification = useAddonSlot<VerificationCodes>()
  return useMemo(() => ({ translation, summary, verification }), [translation, summary, verification])
}

/** Verification codes as the list and the Now page see them when the add-on is unavailable: none. */
export const NO_VERIFICATION_CODES: VerificationCodes = {
  status: () => undefined,
  requestVisible: () => undefined,
  copy: async () => undefined,
  busy: () => false,
  copied: () => false,
}
