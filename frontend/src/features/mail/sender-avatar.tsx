import { createContext, memo, useContext, useMemo, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import type { MailAddress } from '@/generated/accounts'
import { Avatar, AvatarFallback, AvatarImage } from '@/components/ui/avatar'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { avatarHue, avatarImageClass, initials } from './format'

type AvatarSource = { client: MailxClient; enabled: boolean }

const AvatarSourceContext = createContext<AvatarSource | null>(null)

/** Lets every `SenderAvatar` below look up real avatars when sender avatars are enabled. */
export function AvatarSourceProvider({ client, enabled, children }: AvatarSource & { children: ReactNode }) {
  const value = useMemo(() => ({ client, enabled }), [client, enabled])
  return <AvatarSourceContext.Provider value={value}>{children}</AvatarSourceContext.Provider>
}

/** Mounted only while sender avatars are enabled, avoiding idle QueryObservers on virtual rows. */
function FetchedAvatarImage({ client, accountId, normalized }: {
  client: MailxClient
  accountId: string
  normalized: string
}) {
  const query = useQuery({
    queryKey: ['avatar', normalized],
    queryFn: () => client.getAvatar(accountId, normalized),
    staleTime: 60 * 60 * 1000,
    gcTime: 60 * 60 * 1000,
  })
  if (!query.data) return null
  return (
    <AvatarImage
      src={`data:${query.data.mimeType};base64,${query.data.data}`}
      alt=""
      className={avatarImageClass(query.data.kind)}
    />
  )
}

type SenderAvatarProps = {
  sender: MailAddress
  accountId: string
  size?: 'default' | 'sm' | 'lg'
  className?: string
}

/** A stable color per sender, so the same person looks the same everywhere. */
export const SenderAvatar = memo(function SenderAvatar({ sender, accountId, size = 'default', className }: SenderAvatarProps) {
  const source = useContext(AvatarSourceContext)
  const normalized = sender.address.trim().toLowerCase()
  const fetchEnabled = Boolean(source?.enabled) && Boolean(accountId) && normalized.includes('@')
  return (
    <Avatar size={size} className={className}>
      {fetchEnabled && source && (
        <FetchedAvatarImage client={source.client} accountId={accountId} normalized={normalized} />
      )}
      <AvatarFallback
        className={cn('text-white')}
        style={{ backgroundColor: `hsl(${avatarHue(sender.address)} 45% 42%)` }}
      >
        {initials(sender)}
      </AvatarFallback>
    </Avatar>
  )
}, (prev, next) => (
  prev.sender.address === next.sender.address
  && prev.sender.name === next.sender.name
  && prev.accountId === next.accountId
  && prev.size === next.size
  && prev.className === next.className
))
