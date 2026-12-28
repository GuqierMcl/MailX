import { useCallback, useRef } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import type { EmailSummary, OpenPgpMessageResult, SecuritySettings } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { bodyPrintUrl, currentHost, supports } from '@/lib/host'
import { MailxClientError, type MailxClient, type PrintEmailItemRequest } from '@/lib/mailx-client'
import { openPgpKeys } from '@/lib/query-client'
import { hasSessionImageGrant, isSenderTrustedForImages } from './remote-image-trust'
import type { EmailTranslation } from './translation/use-email-translation'

export const MAX_PRINT_MESSAGES = 50

export type PrintTarget = Pick<EmailSummary, 'id'> & {
  localOnly?: boolean
  bodyState?: EmailSummary['bodyState']
  from?: { address: string }
}

export type PrintActiveTranslation = {
  emailId: string
  translation: EmailTranslation | undefined
}

/**
 * Orchestrates single-message and multi-message conversation printing across
 * desktop (isolated Tauri print window) and browser (`mailx-server` new tab).
 *
 * - Downloads uncached bodies on demand before calling `client.printEmails`.
 * - Preserves each message's remote-image authorization, active translation /
 *   bilingual comparison state, and in-memory OpenPGP decryption state.
 * - Opens a blank tab synchronously on browser hosts before awaiting async RPC
 *   calls so strict popup blockers (Safari/Firefox) do not block the print tab.
 */
export function usePrintEmail({
  client,
  securitySettings,
  isSenderBlocked,
  activeTranslation,
  getActiveTranslation,
}: {
  client: MailxClient
  securitySettings?: SecuritySettings
  isSenderBlocked?: (email: PrintTarget) => boolean
  activeTranslation?: PrintActiveTranslation | null
  getActiveTranslation?: () => PrintActiveTranslation | null
}) {
  const queryClient = useQueryClient()
  const busyRef = useRef(false)

  const printMessages = useCallback(async (targets: readonly PrintTarget[]) => {
    if (!supports('printMail') || targets.length === 0 || busyRef.current) return
    if (targets.length > MAX_PRINT_MESSAGES) {
      toast.error(t('mail:printTooManyMessages', { max: MAX_PRINT_MESSAGES }))
      return
    }
    if (targets.length === 1) {
      const cachedOpenPgp = queryClient.getQueryData<OpenPgpMessageResult>(openPgpKeys.message(targets[0].id))
      if (cachedOpenPgp?.status === 'noSecretKey') {
        toast.error(t('mail:cannotPrintEncrypted'))
        return
      }
    }
    busyRef.current = true
    const isBrowser = currentHost() === 'browser'
    let popup: Window | null = null
    if (isBrowser) {
      popup = window.open('about:blank', '_blank')
      if (!popup) {
        busyRef.current = false
        toast.error(t('mail:printPopupBlocked'))
        return
      }
      try {
        popup.opener = null
      } catch {
        // Ignore cross-origin opener restriction.
      }
    }

    try {
      const policy = securitySettings?.remoteImages ?? 'ask'
      const items: PrintEmailItemRequest[] = []

      for (const summary of targets) {
        if (!summary.localOnly && summary.bodyState !== 'ready') {
          await client.fetchBody(summary.id)
        }

        const openPgp = queryClient.getQueryData<OpenPgpMessageResult>(openPgpKeys.message(summary.id))
        const openpgpDecrypted = openPgp?.status === 'decrypted'

        const blocked = Boolean(isSenderBlocked?.(summary))
        const senderAddress = summary.from?.address ?? null
        const allowImages = !openpgpDecrypted && !blocked && (
          policy === 'automatic'
          || (policy === 'ask' && (
            isSenderTrustedForImages(senderAddress, securitySettings)
            || hasSessionImageGrant(client, summary.id)
          ))
        )

        const resolvedTranslation = getActiveTranslation ? getActiveTranslation() : activeTranslation
        const tr = !openpgpDecrypted
          && resolvedTranslation?.emailId === summary.id
          && resolvedTranslation.translation?.available
          && resolvedTranslation.translation.translationVisible
          && resolvedTranslation.translation.status?.translation
          ? resolvedTranslation.translation
          : null

        items.push({
          emailId: summary.id,
          loadRemoteImages: allowImages,
          translation: tr?.status?.targetLanguage ?? null,
          comparisonLayout: tr?.comparing ? tr.comparisonLayout : null,
          comparisonStyle: tr?.comparing ? tr.comparisonStyle : null,
          openpgpDecrypted,
        })
      }

      const { printToken } = await client.printEmails(items)
      if (isBrowser && popup) {
        if (popup.closed) return
        popup.location.replace(bodyPrintUrl(printToken))
      }
    } catch (error) {
      if (popup && !popup.closed) popup.close()
      const isOpenPgpError = targets.length === 1
        && error instanceof MailxClientError
        && typeof error.failure === 'object'
        && error.failure !== null
        && 'code' in error.failure
        && error.failure.code === 'openPgpDecryptFailed'
      toast.error(isOpenPgpError ? t('mail:cannotPrintEncrypted') : errorText(error))
    } finally {
      busyRef.current = false
    }
  }, [activeTranslation, client, getActiveTranslation, isSenderBlocked, queryClient, securitySettings])

  return { printMessages }
}
