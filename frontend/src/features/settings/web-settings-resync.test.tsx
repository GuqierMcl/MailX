import { QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, renderHook, screen, waitFor } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { Workbench } from '@/features/mail/workbench'
import type { SettingsSnapshot } from '@/generated/accounts'
import { createQueryClient, settingsKeys } from '@/lib/query-client'
import { committedSettings, settingsSession } from '@/lib/settings-cache'
import { mockResync } from '@/test/resync'
import { withTitleBar } from '@/test/title-bar'
import { useUpdateAppearance, useUpdateGeneral } from './settings-queries'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  transport: 'http',
}))

function pendingSnapshot() {
  let resolve!: (snapshot: SettingsSnapshot) => void
  const promise = new Promise<SettingsSnapshot>((done) => { resolve = done })
  return { promise, resolve }
}

async function mountWorkbench(accounts = [exampleAccount()]) {
  const cache = createQueryClient()
  const client = testClient(accounts)
  const resync = mockResync(client)
  const initial = { ...await client.getSettings(), revision: 5 }
  let stored = initial
  client.getSettings.mockClear().mockImplementation(async () => stored)
  client.updateSettings.mockImplementation(async ({ appearance, general }) => {
    stored = {
      ...stored, revision: stored.revision + 1,
      settings: { ...stored.settings, appearance: appearance ?? stored.settings.appearance, general: general ?? stored.settings.general },
    }
    return stored
  })
  const read = () => cache.getQueryData<SettingsSnapshot>(settingsKeys.all)!
  const { result } = renderHook(() => ({ appearance: useUpdateAppearance(client), general: useUpdateGeneral(client) }), {
    wrapper: ({ children }) => (
      <QueryClientProvider client={cache}>
        {withTitleBar(<Workbench client={client} />)}
        {children}
      </QueryClientProvider>
    ),
  })
  await waitFor(() => expect(read()?.revision).toBe(5))
  const reconnect = (snapshot: SettingsSnapshot) => {
    stored = snapshot
    act(resync)
  }
  const persist = (snapshot: SettingsSnapshot) => { stored = snapshot }
  return { cache, client, initial, read, reconnect, result, persist }
}

it('establishes revision zero on reconnect, ignores older reads and merges subsequent edits with the restarted settings', async () => {
  const { cache, client, initial, read, reconnect, result } = await mountWorkbench()
  const stale = pendingSnapshot()
  client.getSettings.mockReturnValueOnce(stale.promise)
  act(() => client.onSettingsChanged.mock.lastCall![0]({ revision: 6 }))
  const epoch = settingsSession(cache)
  const appearance = { ...initial.settings.appearance, accentColor: '#16a34a' }
  reconnect({ ...initial, revision: 0, settings: { ...initial.settings, appearance } })
  expect(settingsSession(cache)).not.toBe(epoch)
  expect(committedSettings(cache)).toBeUndefined()
  await waitFor(() => expect(read().revision).toBe(0))
  await act(async () => stale.resolve({ ...initial, revision: 6 }))
  expect(read().settings.appearance).toEqual(appearance)
  await act(async () => { await result.current.appearance.mutateAsync({ theme: 'dark' }) })
  expect(client.updateSettings).toHaveBeenCalledExactlyOnceWith({ appearance: { ...appearance, theme: 'dark' } })
  expect(read().revision).toBe(1)
  expect(read().settings.appearance.theme).toBe('dark')
})

it('keeps optimistic edits through two reconnects and waits for the current baseline before replacing a section', async () => {
  const { client, initial, read, reconnect, result } = await mountWorkbench()
  const previous = pendingSnapshot()
  const latest = pendingSnapshot()
  client.getSettings.mockReturnValueOnce(previous.promise).mockReturnValueOnce(latest.promise)
  reconnect(initial)
  await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(2))
  act(() => result.current.appearance.mutate({ theme: 'dark' }))
  await waitFor(() => expect(read().settings.appearance.theme).toBe('dark'))
  const appearance = { ...initial.settings.appearance, interfaceFont: 'New font' }
  const current = { ...initial, revision: 0, settings: { ...initial.settings, appearance } }
  reconnect(current)
  await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(3))
  await act(async () => previous.resolve({ ...initial, revision: 9 }))
  expect(client.updateSettings).not.toHaveBeenCalled()
  expect(read().settings.appearance.theme).toBe('dark')
  await act(async () => latest.resolve(current))
  await waitFor(() => expect(read().revision).toBe(1))
  expect(client.updateSettings).toHaveBeenCalledExactlyOnceWith({ appearance: { ...appearance, theme: 'dark' } })
  expect(read().settings.appearance).toEqual({ ...appearance, theme: 'dark' })
})

it('reconciles a save spanning an ordinary disconnect before sending a queued edit in the same section', async () => {
  const { cache, client, initial, read, reconnect, result, persist } = await mountWorkbench()
  const firstSave = pendingSnapshot()
  client.updateSettings.mockReturnValueOnce(firstSave.promise)
  act(() => result.current.appearance.mutate({ theme: 'dark' }))
  await waitFor(() => expect(client.updateSettings).toHaveBeenCalledOnce())
  reconnect(initial)
  await waitFor(() => expect(committedSettings(cache)).toBeDefined())
  expect(read().settings.appearance.theme).toBe('dark')
  const appearance = { ...initial.settings.appearance, theme: 'dark' as const }
  const saved = { ...initial, revision: 6, settings: { ...initial.settings, appearance } }
  const confirmation = pendingSnapshot()
  client.getSettings.mockReturnValueOnce(confirmation.promise)
  persist(saved)
  await act(async () => firstSave.resolve(saved))
  await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(3))
  act(() => result.current.appearance.mutate({ accentColor: '#2563eb' }))
  await waitFor(() => expect(read().settings.appearance.accentColor).toBe('#2563eb'))
  expect(client.updateSettings).toHaveBeenCalledOnce()
  await act(async () => confirmation.resolve(saved))
  await waitFor(() => expect(read().revision).toBe(7))
  expect(client.updateSettings).toHaveBeenCalledTimes(2)
  expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: { ...appearance, accentColor: '#2563eb' } })
  expect(read().settings.appearance).toEqual({ ...appearance, accentColor: '#2563eb' })
})

