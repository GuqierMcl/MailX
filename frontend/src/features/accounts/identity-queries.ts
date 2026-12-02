import { useEffect } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type { IdentitySmtpTarget, SaveIdentitySmtpRequest, SaveIdentityRequest, SavePrimaryIdentityRequest, SenderIdentity, SetDefaultIdentityRequest } from '@/generated/accounts'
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
      void queryClient.invalidateQueries({ queryKey: identityKeys.suggestions() })
    },
  })
}

export function useSaveIdentity(client: MailxClient) {
  return useIdentityMutation((request: SaveIdentityRequest) => client.saveIdentity(request))
}

/** Update the identities cache without leaving a password in the mutation cache. */
export function useSaveIdentitySmtp(client: MailxClient) {
  const queryClient = useQueryClient()
  return async (request: SaveIdentitySmtpRequest) => {
    const identities = await client.saveIdentitySmtp(request)
    queryClient.setQueryData(identityKeys.list(), identities)
  }
}

export function useRemoveIdentitySmtp(client: MailxClient) {
  return useIdentityMutation((target: IdentitySmtpTarget) => client.removeIdentitySmtp(target))
}

export function useSavePrimaryIdentity(client: MailxClient) {
  return useIdentityMutation((request: SavePrimaryIdentityRequest) => client.saveIdentityPrimary(request))
}

export function useIdentitySuggestions(client: MailxClient) {
  return useQuery({
    queryKey: identityKeys.suggestions(),
    queryFn: () => client.listIdentitySuggestions(),
    enabled: client.available,
  })
}

export function useDismissIdentitySuggestion(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ accountId, address }: { accountId: string; address: string }) =>
      client.dismissIdentitySuggestion(accountId, address),
    onSuccess: (next) => queryClient.setQueryData(identityKeys.suggestions(), next),
  })
}

export function useDeleteIdentity(client: MailxClient) {
  return useIdentityMutation((id: string) => client.deleteIdentity(id))
}

export function useSetDefaultIdentity(client: MailxClient) {
  return useIdentityMutation((request: SetDefaultIdentityRequest) => client.setDefaultIdentity(request))
}
