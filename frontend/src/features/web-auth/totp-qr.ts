/**
 * Offline, zero-dependency ISO/IEC 18004 QR Code encoder (Byte mode, ECC Level L,
 * Versions 1–10, up to 271 UTF-8 bytes) for rendering TOTP `otpauth://` URIs
 * without ever transmitting secrets to an external QR service.
 */

type VersionSpec = {
  version: number
  size: number
  eccPerBlock: number
  blocks: readonly { count: number; dataCodewords: number }[]
  alignments: readonly number[]
}

const VERSIONS: readonly VersionSpec[] = [
  { version: 1, size: 21, eccPerBlock: 7, blocks: [{ count: 1, dataCodewords: 19 }], alignments: [] },
  { version: 2, size: 25, eccPerBlock: 10, blocks: [{ count: 1, dataCodewords: 34 }], alignments: [6, 18] },
  { version: 3, size: 29, eccPerBlock: 15, blocks: [{ count: 1, dataCodewords: 55 }], alignments: [6, 22] },
  { version: 4, size: 33, eccPerBlock: 20, blocks: [{ count: 1, dataCodewords: 80 }], alignments: [6, 26] },
  { version: 5, size: 37, eccPerBlock: 26, blocks: [{ count: 1, dataCodewords: 108 }], alignments: [6, 30] },
  { version: 6, size: 41, eccPerBlock: 18, blocks: [{ count: 2, dataCodewords: 68 }], alignments: [6, 34] },
  { version: 7, size: 45, eccPerBlock: 20, blocks: [{ count: 2, dataCodewords: 78 }], alignments: [6, 22, 38] },
  { version: 8, size: 49, eccPerBlock: 24, blocks: [{ count: 2, dataCodewords: 97 }], alignments: [6, 24, 42] },
  { version: 9, size: 53, eccPerBlock: 30, blocks: [{ count: 2, dataCodewords: 116 }], alignments: [6, 26, 46] },
  { version: 10, size: 57, eccPerBlock: 18, blocks: [{ count: 2, dataCodewords: 68 }, { count: 2, dataCodewords: 69 }], alignments: [6, 28, 50] },
]

function gfMultiply(x: number, y: number): number {
  let z = 0
  for (let i = 7; i >= 0; i -= 1) {
    z = (z << 1) ^ ((z >>> 7) * 0x11d)
    z ^= ((y >>> i) & 1) * x
  }
  return z
}

function rsGenerator(degree: number): Uint8Array {
  const poly = new Uint8Array(degree)
  poly[degree - 1] = 1
  let root = 1
  for (let i = 0; i < degree; i += 1) {
    for (let j = 0; j < degree; j += 1) {
      poly[j] = gfMultiply(poly[j], root)
      if (j + 1 < degree) poly[j] ^= poly[j + 1]
    }
    root = gfMultiply(root, 0x02)
  }
  return poly
}

function rsRemainder(data: Uint8Array, divisor: Uint8Array): Uint8Array {
  const result = new Uint8Array(divisor.length)
  for (const byte of data) {
    const factor = byte ^ result[0]
    result.copyWithin(0, 1)
    result[result.length - 1] = 0
    for (let i = 0; i < divisor.length; i += 1) {
      result[i] ^= gfMultiply(divisor[i], factor)
    }
  }
  return result
}

function selectVersion(byteLength: number): VersionSpec | null {
  for (const spec of VERSIONS) {
    const totalData = spec.blocks.reduce((sum, b) => sum + b.count * b.dataCodewords, 0)
    const countBits = spec.version >= 10 ? 16 : 8
    const capacityBytes = Math.floor((totalData * 8 - 4 - countBits) / 8)
    if (byteLength <= capacityBytes) return spec
  }
  return null
}

