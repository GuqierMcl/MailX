import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { SettingsGroup, SettingsRow } from './settings-layout'

const key = ['desktop', 'default-mail-client'] as const

export function DefaultMailSettings({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const cache = useQueryClient()
  const [openedSystemSettings, setOpenedSystemSettings] = useState(false)
  const status = useQuery({
    queryKey: key,
    queryFn: () => client.getDefaultMailClient(),
    staleTime: 0,
    refetchOnMount: 'always',
    refetchOnWindowFocus: 'always',
    retry: false,
  })
  const makeDefault = useMutation({
    mutationFn: () => client.setDefaultMailClient(),
    onMutate: async () => { await cache.cancelQueries({ queryKey: key }) },
    onSuccess: async (snapshot) => {
      await cache.cancelQueries({ queryKey: key })
      cache.setQueryData(key, snapshot)
      setOpenedSystemSettings(snapshot.opensSystemSettings && !snapshot.isDefault)
    },
    onError: async () => {
      setOpenedSystemSettings(false)
      await cache.invalidateQueries({ queryKey: key })
    },
  })
  const { refetch } = status
  const { reset: resetMutation } = makeDefault
  useEffect(() => {
    const refresh = () => { void refetch() }
    window.addEventListener('focus', refresh)
    return () => window.removeEventListener('focus', refresh)
  }, [refetch])
  const known = !!status.data && !status.isError
  const isDefault = known && status.data.isDefault
  useEffect(() => {
    if (isDefault) resetMutation()
  }, [isDefault, resetMutation])
  const available = known && status.data.available
  const opensSystemSettings = known && status.data.opensSystemSettings
  const pending = makeDefault.isPending || status.isFetching
  const showWindowsGuide = openedSystemSettings && !isDefault && opensSystemSettings
  return <SettingsGroup title={t('defaultMailSection')}>
    <SettingsRow label={t('defaultMail')} description={t('defaultMailHint')} anchor="general.defaultMail">
      {isDefault ? (
        <span data-slot="default-mail-status" className="text-xs font-medium text-muted-foreground">
          {t('defaultMailCurrent')}
        </span>
      ) : (
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={!available || pending}
          onClick={() => makeDefault.mutate()}
        >
          {opensSystemSettings ? t('defaultMailOpenSettings') : t('defaultMailSet')}
        </Button>
      )}
    </SettingsRow>
    {(status.isError || makeDefault.isError) && (
      <ErrorNotice
        message={t(status.isError ? 'defaultMailReadFailed' : 'defaultMailSaveFailed')}
        detail={errorText(status.error ?? makeDefault.error)}
        actionLabel={status.isError ? t('defaultMailRetry') : undefined}
        onAction={status.isError ? () => void refetch() : undefined}
        actionDisabled={pending}
      />
    )}
    {status.isError && <p role="status" className="text-xs text-muted-foreground">{t('defaultMailUnknown')}</p>}
    {known && !available && <p data-settings-notice="" className="text-xs text-muted-foreground">{t('defaultMailUnavailable')}</p>}
    {showWindowsGuide && <p role="status" data-settings-notice="" className="text-xs text-muted-foreground">{t('defaultMailWindowsGuide')}</p>}
  </SettingsGroup>
}
