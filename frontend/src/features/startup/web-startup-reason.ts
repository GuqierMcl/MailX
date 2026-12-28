import type { StartupStatus } from '@/generated/startup'
import { t } from '@/i18n'

// Server errors can include host-specific details. Only show translated diagnostics.
export function startupReason({ error }: Extract<StartupStatus, { state: 'failed' }>) {
  switch (error.code) {
    case 'storageUnavailable': return t('common:webStartupStorage')
    case 'storageCorrupt': return t('errors:storageCorrupt')
    case 'storageIncompatible': return t('common:webStartupIncompatible')
    case 'alreadyOpen': return t('errors:alreadyOpen')
    case 'secretMissing':
    case 'secretStoreLocked':
    case 'secretStoreUnavailable': return t('common:webStartupSecrets')
    case 'coreNotReady': return t('common:webStartupUnavailable')
    default: return t('common:webStartupInternal')
  }
}