function buildCodewords(bytes: Uint8Array, spec: VersionSpec): Uint8Array {
  const totalData = spec.blocks.reduce((sum, b) => sum + b.count * b.dataCodewords, 0)
  const bits: number[] = []
  const pushBits = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i -= 1) bits.push((val >>> i) & 1)
  }

  // Byte mode indicator (0100) + character count + payload
  pushBits(0b0100, 4)
  pushBits(bytes.length, spec.version >= 10 ? 16 : 8)
  for (const b of bytes) pushBits(b, 8)

  // Terminator (up to 4 zero bits) and byte alignment
  const maxBits = totalData * 8
  const terminator = Math.min(4, maxBits - bits.length)
  pushBits(0, terminator)
  while (bits.length % 8 !== 0) bits.push(0)

  const data = new Uint8Array(totalData)
  for (let i = 0; i < bits.length / 8; i += 1) {
    let byte = 0
    for (let j = 0; j < 8; j += 1) byte = (byte << 1) | bits[i * 8 + j]
    data[i] = byte
  }
  const padBytes = [0xec, 0x11]
  for (let i = bits.length / 8, p = 0; i < totalData; i += 1, p = (p + 1) & 1) {
    data[i] = padBytes[p]
  }

  const divisor = rsGenerator(spec.eccPerBlock)
  const dataBlocks: Uint8Array[] = []
  const eccBlocks: Uint8Array[] = []
  let offset = 0
  for (const group of spec.blocks) {
    for (let b = 0; b < group.count; b += 1) {
      const slice = data.subarray(offset, offset + group.dataCodewords)
      offset += group.dataCodewords
      dataBlocks.push(slice)
      eccBlocks.push(rsRemainder(slice, divisor))
    }
  }

  const maxDataLen = Math.max(...dataBlocks.map((b) => b.length))
  const interleaved: number[] = []
  for (let i = 0; i < maxDataLen; i += 1) {
    for (const block of dataBlocks) {
      if (i < block.length) interleaved.push(block[i])
    }
  }
  for (let i = 0; i < spec.eccPerBlock; i += 1) {
    for (const block of eccBlocks) interleaved.push(block[i])
  }
  return Uint8Array.from(interleaved)
}

function makeGrid<T>(size: number, fill: T): T[][] {
  return Array.from({ length: size }, () => Array.from({ length: size }, () => fill))
}

function drawFunctionPatterns(spec: VersionSpec) {
  const { size, version, alignments } = spec
  const modules = makeGrid(size, false)
  const isFunction = makeGrid(size, false)

  const setFn = (x: number, y: number, dark: boolean) => {
    if (x < 0 || y < 0 || x >= size || y >= size) return
    modules[y][x] = dark
    isFunction[y][x] = true
  }

  // Timing patterns
  for (let i = 0; i < size; i += 1) {
    setFn(6, i, i % 2 === 0)
    setFn(i, 6, i % 2 === 0)
  }

  // Finder patterns + separators
  const drawFinder = (cx: number, cy: number) => {
    for (let dy = -4; dy <= 4; dy += 1) {
      for (let dx = -4; dx <= 4; dx += 1) {
        const dist = Math.max(Math.abs(dx), Math.abs(dy))
        setFn(cx + dx, cy + dy, dist !== 2 && dist !== 4)
      }
    }
  }
  drawFinder(3, 3)
  drawFinder(size - 4, 3)
  drawFinder(3, size - 4)

  // Alignment patterns
  for (let i = 0; i < alignments.length; i += 1) {
    for (let j = 0; j < alignments.length; j += 1) {
      const skipCorner =
        (i === 0 && j === 0) ||
        (i === 0 && j === alignments.length - 1) ||
        (i === alignments.length - 1 && j === 0)
      if (skipCorner) continue
      const cx = alignments[i]
      const cy = alignments[j]
      for (let dy = -2; dy <= 2; dy += 1) {
        for (let dx = -2; dx <= 2; dx += 1) {
          setFn(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1)
        }
      }
    }
  }

  // Reserve format info areas (filled per mask later) + dark module
  for (let i = 0; i <= 5; i += 1) setFn(8, i, false)
  setFn(8, 7, false)
  setFn(8, 8, false)
  setFn(7, 8, false)
  for (let i = 0; i <= 5; i += 1) setFn(i, 8, false)
  for (let i = 0; i < 8; i += 1) setFn(size - 1 - i, 8, false)
  for (let i = 0; i < 7; i += 1) setFn(8, size - 1 - i, false)
  setFn(8, size - 8, true)

  // Version info for versions >= 7
  if (version >= 7) {
    let rem = version
    for (let i = 0; i < 12; i += 1) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25)
    const bits = (version << 12) | rem
    for (let i = 0; i < 18; i += 1) {
      const dark = ((bits >>> i) & 1) !== 0
      const a = size - 11 + (i % 3)
      const b = Math.floor(i / 3)
      setFn(a, b, dark)
      setFn(b, a, dark)
    }
  }

  return { modules, isFunction }
}

