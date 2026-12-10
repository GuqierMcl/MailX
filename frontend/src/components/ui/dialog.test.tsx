import { render, screen } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { Dialog, DialogContent, DialogTitle } from './dialog'
import { AlertDialog, AlertDialogContent, AlertDialogTitle } from './alert-dialog'

describe('nested dialogs', () => {
  it('marks the outer dialog so it dims while a confirmation is open on top of it', async () => {
    render(
      <Dialog open>
        <DialogContent>
          <DialogTitle>外层</DialogTitle>
          <AlertDialog open>
            <AlertDialogContent><AlertDialogTitle>确认</AlertDialogTitle></AlertDialogContent>
          </AlertDialog>
        </DialogContent>
      </Dialog>,
    )
    const inner = await screen.findByRole('alertdialog', { name: '确认' })
    const outer = screen.getByText('外层').closest('[data-slot="dialog-content"]')
    expect(outer).toHaveAttribute('data-nested-dialog-open')
    expect(outer?.className).toContain('data-nested-dialog-open:after:bg-black/35')
    expect(inner).toHaveAttribute('data-nested')

    // Center via a full-screen flex Viewport + popup m-auto: avoids both -50% translate
    // subpixel blur on 1x odd viewports and WebKit's fixed top-0/bottom-0/h-fit full-height stretch.
    const outerViewport = outer?.closest('[data-slot="dialog-viewport"]')
    const innerViewport = inner.closest('[data-slot="alert-dialog-viewport"]')
    for (const viewport of [outerViewport, innerViewport]) {
      expect(viewport?.className).toContain('fixed')
      expect(viewport?.className).toContain('inset-0')
      expect(viewport?.className).toContain('flex')
    }
    for (const popup of [outer, inner]) {
      expect(popup?.className).toContain('m-auto')
      expect(popup?.className).not.toContain('-translate-x-1/2')
      expect(popup?.className).not.toContain('top-0')
      expect(popup?.className).not.toContain('bottom-0')
      expect(popup?.className).not.toContain('h-fit')
    }
  })

  it('dismisses Dialog on viewport outside click without dismissing AlertDialog', async () => {
    const onDialogOpenChange = vi.fn()
    const onAlertOpenChange = vi.fn()
    const { unmount } = render(
      <Dialog open onOpenChange={onDialogOpenChange}>
        <DialogContent><DialogTitle>普通弹窗</DialogTitle></DialogContent>
      </Dialog>,
    )
    const dialogViewport = screen.getByRole('dialog', { name: '普通弹窗' }).closest('[data-slot="dialog-viewport"]')!
    await userEvent.click(dialogViewport)
    expect(onDialogOpenChange).toHaveBeenCalledWith(false, expect.anything())
    unmount()

    render(
      <AlertDialog open onOpenChange={onAlertOpenChange}>
        <AlertDialogContent><AlertDialogTitle>确认弹窗</AlertDialogTitle></AlertDialogContent>
      </AlertDialog>,
    )
    const alertViewport = screen.getByRole('alertdialog', { name: '确认弹窗' }).closest('[data-slot="alert-dialog-viewport"]')!
    await userEvent.click(alertViewport)
    expect(onAlertOpenChange).not.toHaveBeenCalled()
  })
})
