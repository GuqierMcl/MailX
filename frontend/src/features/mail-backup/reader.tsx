import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useGuide } from './tour-state'
import { backupTime } from './date'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { ExportActions } from '@/features/attachment-export/actions'
import { formatSize } from '@/features/mail/format'
import { bodyDocumentUrl, bodySandbox } from '@/lib/host'
import type { BackupBody, BackupDownload, BackupMessage } from '@/lib/mail-backup'
import type { BackupHost } from './manager'
import { folderOptions } from './folders'
import type { FolderRange } from './folder-range'

type Props = BackupHost & { item: BackupMessage; sourceRange?: FolderRange; back: () => void; busy: boolean; download: (d: BackupDownload) => void }

// Keep decrypted data and grants out of the query cache, including on error.
export function Reader({ client, api, item, sourceRange, back, download, busy }: Props) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const { header, copy } = item
  const { copyId } = copy
  const backButton = useRef<HTMLButtonElement>(null)
  useEffect(() => { backButton.current?.focus({ preventScroll: true }) }, [])
  const [decrypt, setDecrypt] = useState(false)
  const [failed, setFailed] = useState(false)
  const [body, setBody] = useState<BackupBody>()
  const [links, setLinks] = useState<string[]>([])
  useEffect(() => {
    let live = true
    let issued: string | undefined
    const release = (token: string) => { void client.releaseBody(copyId, token).catch(() => undefined) }
    void api.read(copy, decrypt).then(value => {
      if (!live) return release(value.documentToken)
      issued = value.documentToken
      setBody(value)
      if (value.detail.hasHtml) void client.bodyLinks(copyId, issued).then(result => {
        if (live) setLinks(result.links.map(link => link.url))
      }).catch(() => { if (live) setFailed(true) })
    }, () => { if (live) setFailed(true) })
    return () => { live = false; if (issued) release(issued) }
  }, [client, api, copy, copyId, decrypt])
  const detail = body?.detail
  return <article ref={guide?.anchors.reader} className="flex min-w-0 flex-1 flex-col gap-2 overflow-y-auto p-1 [&>div]:shrink-0">
    <div className="flex flex-wrap items-center gap-2">
      <Button ref={backButton} variant="ghost" onClick={back}>{t('backup.back')}</Button>
      <Button variant="outline" disabled={busy} onClick={() => download({ kind: 'eml', copy })}>{t('backup.eml')}</Button>
      {header.encrypted && <Button disabled={!!guide} variant="outline" onClick={() => { setBody(undefined); setLinks([]); setFailed(false); setDecrypt(!decrypt) }}>{t(decrypt ? 'backup.lock' : 'backup.decrypt')}</Button>}
    </div>
    <header className="select-text space-y-1 text-xs wrap-anywhere">
      <h3 className="text-base font-medium"><bdi>{header.subject || t('backup.untitled')}</bdi></h3>
      <p><bdi>{header.from.name} &lt;{header.from.address}&gt;</bdi> → <bdi>{[...header.to, ...header.cc].map(a => a.address).join(', ')}</bdi></p>
      <p className="text-muted-foreground">
        {item.dateKnown ? backupTime(item.receivedAt) : t('backup.unknownTime')}
        {folderOptions(item.folders, sourceRange).map(f => <span key={f.folderId}> · <bdi title={f.original}>{f.label}</bdi></span>)}
      </p>
    </header>
    {header.encrypted && !decrypt && <p className="text-sm">{t('backup.encrypted')}</p>}
    {failed && <p role="alert">{t(decrypt ? 'backup.noKey' : 'backup.unverified')}</p>}
    {!body && !failed && <Delayed><p role="status">{t('backup.loading')}</p></Delayed>}
    {body && detail && (detail.hasHtml ? <iframe tabIndex={guide ? -1 : undefined} key={body.documentToken} className="min-h-64 w-full flex-1 rounded-lg bg-background" title={t('backup.readOnly')} sandbox={bodySandbox()} referrerPolicy="no-referrer"
      src={bodyDocumentUrl(copyId, body.documentToken, { dark: document.documentElement.classList.contains('dark'), autoSize: false })}
      onLoad={() => void client.bodyDelivered(copyId, body.documentToken).then(ok => { if (!ok) setFailed(true) }).catch(() => setFailed(true))} /> :
      <pre className="select-text whitespace-pre-wrap wrap-anywhere">{detail.text}</pre>)}
    {detail?.truncated && <p>{t('backup.truncated')}</p>}
    {!!links.length && <details><summary>{t('backup.links')}</summary><ul className="select-text text-xs wrap-anywhere">{links.map((url, i) => <li key={i}><bdi>{url}</bdi></li>)}</ul></details>}
    {detail?.attachments.map(file => <div key={file.index} className="flex flex-wrap items-center gap-2 rounded-lg bg-muted/50 p-2">
      <div className="min-w-0 flex-1 basis-40 select-text text-xs wrap-anywhere"><bdi>{file.fileName}</bdi> · {formatSize(file.size)}</div>
      <Button variant="outline" disabled={busy} onClick={() => download({ kind: 'attachment', copy, index: file.index, decrypt: detail.decrypted })}>{t('backup.download')}</Button>
      {!guide && !detail.decrypted && <ExportActions client={client} emailId={copyId} backup={copy} files={[{ id: 'backup:' + file.index, filename: file.fileName, size: file.size, mimeType: file.mimeType, isInline: false }]} />}
    </div>)}
  </article>
}
