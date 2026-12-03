import { useEffect } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type { SaveSignatureRequest, SetAccountSignatureRequest, SetDefaultSignatureRequest, SignatureImage, SignaturesState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { signatureKeys } from '@/lib/query-client'
import { stageSourceSignatureImages } from './signature-source-images'

/** Reads global signatures and per-account defaults, staying synced across windows. */
export function useSignatures(client: MailxClient) {
  const queryClient = useQueryClient()
  useEffect(() => client.onSignaturesChanged((next) => {
    queryClient.setQueryData(signatureKeys.state(), next)
  }), [client, queryClient])
  return useQuery({
    queryKey: signatureKeys.state(),
    queryFn: () => client.listSignatures(),
  })
}

/** A save plus the pictures the signature already stores, which count toward the image limits. */
export type SaveSignatureCall = { request: SaveSignatureRequest; existingImages?: SignatureImage[] }

export function useSaveSignature(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    // Source signatures may carry embedded `data:` pictures; the core only stores `cid:` references,
    // so they are validated and staged here first.
    mutationFn: async ({ request, existingImages }: SaveSignatureCall) =>
      client.saveSignature(await stageSourceSignatureImages(client, request, existingImages)),
    onSuccess: (next: SignaturesState) => {
      queryClient.setQueryData(signatureKeys.state(), next)
    },
  })
}

export function useDeleteSignature(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: string) => client.deleteSignature(id),
    onSuccess: (next: SignaturesState) => {
      queryClient.setQueryData(signatureKeys.state(), next)
    },
  })
}

export function useSetDefaultSignature(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (request: SetDefaultSignatureRequest) => client.setDefaultSignature(request),
    onSuccess: (next: SignaturesState) => {
      queryClient.setQueryData(signatureKeys.state(), next)
    },
  })
}

export function useSetAccountSignature(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (request: SetAccountSignatureRequest) => client.setAccountDefaultSignature(request),
    onSuccess: (next: SignaturesState) => {
      queryClient.setQueryData(signatureKeys.state(), next)
    },
  })
}
