import { useTranslation } from 'react-i18next'

export function InsecureConnectionNotice({ className = '' }: { className?: string }) {
  const { t } = useTranslation('settings')
  // Loopback can be a browser secure context even when the page uses HTTP.
  if (window.location.protocol !== 'http:') return null
  return (
    <div
      role="status"
      data-slot="insecure-connection-notice"
      className={`rounded-md border border-border bg-muted px-3 py-2 text-xs text-muted-foreground ${className}`}
    >
      {t('webInsecureHttpNotice')}
    </div>
  )
}
