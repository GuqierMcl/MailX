import { MailxClientError } from '@/lib/mailx-client'
import { RandomSourceUnavailable } from '@/lib/uuid'
import { t } from './index'
import messages from '../../../locales/zh-CN/errors.json'

export type ErrorContext = 'account' | { emailAddress?: string; providerId?: string | null; cloud?: 'global' | 'china21Vianet' }

export function errorText(error: unknown, context?: ErrorContext): string {
  return errorDetail(error, context) ?? t('errors:internal')
}

/** A supplementary reason for a notice that already names the failed operation. */
export function errorDetail(error: unknown, context?: ErrorContext): string | undefined {
  const failure: unknown = error instanceof MailxClientError ? error.failure : error
  if (failure instanceof RandomSourceUnavailable) return t('common:randomUnavailable')
  if (failure && typeof failure === 'object' && 'code' in failure && typeof failure.code === 'string') {
    if (failure.code === 'unauthenticated') return t('settings:webSessionExpired')
    if (failure.code === 'csrf_invalid') return t('settings:webSessionChanged')
    if ('field' in failure && failure.field === 'clipboard.write') return t('common:copyFailed')
    const code = failure.code as keyof typeof messages
    const providerId = typeof context === 'object' ? context.providerId : undefined
    if ('field' in failure && failure.field === 'autostart') return t('settings:autostartSystemError')
    if ('field' in failure && failure.field === 'defaultMail') return t('settings:defaultMailSystemError')
    if ('field' in failure && typeof failure.field === 'string') {
      const storageFields: Record<string, string> = {
        portableTempDir: 'errors:portableTempDir',
        portableUnwritableDir: 'errors:portableUnwritableDir',
        customStorageMissing: 'errors:customStorageMissing',
        customStorageCorrupt: 'errors:customStorageCorrupt',
        storageSameDirectory: 'errors:storageSameDirectory',
        storageNestedDirectory: 'errors:storageNestedDirectory',
        storageInsideAppDirectory: 'errors:storageInsideAppDirectory',
        storageInsideTempDirectory: 'errors:storageInsideTempDirectory',
        storageDirectoryNotEmpty: 'errors:storageDirectoryNotEmpty',
        storageUnwritableDirectory: 'errors:storageUnwritableDirectory',
        storageInsufficientSpace: 'errors:storageInsufficientSpace',
        storageCloseComposers: 'errors:storageCloseComposers',
        storageInvalidDatabase: 'errors:storageInvalidDatabase',
        storageRepairUnrecoverable: 'errors:storageRepairUnrecoverable',
      }
      const mapped = storageFields[failure.field]
      if (mapped) return t(mapped as never)
    }
    if (code === 'validation' && 'field' in failure && typeof failure.field === 'string') {
      const field = failure.field
      if (field === 'ews.url') return t('accounts:ewsInvalidUrl')
      if (field === 'targetGrant') return t('accounts:ewsDiscoveryExpired')
      if (field === 'customClient.clientId') return t('accounts:oauthClientIdInvalid')
      if (field === 'customClient.clientSecret') return t('accounts:oauthClientSecretRequired')
      if (field === 'cloud') return t('accounts:msCloudInvalid')
      if (field === 'clientId') return t('accounts:msTokenClientIdInvalid')
      if (field === 'refreshToken') return t('accounts:msTokenRefreshTokenRequired')
      if (field === 'clientSecret') return t('accounts:msTokenClientSecretRequired')
      if (field === 'tenant') {
        return typeof context === 'object' && context.cloud === 'china21Vianet'
          ? t('accounts:msChina21VianetTenantInvalid')
          : t('accounts:msTokenTenantInvalid')
      }
      if (/\.port$|^proxyPort$/.test(field)) return t('accounts:invalidPort')
      if (/\.host$|^proxyHost$/.test(field)) return t('accounts:invalidHost')
      if (/\.username$/.test(field)) return t('accounts:loginRequired')
      if (field === 'emailAddress') return typeof context === 'object' && context.emailAddress
        ? context.emailAddress : t('accounts:invalidEmail')
      if (field === 'proxyUsername') return t('accounts:proxyUsernameRequired')
      if (/Password$|^sharedPassword$/.test(field)) return t('accounts:passwordRequired')
      if (field === 'text' || field === 'fromQuery' || field === 'toQuery' || field === 'subjectQuery' || field === 'bodyQuery' || field === 'attachmentQuery') {
        return t('mail:searchTextInvalid')
      }
      if (field === 'displayName') return t('accounts:accountNameRequired')
      if (field === 'template.name') return t('settings:templatesNameInvalid')
      if (field === 'template.subject') return t('settings:templatesSubjectInvalid')
      if (field === 'template.to' || field === 'template.cc' || field === 'template.bcc' || field === 'template.recipients') {
        return t('settings:templatesRecipientsInvalid')
      }
      if (field === 'templates.limit') return t('settings:templatesLimit')
      if (field === 'scheduledAt') return t('composer:schedule.pastError')
      if (field === 'folder.name') return t('mail:folderNameInvalid')
      if (field === 'folder.delimiter') return t('mail:folderNameContainsDelimiter')
      if (field === 'folder.duplicate') return t('errors:folderAlreadyExists')
    }
    if (context === 'account' && code === 'notFound') return t('errors:accountNotFound')
    if (providerId === 'gmail' && code === 'oauthMailboxRefused') return t('errors:oauthGmailMailboxRefused')
    if (providerId === 'gmail' && code === 'oauthInvalidResponse') return t('errors:oauthGmailInvalidResponse')
    if (code === 'certificate' && 'certificateProblem' in failure && typeof failure.certificateProblem === 'string') {
      if (failure.certificateProblem === 'expired') return t('errors:certificateExpired')
      if (failure.certificateProblem === 'notYetValid') return t('errors:certificateNotYetValid')
      if (failure.certificateProblem === 'nameMismatch') return t('errors:certificateNameMismatch')
      if (
        failure.certificateProblem === 'revoked'
        || failure.certificateProblem === 'badSignature'
        || failure.certificateProblem === 'wrongPurpose'
      ) {
        return t('errors:certificateSerious')
      }
    }
    // Only controlled catalog entries can be shown, never raw IPC/OS error text.
    if (code !== 'internal' && Object.prototype.hasOwnProperty.call(messages, code)) return t(`errors:${code}`)
  }
}
