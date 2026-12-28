import { useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Copy01Icon, Delete02Icon, FileImportIcon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import type { SmimeCertificateInfo } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { writeClipboardText } from '@/lib/clipboard'
import { smimeKeys } from '@/lib/query-client'
import { SettingsDisclosure, SettingsLoadError } from './settings-layout'

async function fileBase64(file: File): Promise<string> {
  if (file.size > 8 * 1024 * 1024) throw new Error('too large')
  const bytes = new Uint8Array(await file.arrayBuffer())
  let binary = ''
  for (let index = 0; index < bytes.length; index += 8192) binary += String.fromCharCode(...bytes.subarray(index, index + 8192))
  return btoa(binary)
}

type CertificateFileKind = 'pfx' | 'pkcs7' | 'pem' | 'der' | 'unknown'

function certificateFileKind(file: File | null): CertificateFileKind {
  if (!file) return 'unknown'
  const extension = file.name.split('.').pop()?.toLowerCase() ?? ''
  if (extension === 'pfx' || extension === 'p12') return 'pfx'
  if (extension === 'p7s' || extension === 'p7b' || extension === 'p7c') return 'pkcs7'
  if (extension === 'der' || extension === 'cer') return 'der'
  if (extension === 'pem' || extension === 'crt' || extension === 'key') return 'pem'
  return 'unknown'
}

export function SmimePane({ client }: { client: MailxClient }) {
  useTranslation()
  const queryClient = useQueryClient()
  const query = useQuery({ queryKey: smimeKeys.state, queryFn: () => client.smimeState() })
  const [now] = useState(() => Date.now())
  const [name, setName] = useState('')
  const [trustCa, setTrustCa] = useState(false)
  const [password, setPassword] = useState('')
  const [certificate, setCertificate] = useState<File | null>(null)
  const fileKind = certificateFileKind(certificate)
  const publicOnly = fileKind === 'pkcs7'
  const pfx = fileKind === 'pfx'
  const [privateKey, setPrivateKey] = useState<File | null>(null)
  const [removing, setRemoving] = useState<SmimeCertificateInfo | null>(null)
  const certificateInput = useRef<HTMLInputElement>(null)
  const keyInput = useRef<HTMLInputElement>(null)
  const invalidate = () => queryClient.invalidateQueries({ queryKey: smimeKeys.all })
  const importMutation = useMutation({
    mutationFn: async () => {
      if (!certificate) throw new Error('missing certificate')
      return client.importSmimeCertificate({ source: {
        name: name.trim() || certificate.name,
        certificateBase64: await fileBase64(certificate),
        ...(privateKey && !pfx && !publicOnly ? { privateKeyBase64: await fileBase64(privateKey) } : {}),
        password: !publicOnly && password ? password : null,
        trustCa,
      } })
    },
    onSuccess: () => {
      setPassword(''); setCertificate(null); setPrivateKey(null)
      if (certificateInput.current) certificateInput.current.value = ''
      if (keyInput.current) keyInput.current.value = ''
      toast.success(t('settings:smime.imported'))
      void invalidate()
    },
  })
  const deleteMutation = useMutation({
    mutationFn: (certificate: SmimeCertificateInfo) => client.deleteSmimeCertificate(certificate.id, certificate.hasPrivateKey),
    onSuccess: () => { setRemoving(null); void invalidate() },
  })
  if (query.isPending) return null
  if (query.isError) return <SettingsLoadError error={query.error} onRetry={() => void query.refetch()} disabled={query.isFetching} />
  const copyCertificate = async (certificate: SmimeCertificateInfo) => {
    try {
      const pem = (await client.exportSmimeCertificate(certificate.id)).pemChain
      if (await writeClipboardText(pem)) toast.success(t('settings:smime.copied'))
      else toast.error(t('common:copyFailed'))
    } catch (cause) { toast.error(errorText(cause)) }
  }
  return (
    <>
      <SettingsDisclosure
        title={t('settings:smime.title')}
        anchor="encryption.smime"
        childAnchors={['encryption.smime']}
      >
        <p className="pt-4 pb-1 text-xs leading-relaxed text-muted-foreground">{t('settings:smime.description')}</p>
        <div className="grid gap-4 py-4 sm:grid-cols-2">
          <div className="space-y-2 sm:col-span-2">
            <Label htmlFor="smime-name">{t('settings:smime.name')}</Label>
            <Input id="smime-name" value={name} onChange={(event) => setName(event.target.value)} maxLength={120} />
          </div>
          <p className="text-sm text-muted-foreground sm:col-span-2">{t('settings:smime.autoDetectHint')}</p>
          <label className="flex items-center gap-2 self-end pb-2 text-sm">
            <Switch checked={trustCa} onCheckedChange={(checked) => { setTrustCa(checked); setPrivateKey(null); setPassword(''); if (keyInput.current) keyInput.current.value = '' }} /> {t('settings:smime.trustCa')}
          </label>
          <div className="space-y-2">
            <Label htmlFor="smime-certificate">{t('settings:smime.certificate')}</Label>
            <Input ref={certificateInput} id="smime-certificate" type="file" accept=".pem,.crt,.cer,.der,.pfx,.p12,.p7s,.p7b,.p7c" onChange={(event) => {
              setCertificate(event.target.files?.[0] ?? null)
              setPrivateKey(null)
              setPassword('')
              if (keyInput.current) keyInput.current.value = ''
            }} />
            {certificate && <p className="text-xs text-muted-foreground">{t(`settings:smime.detected_${fileKind}`)}</p>}
          </div>
          {!pfx && !publicOnly && !trustCa && (
            <div className="space-y-2">
              <Label htmlFor="smime-key">{t('settings:smime.privateKey')}</Label>
              <Input ref={keyInput} id="smime-key" type="file" accept=".pem,.key,.der" onChange={(event) => setPrivateKey(event.target.files?.[0] ?? null)} />
            </div>
          )}
          {!publicOnly && !trustCa && (
            <div className="space-y-2">
              <Label htmlFor="smime-password">{t('settings:smime.password')}</Label>
              <Input id="smime-password" type="password" autoComplete="off" value={password} onChange={(event) => setPassword(event.target.value)} />
            </div>
          )}
          <div className="sm:col-span-2">
            <Button onClick={() => importMutation.mutate()} disabled={!certificate || importMutation.isPending}>
              <HugeiconsIcon icon={FileImportIcon} strokeWidth={2} /> {t('settings:smime.import')}
            </Button>
          </div>
          {importMutation.isError && <div className="sm:col-span-2"><ErrorNotice message={t('settings:smime.importFailed')} detail={errorText(importMutation.error)} /></div>}
        </div>
        <ul className="divide-y border-t">
          {(query.data ?? []).map((certificate) => (
            <li key={certificate.id} className="flex items-start gap-3 py-3">
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2"><span className="truncate text-sm font-medium">{certificate.name}</span>
                  {certificate.trustCa && <Badge variant="secondary">CA</Badge>}
                  {certificate.hasPrivateKey && <Badge variant="secondary">{t('settings:smime.privateKeyBadge')}</Badge>}
                  {new Date(certificate.notAfter).getTime() < now && <Badge variant="destructive">{t('settings:smime.expiredBadge')}</Badge>}
                </div>
                <p className="truncate text-xs text-muted-foreground">{certificate.emailAddresses.join(', ') || certificate.subject}</p>
                <p className="font-mono text-[11px] break-all text-muted-foreground">{certificate.fingerprintSha256}</p>
                <p className="text-xs text-muted-foreground">{t('settings:smime.expires')}: {new Date(certificate.notAfter).toLocaleDateString()}</p>
              </div>
              <Button variant="ghost" size="icon-sm" aria-label={t('settings:smime.copy')} onClick={() => void copyCertificate(certificate)}><HugeiconsIcon icon={Copy01Icon} /></Button>
              <Button variant="ghost" size="icon-sm" aria-label={t('settings:smime.delete')} onClick={() => setRemoving(certificate)}><HugeiconsIcon icon={Delete02Icon} /></Button>
            </li>
          ))}
        </ul>
      </SettingsDisclosure>
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader><AlertDialogTitle>{t('settings:smime.delete')}</AlertDialogTitle>
            <AlertDialogDescription>{removing?.hasPrivateKey ? t('settings:smime.deleteSecretHint') : t('settings:smime.deleteHint')}</AlertDialogDescription>
          </AlertDialogHeader>
          {deleteMutation.isError && <ErrorNotice message={t('settings:smime.delete')} detail={errorText(deleteMutation.error)} />}
          <AlertDialogFooter><AlertDialogCancel>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={deleteMutation.isPending} onClick={() => removing && deleteMutation.mutate(removing)}>{t('settings:smime.delete')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
