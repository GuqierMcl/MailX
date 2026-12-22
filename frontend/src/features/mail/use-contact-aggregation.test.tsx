import { QueryClientProvider } from '@tanstack/react-query'
import { act, renderHook, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import type { EmailSummary } from '@/generated/accounts'
import { createQueryClient } from '@/lib/query-client'
import { useContactAggregation } from './use-contact-aggregation'

describe('grouping mode changes', () => {
  it('preserves the scoped rule and restores its former mode on undo', async () => {
    const client = testClient()
    client.listContactAggregations.mockResolvedValue([{
      address: 'relay@example.com', name: 'Alice', senderName: 'Alice', customName: 'Team',
      messageCount: 2, latestReceivedAt: null, createdAt: '',
    }])
    client.setContactAggregation.mockResolvedValueOnce([{
      address: 'relay@example.com', senderName: 'Alice', customName: 'Team',
    }])
    const success = vi.spyOn(toast, 'success')
    const target = {
      from: { address: 'relay@example.com', name: 'Alice' },
      senderGroup: { address: 'relay@example.com', senderName: 'Alice', customName: 'Team', total: 2, unread: 0 },
    } as EmailSummary
    const queryClient = createQueryClient()
    const { result } = renderHook(() => useContactAggregation(client), {
      wrapper: ({ children }) => <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>,
    })
    await waitFor(() => expect(result.current.findMatchingRule(target.from)).not.toBeNull())
    act(() => result.current.setGroupBySubject(target, true))
    await waitFor(() => expect(client.setContactAggregation).toHaveBeenCalledWith('relay@example.com', true, {
      senderName: 'Alice', customName: 'Team', groupBySubject: true,
    }))
    await waitFor(() => expect(success).toHaveBeenCalled())
    const action = success.mock.calls[0][1]?.action
    expect(action).toBeDefined()
    act(() => action!.onClick())
    await waitFor(() => expect(client.setContactAggregation).toHaveBeenLastCalledWith('relay@example.com', true, {
      senderName: 'Alice', customName: 'Team', groupBySubject: false,
    }))
    success.mockRestore()
  })
})
