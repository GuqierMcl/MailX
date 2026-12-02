import { useEffect } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type { SaveIdentityRequest, SenderIdentity, SetDefaultIdentityRequest } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { identityKeys } from '@/lib/query-client'

/** Every account's sending addresses, kept in step across windows (identities.md). */
export function useIdentities(client: MailxClient) {
  const queryClient = useQueryClient()
  useEffect(() => client.onIdentitiesChanged((next) => {
    queryClient.setQueryData(identityKeys.list(), next)
  }), [client, queryClient])
  // Deleting a signature puts aliases that used it back on the account's.
  useEffect(() => client.onSignaturesChanged(() => {
    void queryClient.invalidateQueries({ queryKey: identityKeys.all })
  }), [client, queryClient])
  return useQuery({
    queryKey: identityKeys.list(),
    queryFn: () => client.listIdentities(),
  })
}

function useIdentityMutation<T>(run: (request: T) => Promise<SenderIdentity[]>) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: run,
    onSuccess: (next: SenderIdentity[]) => {
      queryClient.setQueryData(identityKeys.list(), next)
    },
  })
}

export function useSaveIdentity(client: MailxClient) {
  return useIdentityMutation((request: SaveIdentityRequest) => client.saveIdentity(request))
}

export function useDeleteIdentity(client: MailxClient) {
  return useIdentityMutation((id: string) => client.deleteIdentity(id))
}

export function useSetDefaultIdentity(client: MailxClient) {
  return useIdentityMutation((request: SetDefaultIdentityRequest) => client.setDefaultIdentity(request))
}