function drawFormatBits(modules: boolean[][], mask: number) {
  const size = modules.length
  const data = (0b01 << 3) | mask // ECC Level L = 01
  let rem = data
  for (let i = 0; i < 10; i += 1) rem = (rem << 1) ^ ((rem >>> 9) * 0x537)
  const bits = ((data << 10) | rem) ^ 0x5412

  for (let i = 0; i <= 5; i += 1) modules[i][8] = ((bits >>> i) & 1) !== 0
  modules[7][8] = ((bits >>> 6) & 1) !== 0
  modules[8][8] = ((bits >>> 7) & 1) !== 0
  modules[8][7] = ((bits >>> 8) & 1) !== 0
  for (let i = 9; i < 15; i += 1) modules[8][14 - i] = ((bits >>> i) & 1) !== 0

  for (let i = 0; i < 8; i += 1) modules[8][size - 1 - i] = ((bits >>> i) & 1) !== 0
  for (let i = 8; i < 15; i += 1) modules[size - 15 + i][8] = ((bits >>> i) & 1) !== 0
}

function applyMaskCondition(mask: number, x: number, y: number): boolean {
  switch (mask) {
    case 0: return (x + y) % 2 === 0
    case 1: return y % 2 === 0
    case 2: return x % 3 === 0
    case 3: return (x + y) % 3 === 0
    case 4: return (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0
    case 5: return ((x * y) % 2) + ((x * y) % 3) === 0
    case 6: return (((x * y) % 2) + ((x * y) % 3)) % 2 === 0
    case 7: return (((x + y) % 2) + ((x * y) % 3)) % 2 === 0
    default: return false
  }
}

function penaltyScore(modules: boolean[][]): number {
  const size = modules.length
  let score = 0

  // Rule 1: adjacent modules in row/column of same color
  for (let y = 0; y < size; y += 1) {
    let runColor = modules[y][0]
    let runLen = 1
    for (let x = 1; x < size; x += 1) {
      if (modules[y][x] === runColor) {
        runLen += 1
        if (runLen === 5) score += 3
        else if (runLen > 5) score += 1
      } else {
        runColor = modules[y][x]
        runLen = 1
      }
    }
  }
  for (let x = 0; x < size; x += 1) {
    let runColor = modules[0][x]
    let runLen = 1
    for (let y = 1; y < size; y += 1) {
      if (modules[y][x] === runColor) {
        runLen += 1
        if (runLen === 5) score += 3
        else if (runLen > 5) score += 1
      } else {
        runColor = modules[y][x]
        runLen = 1
      }
    }
  }

  // Rule 2: 2x2 blocks of same color
  for (let y = 0; y < size - 1; y += 1) {
    for (let x = 0; x < size - 1; x += 1) {
      const c = modules[y][x]
      if (c === modules[y][x + 1] && c === modules[y + 1][x] && c === modules[y + 1][x + 1]) {
        score += 3
      }
    }
  }

  // Rule 4: balance of dark modules
  let darkCount = 0
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      if (modules[y][x]) darkCount += 1
    }
  }
  const total = size * size
  const deviation = Math.floor(Math.abs(darkCount * 20 - total * 10) / total)
  score += deviation * 10
  return score
}

/**
 * Encodes a UTF-8 string into a QR matrix (`true` = dark module), or returns `null`
 * if the payload exceeds Version 10 ECC-L capacity (271 UTF-8 bytes).
 */
export function encodeQrMatrix(text: string): boolean[][] | null {
  const bytes = new TextEncoder().encode(text)
  const spec = selectVersion(bytes.length)
  if (!spec) return null

  const codewords = buildCodewords(bytes, spec)
  const { modules: base, isFunction } = drawFunctionPatterns(spec)
  const size = spec.size

  // Place data bits in upward/downward 2-column zig-zag
  let bitIdx = 0
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5
    for (let vert = 0; vert < size; vert += 1) {
      const upward = ((right + 1) & 2) === 0
      const y = upward ? size - 1 - vert : vert
      for (let j = 0; j < 2; j += 1) {
        const x = right - j
        if (isFunction[y][x]) continue
        let dark = false
        if (bitIdx < codewords.length * 8) {
          dark = ((codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) !== 0
          bitIdx += 1
        }
        base[y][x] = dark
      }
    }
  }

  let bestMask = 0
  let bestScore = Number.POSITIVE_INFINITY
  let bestModules = base

  for (let mask = 0; mask < 8; mask += 1) {
    const candidate = base.map((row, y) =>
      row.map((val, x) => (!isFunction[y][x] && applyMaskCondition(mask, x, y) ? !val : val)),
    )
    drawFormatBits(candidate, mask)
    const score = penaltyScore(candidate)
    if (score < bestScore) {
      bestScore = score
      bestMask = mask
      bestModules = candidate
    }
  }
  void bestMask
  return bestModules
}
