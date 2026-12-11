import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type {
  DeleteOpenPgpKeyRequest,
  GenerateOpenPgpKeyRequest,
  ImportOpenPgpKeysRequest,
  LookupOpenPgpKeyRequest,
  OpenPgpGenerateResult,
  OpenPgpImportResult,
  OpenPgpState,
  RevokeOpenPgpKeyRequest,
  SetOpenPgpExpiryRequest,
  SetOpenPgpSenderDefaultsRequest,
  SetOpenPgpSenderKeyRequest,
} from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { openPgpKeys } from '@/lib/query-client'

/** Stored OpenPGP keys, the user's own addresses and their personal keys. */
export function useOpenPgpState(client: MailxClient) {
  return useQuery({ queryKey: openPgpKeys.state(), queryFn: () => client.openPgpState() })
}

/**
 * A key manager mutation: stores the new state it returns and refreshes what
 * follows the stored keys (the composer's key status always; open messages
 * when keys that decrypt or verify them change).
 */
function useKeyMutation<T, R>(run: (request: T) => Promise<R>, state: (result: R) => OpenPgpState, refreshMessages: boolean) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: run,
    onSuccess: (result: R) => {
      queryClient.setQueryData(openPgpKeys.state(), state(result))
      if (refreshMessages) void queryClient.invalidateQueries({ queryKey: openPgpKeys.messages() })
      void queryClient.invalidateQueries({ queryKey: openPgpKeys.composeAll() })
    },
  })
}

const itself = (state: OpenPgpState) => state

export const useImportOpenPgpKeys = (client: MailxClient) =>
  useKeyMutation((request: ImportOpenPgpKeysRequest) => client.importOpenPgpKeys(request), (result: OpenPgpImportResult) => result.state, true)
export const useGenerateOpenPgpKey = (client: MailxClient) =>
  useKeyMutation((request: GenerateOpenPgpKeyRequest) => client.generateOpenPgpKey(request), (result: OpenPgpGenerateResult) => result.state, false)
export const useDeleteOpenPgpKey = (client: MailxClient) =>
  useKeyMutation((request: DeleteOpenPgpKeyRequest) => client.deleteOpenPgpKey(request), itself, true)
export const useRevokeOpenPgpKey = (client: MailxClient) =>
  useKeyMutation((request: RevokeOpenPgpKeyRequest) => client.revokeOpenPgpKey(request), itself, true)
export const useSetOpenPgpExpiry = (client: MailxClient) =>
  useKeyMutation((request: SetOpenPgpExpiryRequest) => client.setOpenPgpExpiry(request), itself, false)
export const useSetOpenPgpSenderKey = (client: MailxClient) =>
  useKeyMutation((request: SetOpenPgpSenderKeyRequest) => client.setOpenPgpSenderKey(request), itself, false)
export const useSetOpenPgpSenderDefaults = (client: MailxClient) =>
  useKeyMutation((request: SetOpenPgpSenderDefaultsRequest) => client.setOpenPgpSenderDefaults(request), itself, false)

export function useLookupOpenPgpKey(client: MailxClient) {
  return useMutation({ mutationFn: (request: LookupOpenPgpKeyRequest) => client.lookupOpenPgpKey(request) })
}

/** `ABCD 1234 …`: a fingerprint in groups of four, as other OpenPGP apps show it. */
export function formatFingerprint(fingerprint: string): string {
  return fingerprint.match(/.{1,4}/g)?.join(' ') ?? fingerprint
}

/** Reads a picked key file for transport: base64 of its bytes, armored or binary. */
export async function readKeyFile(file: Blob): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer())
  let binary = ''
  for (let index = 0; index < bytes.length; index += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(index, index + 0x8000))
  }
  return btoa(binary)
}
