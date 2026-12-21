import { useMemo } from 'react'
import { encodeQrMatrix } from './totp-qr'

/**
 * Renders an offline SVG QR code for a TOTP `otpauth://` URI with a 4-module
 * quiet zone so standard authenticator apps scan reliably in both light and dark themes.
 */
export function TotpQrCode({ uri, label, size = 168 }: { uri: string; label: string; size?: number }) {
  const { path, viewBox } = useMemo(() => {
    const matrix = encodeQrMatrix(uri)
    if (!matrix) return { path: null, viewBox: '0 0 1 1' }
    const quiet = 4
    const dim = matrix.length + quiet * 2
    const segments: string[] = []
    for (let y = 0; y < matrix.length; y += 1) {
      for (let x = 0; x < matrix.length; x += 1) {
        if (matrix[y][x]) {
          segments.push(`M${x + quiet},${y + quiet}h1v1h-1z`)
        }
      }
    }
    return { path: segments.join(''), viewBox: `0 0 ${dim} ${dim}` }
  }, [uri])

  if (!path) return null

  return (
    <div className="inline-flex rounded-xl bg-white p-2 shadow-xs ring-1 ring-black/10">
      <svg
        role="img"
        data-testid="totp-qr-code"
        aria-label={label}
        viewBox={viewBox}
        width={size}
        height={size}
        shapeRendering="crispEdges"
        className="block"
      >
        <rect width="100%" height="100%" fill="#ffffff" />
        <path d={path} fill="#111111" />
      </svg>
    </div>
  )
}