it('refetches the committed section before another edit if confirmation of a pre-reconnect save failed', async () => {
  const { cache, client, initial, read, reconnect, result, persist } = await mountWorkbench()
  const firstSave = pendingSnapshot()
  client.updateSettings.mockReturnValueOnce(firstSave.promise)
  act(() => result.current.appearance.mutate({ theme: 'dark' }))
  await waitFor(() => expect(client.updateSettings).toHaveBeenCalledOnce())
  reconnect(initial)
  await waitFor(() => expect(committedSettings(cache)).toBeDefined())
  const earlierRead = pendingSnapshot()
  client.getSettings.mockReturnValueOnce(earlierRead.promise).mockRejectedValueOnce(new Error('confirmation failed'))
  act(() => client.onSettingsChanged.mock.lastCall![0]({ revision: 5 }))
  const appearance = { ...initial.settings.appearance, theme: 'dark' as const }
  const saved = { ...initial, revision: 6, settings: { ...initial.settings, appearance } }
  persist(saved)
  await act(async () => firstSave.resolve(saved))
  await waitFor(() => expect(result.current.appearance.isSuccess).toBe(true))
  await act(async () => earlierRead.resolve(initial))
  expect(committedSettings(cache)).toBeUndefined()

  const fresh = pendingSnapshot()
  client.getSettings.mockReturnValueOnce(fresh.promise)
  act(() => result.current.appearance.mutate({ accentColor: '#2563eb' }))
  await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(5))
  expect(client.updateSettings).toHaveBeenCalledOnce()
  await act(async () => fresh.resolve(saved))
  await waitFor(() => expect(read().revision).toBe(7))
  expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: { ...appearance, accentColor: '#2563eb' } })
  expect(read().settings.appearance).toEqual({ ...appearance, accentColor: '#2563eb' })
})

it('rejects the old process save reply and retires only its optimistic edit after the new baseline arrives', async () => {
  const { client, initial, read, reconnect, result } = await mountWorkbench()
  const oldSave = pendingSnapshot()
  client.updateSettings.mockReturnValueOnce(oldSave.promise)
  act(() => result.current.appearance.mutate({ theme: 'dark' }))
  await waitFor(() => expect(client.updateSettings).toHaveBeenCalledOnce())
  act(() => result.current.appearance.mutate({ accentColor: '#2563eb' }))
  await waitFor(() => expect(read().settings.appearance.accentColor).toBe('#2563eb'))
  const appearance = { ...initial.settings.appearance, interfaceFont: 'New font' }
  reconnect({ ...initial, revision: 0, settings: { ...initial.settings, appearance } })
  await waitFor(() => expect(read().revision).toBe(0))
  expect(read().settings.appearance).toEqual({ ...appearance, theme: 'dark', accentColor: '#2563eb' })
  await act(async () => oldSave.resolve({ ...initial, revision: 6 }))
  await waitFor(() => expect(read().revision).toBe(1))
  expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: { ...appearance, accentColor: '#2563eb' } })
  expect(read().settings.appearance).toEqual({ ...appearance, accentColor: '#2563eb' })
})

it('retries a failed baseline read before the next save and never fills sibling fields from stale settings', async () => {
  const { client, initial, read, reconnect, result } = await mountWorkbench()
  const general = { ...initial.settings.general, singleKeyShortcuts: false }
  client.getSettings.mockRejectedValueOnce(new Error('offline')).mockRejectedValueOnce(new Error('still offline'))
  reconnect({ ...initial, revision: 0, settings: { ...initial.settings, general } })
  await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(2))
  await act(async () => { await expect(result.current.general.mutateAsync({ startupView: 'now' })).rejects.toThrow('still offline') })
  expect(client.updateSettings).not.toHaveBeenCalled()
  await act(async () => { await result.current.general.mutateAsync({ startupView: 'now' }) })
  expect(client.updateSettings).toHaveBeenCalledExactlyOnceWith({ general: { ...general, startupView: 'now' } })
  expect(read().revision).toBe(1)
})

it('merges only the onboarding language selection into the general preferences read after reconnect', async () => {
  const { client, initial, reconnect } = await mountWorkbench([])
  fireEvent.click(await screen.findByRole('button', { name: '切换语言' }))
  const english = await screen.findByRole('button', { name: 'English' })
  const fresh = pendingSnapshot()
  client.getSettings.mockReturnValueOnce(fresh.promise)
  const general = { ...initial.settings.general, startupView: 'now' as const, singleKeyShortcuts: false }
  const restarted = { ...initial, revision: 0, settings: { ...initial.settings, general } }
  reconnect(restarted)
  await waitFor(() => expect(client.getSettings).toHaveBeenCalledTimes(2))
  fireEvent.click(english)
  expect(client.updateSettings).not.toHaveBeenCalled()
  await act(async () => fresh.resolve(restarted))
  await waitFor(() => expect(client.updateSettings).toHaveBeenCalledExactlyOnceWith({ general: { ...general, language: 'en' } }))
})
