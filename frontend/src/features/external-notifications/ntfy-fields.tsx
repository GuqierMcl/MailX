import { useTranslation } from 'react-i18next'
import { emptySecret, resetCredential } from './destination'
import { SecretField, type DestinationProps } from './secret-field'

export function NtfyFields({ value, onChange, disabled }: DestinationProps<'ntfy'>) {
  const { t } = useTranslation('settings')
  const { url, topic, token } = value
  return <>
    <p className="text-muted-foreground">{t('externalNotifications.ntfySetup')}</p>
    <SecretField label={t('externalNotifications.ntfyUrl')} value={url} disabled={disabled} placeholder="https://ntfy.sh"
      onChange={url => onChange({ ...value, url, topic: emptySecret, token: resetCredential(token) })} />
    <SecretField label={t('externalNotifications.ntfyTopic')} value={topic} disabled={disabled}
      onChange={topic => onChange({ ...value, topic, token: resetCredential(token) })} />
    <SecretField label={t('externalNotifications.ntfyToken')} value={token} disabled={disabled}
      clearLabel={t('externalNotifications.clearToken')} onChange={token => onChange({ ...value, token })} />
    {token.action === 'replace' && !token.value && <p className="text-muted-foreground">{t('externalNotifications.ntfyChangeToken')}</p>}
  </>
}
