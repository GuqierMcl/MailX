import { useTranslation } from 'react-i18next'
import { resetCredential } from './destination'
import { SecretField, type DestinationProps } from './secret-field'

export function WebhookFields({ value, onChange, disabled }: DestinationProps<'webhook'>) {
  const { t } = useTranslation('settings')
  const { url, token } = value
  return <>
    <SecretField label={t('externalNotifications.url')} value={url} disabled={disabled} placeholder="https://"
      onChange={url => onChange({ ...value, url, token: resetCredential(token) })} />
    <SecretField label={t('externalNotifications.token')} value={token} disabled={disabled}
      clearLabel={t('externalNotifications.clearToken')} onChange={token => onChange({ ...value, token })} />
    {token.action === 'replace' && url.action === 'replace' && !token.value &&
      <p className="text-muted-foreground">{t('externalNotifications.changeToken')}</p>}
  </>
}
