import { useTranslation } from 'react-i18next'
import { FailureBoundary } from '@/components/failure-boundary'
import type { EmailDetail } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'

function ReceivedAsHint({ email, detail = false }: { email: EmailDetail; detail?: boolean }) {
  const { t } = useTranslation('mail')
  const address = email.receivedAs
  if (typeof address !== 'string' || !address.trim()) return null
  const text = t('receivedAs', { address })
  if (detail) {
    return <dd className="col-start-2 min-w-0 break-all text-xs text-muted-foreground select-text">{text}</dd>
  }
  return <div className="break-all text-xs text-muted-foreground select-text">{text}</div>
}

export function ReceivedAs({ email, client, detail = false }: { email: EmailDetail; client: MailxClient; detail?: boolean }) {
  return (
    <FailureBoundary area="readingPane" resetKey={email.summary.id} onFailure={reportFailureTo(client)}>
      <ReceivedAsHint email={email} detail={detail} />
    </FailureBoundary>
  )
}
