import { invoke } from '@tauri-apps/api/core'
import { expect, it, vi } from 'vitest'
import { syncWindowTheme } from './window-host'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({}))
vi.mock('@/lib/host', () => ({ onDesktopShell: () => true, supports: () => true }))

it('only changes the material on demand and retries a failed native update', async () => {
  const command = vi.mocked(invoke).mockResolvedValue({ ok: true, data: null })
  syncWindowTheme('light', false)
  expect(command).toHaveBeenLastCalledWith('window_set_theme', { theme: 'light', windowTranslucency: false })
  syncWindowTheme('dark', false)
  expect(command).toHaveBeenLastCalledWith('window_set_theme', { theme: 'dark' })

  command.mockResolvedValueOnce({ ok: false, error: { code: 'internal' } })
  syncWindowTheme('dark', true)
  await Promise.resolve()
  syncWindowTheme('dark', true)
  expect(command).toHaveBeenNthCalledWith(3, 'window_set_theme', { theme: 'dark', windowTranslucency: true })
  expect(command).toHaveBeenNthCalledWith(4, 'window_set_theme', { theme: 'dark', windowTranslucency: true })
})
