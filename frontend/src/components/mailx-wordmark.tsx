import { cn } from '@/lib/utils'

/**
 * Pure-vector MailX wordmark paths (bespoke rounded-ribbon M-a-i-l + origami cutout X),
 * kept in lockstep with `branding/variants/wordmark-black.svg` (normalized viewBox `0 0 517 144.5`).
 */
export const MAILX_WORDMARK_SECONDARY_D =
  'M 431.255 77.416 L 392.318 122.135 A 13.5 13.5 0 0 0 393.635 141.182 A 13.5 13.5 0 0 0 412.682 139.865 L 449.155 97.975 Z M 474.745 68.584 L 513.682 23.865 A 13.5 13.5 0 0 0 512.365 4.818 A 13.5 13.5 0 0 0 493.318 6.135 L 456.845 48.025 Z'

export const MAILX_WORDMARK_PRIMARY_D =
  'M 0 131 L 0 15 A 13.5 13.5 0 0 1 22.923 5.333 L 84 64.872 L 145.077 5.333 A 13.5 13.5 0 0 1 168 15 L 168 131 A 13.5 13.5 0 0 1 141 131 L 141 47.013 L 93.423 93.392 A 13.5 13.5 0 0 1 74.577 93.392 L 27 47.013 L 27 131 A 13.5 13.5 0 0 1 0 131 Z M 184 91 A 47.5 53.5 0 1 1 279 91 A 47.5 53.5 0 1 1 184 91 Z M 210 91 A 23 29.5 0 1 0 256 91 A 23 29.5 0 1 0 210 91 Z M 258.5 130.5 L 258.5 51.5 A 13.5 13.5 0 0 1 285.5 51.5 L 285.5 130.5 A 13.5 13.5 0 0 1 258.5 130.5 Z M 303 130.5 L 303 51.5 A 13.5 13.5 0 0 1 330 51.5 L 330 130.5 A 13.5 13.5 0 0 1 303 130.5 Z M 302.5 14 A 14 14 0 1 1 330.5 14 A 14 14 0 1 1 302.5 14 Z M 347 131 L 347 15 A 13.5 13.5 0 0 1 374 15 L 374 131 A 13.5 13.5 0 0 1 347 131 Z M 392.318 23.865 A 13.5 13.5 0 0 1 393.635 4.818 A 13.5 13.5 0 0 1 412.682 6.135 L 513.682 122.135 A 13.5 13.5 0 0 1 512.365 141.182 A 13.5 13.5 0 0 1 493.318 139.865 Z'

export function MailxWordmark({
  className,
  svgClassName,
}: {
  className?: string
  svgClassName?: string
}) {
  return (
    <span
      data-slot="mailx-wordmark"
      className={cn('inline-flex shrink-0 items-center select-none', className)}
    >
      <svg
        viewBox="0 0 517 144.5"
        fill="currentColor"
        aria-hidden="true"
        focusable="false"
        className={cn('h-[1em] w-auto shrink-0', svgClassName)}
      >
        <path fillOpacity={0.58} d={MAILX_WORDMARK_SECONDARY_D} />
        <path d={MAILX_WORDMARK_PRIMARY_D} />
      </svg>
      <span className="sr-only">MailX</span>
    </span>
  )
}
