import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import { writeClipboardText } from '@/lib/clipboard'

export function CopyLoginIp({ ip }: { ip: string | null }) {
  const { t } = useTranslation('settings')
  if (!ip || ip === '*') return null
  return <Button type="button" variant="ghost" size="icon-sm" className="-my-0.5" aria-label={t('webIPCopy')}
    onClick={async () => {
      if (await writeClipboardText(ip)) toast.success(t('webIPCopied'))
      else toast.error(t('webIPCopyFailed'))
    }}>
    <HugeiconsIcon icon={Copy01Icon} className="size-3.5" aria-hidden />
  </Button>
}
