import { render, screen } from '@/test/render'
import { describe, expect, it } from 'vitest'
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
    // Margin centering snaps to integer device pixels; -50% translate blurs odd viewports at 1x.
    expect(outer?.className).toContain('m-auto')
    expect(outer?.className).not.toContain('-translate-x-1/2')
    expect(inner.className).toContain('m-auto')
    expect(inner.className).not.toContain('-translate-x-1/2')
  })
})
