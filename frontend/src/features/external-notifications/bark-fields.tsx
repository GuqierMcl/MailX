import { useTranslation } from 'react-i18next'
import { emptySecret } from './destination'
import { SecretField, type DestinationProps } from './secret-field'

export function BarkFields({ value, onChange, disabled }: DestinationProps<'bark'>) {
  const { t } = useTranslation('settings')
  return <>
    <p className="text-muted-foreground">{t('externalNotifications.barkSetup')}</p>
    <SecretField label={t('externalNotifications.barkUrl')} value={value.url} disabled={disabled} placeholder="https://api.day.app"
      onChange={url => onChange({ ...value, url, deviceKey: emptySecret })} />
    <SecretField label={t('externalNotifications.deviceKey')} value={value.deviceKey} disabled={disabled}
      onChange={deviceKey => onChange({ ...value, deviceKey })} />
  </>
}
