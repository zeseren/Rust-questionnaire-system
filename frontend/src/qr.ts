//! 零依赖 ISO/IEC 18004 二维码编码器（Byte 模式 UTF-8，Version 1–12，纠错等级 M）。
//! 纯 TypeScript 实现，不依赖 DOM 或第三方库，可在浏览器与 Node.js 中直接调用。

/** 纠错等级 M 下 Version 12 Byte 模式可容纳的最大 UTF-8 字节数。 */
export const MAX_QR_BYTES = 287

/** 编码结果矩阵；`modules[row][col]` 为 `true` 表示深色模块。 */
export interface QrMatrix {
  version: number
  size: number
  mask: number
  modules: boolean[][]
}

/** 矢量 SVG 渲染选项。 */
export interface QrSvgOptions {
  /** 四周静区宽度（单位：模块数），ISO 标准建议 4。 */
  margin?: number
  /** 深色模块颜色，默认松烟墨 `#181715`。 */
  darkColor?: string
  /** 背景色，默认宣纸白 `#fdfcfa`；传 `'none'` 则省略背景矩形。 */
  lightColor?: string
  /** 可选 SVG `<title>` 无障碍说明。 */
  title?: string
}

/** Version 1–12 纠错等级 M 的块结构规格（ISO/IEC 18004 Table 9）。 */
interface VersionSpec {
  version: number
  ecPerBlock: number
  group1Blocks: number
  group1Data: number
  group2Blocks: number
  group2Data: number
  alignment: readonly number[]
}

const VERSION_SPECS: readonly VersionSpec[] = [
  {
    version: 1,
    ecPerBlock: 10,
    group1Blocks: 1,
    group1Data: 16,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [],
  },
  {
    version: 2,
    ecPerBlock: 16,
    group1Blocks: 1,
    group1Data: 28,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [6, 18],
  },
  {
    version: 3,
    ecPerBlock: 26,
    group1Blocks: 1,
    group1Data: 44,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [6, 22],
  },
  {
    version: 4,
    ecPerBlock: 18,
    group1Blocks: 2,
    group1Data: 32,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [6, 26],
  },
  {
    version: 5,
    ecPerBlock: 24,
    group1Blocks: 2,
    group1Data: 43,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [6, 30],
  },
  {
    version: 6,
    ecPerBlock: 16,
    group1Blocks: 4,
    group1Data: 27,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [6, 34],
  },
  {
    version: 7,
    ecPerBlock: 18,
    group1Blocks: 4,
    group1Data: 31,
    group2Blocks: 0,
    group2Data: 0,
    alignment: [6, 22, 38],
  },
  {
    version: 8,
    ecPerBlock: 22,
    group1Blocks: 2,
    group1Data: 38,
    group2Blocks: 2,
    group2Data: 39,
    alignment: [6, 24, 42],
  },
  {
    version: 9,
    ecPerBlock: 22,
    group1Blocks: 3,
    group1Data: 36,
    group2Blocks: 2,
    group2Data: 37,
    alignment: [6, 26, 46],
  },
  {
    version: 10,
    ecPerBlock: 26,
    group1Blocks: 4,
    group1Data: 43,
    group2Blocks: 1,
    group2Data: 44,
    alignment: [6, 28, 50],
  },
  {
    version: 11,
    ecPerBlock: 30,
    group1Blocks: 1,
    group1Data: 50,
    group2Blocks: 4,
    group2Data: 51,
    alignment: [6, 30, 54],
  },
  {
    version: 12,
    ecPerBlock: 22,
    group1Blocks: 6,
    group1Data: 36,
    group2Blocks: 2,
    group2Data: 37,
    alignment: [6, 32, 58],
  },
]

// GF(256) 指数/对数查表，本原多项式 x^8 + x^4 + x^3 + x^2 + 1 (0x11d)
const GF_EXP = new Uint8Array(512)
const GF_LOG = new Uint8Array(256)
{
  let value = 1
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = value
    GF_LOG[value] = i
    value <<= 1
    if (value & 0x100) value ^= 0x11d
  }
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255]!
  }
}

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0
  return GF_EXP[GF_LOG[a]! + GF_LOG[b]!]!
}

/** 构造度数为 `degree` 的 Reed-Solomon 生成多项式，返回长度为 `degree + 1` 的系数数组。 */
function rsGenerator(degree: number): Uint8Array {
  let poly = new Uint8Array([1])
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1)
    const root = GF_EXP[i]!
    for (let j = 0; j < poly.length; j++) {
      next[j] = next[j]! ^ poly[j]!
      next[j + 1] = next[j + 1]! ^ gfMul(poly[j]!, root)
    }
    poly = next
  }
  return poly
}

/** 对单个数据块计算 `ecCount` 字节的 Reed-Solomon 纠错码字。 */
function rsCompute(data: Uint8Array, ecCount: number): Uint8Array {
  const gen = rsGenerator(ecCount)
  const rem = new Uint8Array(ecCount)
  for (let i = 0; i < data.length; i++) {
    const factor = data[i]! ^ rem[0]!
    for (let j = 0; j < ecCount - 1; j++) rem[j] = rem[j + 1]!
    rem[ecCount - 1] = 0
    if (factor !== 0) {
      for (let j = 0; j < ecCount; j++) {
        rem[j] = rem[j]! ^ gfMul(gen[j + 1]!, factor)
      }
    }
  }
  return rem
}

/** 纠错等级 M（指示位 00）的 15 位 BCH(15,5) 格式信息。 */
export function formatInfoBits(mask: number): number {
  const data = mask & 0x7 // 纠错等级 M 的 2 位指示位为 00
  let rem = data << 10
  for (let bit = 14; bit >= 10; bit--) {
    if ((rem >>> bit) & 1) rem ^= 0x537 << (bit - 10)
  }
  return ((data << 10) | rem) ^ 0x5412
}

/** Version 7–12 的 18 位 BCH(18,6) 版本信息。 */
export function versionInfoBits(version: number): number {
  let rem = version << 12
  for (let bit = 17; bit >= 12; bit--) {
    if ((rem >>> bit) & 1) rem ^= 0x1f25 << (bit - 12)
  }
  return (version << 12) | rem
}

function totalDataCodewords(spec: VersionSpec): number {
  return spec.group1Blocks * spec.group1Data + spec.group2Blocks * spec.group2Data
}

function selectVersion(byteLength: number): VersionSpec {
  for (const spec of VERSION_SPECS) {
    const countBits = spec.version <= 9 ? 8 : 16
    const capacityBits = totalDataCodewords(spec) * 8
    if (4 + countBits + byteLength * 8 <= capacityBits) return spec
  }
  throw new Error(`二维码内容超出支持上限（当前 ${byteLength} 字节，最多 ${MAX_QR_BYTES} 字节）。`)
}

function encodeDataCodewords(bytes: Uint8Array, spec: VersionSpec): Uint8Array {
  const totalBytes = totalDataCodewords(spec)
  const totalBits = totalBytes * 8
  const bits: number[] = []
  const pushBits = (value: number, length: number) => {
    for (let i = length - 1; i >= 0; i--) bits.push((value >>> i) & 1)
  }

  // Byte 模式指示位 0100 + 字符计数指示位 + UTF-8 载荷字节
  pushBits(0b0100, 4)
  pushBits(bytes.length, spec.version <= 9 ? 8 : 16)
  for (let i = 0; i < bytes.length; i++) pushBits(bytes[i]!, 8)

  // 终止符（最多 4 个 0 位）与字节对齐补零
  const terminator = Math.min(4, totalBits - bits.length)
  for (let i = 0; i < terminator; i++) bits.push(0)
  while (bits.length % 8 !== 0) bits.push(0)

  const out = new Uint8Array(totalBytes)
  let outIndex = 0
  for (let i = 0; i < bits.length; i += 8) {
    let byte = 0
    for (let b = 0; b < 8; b++) byte = (byte << 1) | bits[i + b]!
    out[outIndex++] = byte
  }
  // 交替填充码字 0xEC 与 0x11
  let padToggle = false
  while (outIndex < totalBytes) {
    out[outIndex++] = padToggle ? 0x11 : 0xec
    padToggle = !padToggle
  }
  return out
}

function interleaveBlocks(dataCodewords: Uint8Array, spec: VersionSpec): Uint8Array {
  const dataBlocks: Uint8Array[] = []
  const ecBlocks: Uint8Array[] = []
  let offset = 0
  for (let i = 0; i < spec.group1Blocks; i++) {
    const block = dataCodewords.subarray(offset, offset + spec.group1Data)
    dataBlocks.push(block)
    ecBlocks.push(rsCompute(block, spec.ecPerBlock))
    offset += spec.group1Data
  }
  for (let i = 0; i < spec.group2Blocks; i++) {
    const block = dataCodewords.subarray(offset, offset + spec.group2Data)
    dataBlocks.push(block)
    ecBlocks.push(rsCompute(block, spec.ecPerBlock))
    offset += spec.group2Data
  }

  const totalBlocks = spec.group1Blocks + spec.group2Blocks
  const maxDataLen = Math.max(spec.group1Data, spec.group2Data)
  const result = new Uint8Array(dataCodewords.length + totalBlocks * spec.ecPerBlock)
  let write = 0
  for (let i = 0; i < maxDataLen; i++) {
    for (const block of dataBlocks) {
      if (i < block.length) result[write++] = block[i]!
    }
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const ec of ecBlocks) {
      result[write++] = ec[i]!
    }
  }
  return result
}

function createGrid(size: number): boolean[][] {
  return Array.from({ length: size }, () => Array<boolean>(size).fill(false))
}

function drawFinderPattern(
  modules: boolean[][],
  isFunction: boolean[][],
  top: number,
  left: number,
  size: number,
) {
  for (let dy = -1; dy <= 7; dy++) {
    const row = top + dy
    if (row < 0 || row >= size) continue
    for (let dx = -1; dx <= 7; dx++) {
      const col = left + dx
      if (col < 0 || col >= size) continue
      const inSquare = dx >= 0 && dx <= 6 && dy >= 0 && dy <= 6
      const dark =
        inSquare &&
        (dx === 0 || dx === 6 || dy === 0 || dy === 6 || (dx >= 2 && dx <= 4 && dy >= 2 && dy <= 4))
      modules[row]![col] = dark
      isFunction[row]![col] = true
    }
  }
}

function drawAlignmentPattern(
  modules: boolean[][],
  isFunction: boolean[][],
  centerRow: number,
  centerCol: number,
) {
  for (let dy = -2; dy <= 2; dy++) {
    for (let dx = -2; dx <= 2; dx++) {
      const dist = Math.max(Math.abs(dx), Math.abs(dy))
      modules[centerRow + dy]![centerCol + dx] = dist !== 1
      isFunction[centerRow + dy]![centerCol + dx] = true
    }
  }
}

function drawFormatInfo(modules: boolean[][], size: number, mask: number) {
  const bits = formatInfoBits(mask)
  // 副本 1：左上定位图案周边（bit 0 在 (0, 8)，bit 14 在 (8, 0)）
  for (let i = 0; i <= 5; i++) modules[i]![8] = ((bits >>> i) & 1) !== 0
  modules[7]![8] = ((bits >>> 6) & 1) !== 0
  modules[8]![8] = ((bits >>> 7) & 1) !== 0
  modules[8]![7] = ((bits >>> 8) & 1) !== 0
  for (let i = 9; i < 15; i++) modules[8]![14 - i] = ((bits >>> i) & 1) !== 0

  // 副本 2：右上横条（bit 0..7）与左下竖条（bit 8..14）
  for (let i = 0; i < 8; i++) modules[8]![size - 1 - i] = ((bits >>> i) & 1) !== 0
  for (let i = 8; i < 15; i++) modules[size - 15 + i]![8] = ((bits >>> i) & 1) !== 0
}

function drawVersionInfo(modules: boolean[][], isFunction: boolean[][], version: number) {
  if (version < 7) return
  const size = modules.length
  const bits = versionInfoBits(version)
  for (let i = 0; i < 18; i++) {
    const dark = ((bits >>> i) & 1) !== 0
    const a = size - 11 + (i % 3)
    const b = Math.floor(i / 3)
    modules[a]![b] = dark
    isFunction[a]![b] = true
    modules[b]![a] = dark
    isFunction[b]![a] = true
  }
}

function reserveFunctionPatterns(modules: boolean[][], isFunction: boolean[][], spec: VersionSpec) {
  const size = modules.length
  // 三个 7x7 定位图案及其 1 模块白色分隔区
  drawFinderPattern(modules, isFunction, 0, 0, size)
  drawFinderPattern(modules, isFunction, 0, size - 7, size)
  drawFinderPattern(modules, isFunction, size - 7, 0, size)

  // 水平与垂直时序线
  for (let i = 8; i < size - 8; i++) {
    const dark = i % 2 === 0
    modules[6]![i] = dark
    isFunction[6]![i] = true
    modules[i]![6] = dark
    isFunction[i]![6] = true
  }

  // 固定深色模块
  modules[size - 8]![8] = true
  isFunction[size - 8]![8] = true

  // 预留格式信息区域（掩模评优后再写入最终位）
  for (let i = 0; i <= 8; i++) {
    isFunction[8]![i] = true
    isFunction[i]![8] = true
  }
  for (let i = size - 8; i < size; i++) {
    isFunction[8]![i] = true
  }
  for (let i = size - 7; i < size; i++) {
    isFunction[i]![8] = true
  }

  // 校正图案（跳过与三个定位图案重叠的四角位置）
  const coords = spec.alignment
  const last = coords.length - 1
  for (let r = 0; r < coords.length; r++) {
    for (let c = 0; c < coords.length; c++) {
      if ((r === 0 && c === 0) || (r === 0 && c === last) || (r === last && c === 0)) continue
      drawAlignmentPattern(modules, isFunction, coords[r]!, coords[c]!)
    }
  }

  // Version 7+ 版本信息区
  drawVersionInfo(modules, isFunction, spec.version)
}

function placeCodewords(modules: boolean[][], isFunction: boolean[][], codewords: Uint8Array) {
  const size = modules.length
  const totalBits = codewords.length * 8
  let bitIndex = 0
  let upward = true

  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5
    for (let step = 0; step < size; step++) {
      const row = upward ? size - 1 - step : step
      for (let offset = 0; offset < 2; offset++) {
        const col = right - offset
        if (isFunction[row]![col]) continue
        let dark = false
        if (bitIndex < totalBits) {
          dark = ((codewords[bitIndex >>> 3]! >>> (7 - (bitIndex & 7))) & 1) !== 0
          bitIndex++
        }
        modules[row]![col] = dark
      }
    }
    upward = !upward
  }
}

function maskBit(mask: number, row: number, col: number): boolean {
  switch (mask) {
    case 0:
      return (row + col) % 2 === 0
    case 1:
      return row % 2 === 0
    case 2:
      return col % 3 === 0
    case 3:
      return (row + col) % 3 === 0
    case 4:
      return (Math.floor(row / 2) + Math.floor(col / 3)) % 2 === 0
    case 5:
      return ((row * col) % 2) + ((row * col) % 3) === 0
    case 6:
      return (((row * col) % 2) + ((row * col) % 3)) % 2 === 0
    case 7:
      return (((row + col) % 2) + ((row * col) % 3)) % 2 === 0
    default:
      return false
  }
}

function applyMask(base: boolean[][], isFunction: boolean[][], mask: number): boolean[][] {
  const size = base.length
  const masked = createGrid(size)
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      const bit = base[r]![c]!
      masked[r]![c] = !isFunction[r]![c] && maskBit(mask, r, c) ? !bit : bit
    }
  }
  drawFormatInfo(masked, size, mask)
  return masked
}

function hasFinderLikePattern(line: readonly boolean[], start: number): boolean {
  // 匹配 10111010000 或 00001011101
  const forward =
    line[start] &&
    !line[start + 1] &&
    line[start + 2] &&
    line[start + 3] &&
    line[start + 4] &&
    !line[start + 5] &&
    line[start + 6] &&
    !line[start + 7] &&
    !line[start + 8] &&
    !line[start + 9] &&
    !line[start + 10]
  if (forward) return true
  return Boolean(
    !line[start] &&
      !line[start + 1] &&
      !line[start + 2] &&
      !line[start + 3] &&
      line[start + 4] &&
      !line[start + 5] &&
      line[start + 6] &&
      line[start + 7] &&
      line[start + 8] &&
      !line[start + 9] &&
      line[start + 10],
  )
}

function linePenalty(line: readonly boolean[]): number {
  let score = 0
  let runColor = line[0]!
  let runLength = 1
  for (let i = 1; i < line.length; i++) {
    if (line[i] === runColor) {
      runLength++
    } else {
      if (runLength >= 5) score += 3 + (runLength - 5)
      runColor = line[i]!
      runLength = 1
    }
  }
  if (runLength >= 5) score += 3 + (runLength - 5)

  for (let i = 0; i <= line.length - 11; i++) {
    if (hasFinderLikePattern(line, i)) score += 40
  }
  return score
}

/** 按 ISO/IEC 18004 7.8.3.1 四项惩罚规则计算掩模总罚分。 */
function penaltyScore(modules: boolean[][]): number {
  const size = modules.length
  let score = 0

  // 规则 N1 + N3（按行与按列）
  const column = new Array<boolean>(size)
  for (let r = 0; r < size; r++) {
    score += linePenalty(modules[r]!)
  }
  for (let c = 0; c < size; c++) {
    for (let r = 0; r < size; r++) column[r] = modules[r]![c]!
    score += linePenalty(column)
  }

  // 规则 N2：2x2 同色块
  for (let r = 0; r < size - 1; r++) {
    const row = modules[r]!
    const nextRow = modules[r + 1]!
    for (let c = 0; c < size - 1; c++) {
      const color = row[c]!
      if (color === row[c + 1] && color === nextRow[c] && color === nextRow[c + 1]) {
        score += 3
      }
    }
  }

  // 规则 N4：深色模块占比偏离 50%
  let dark = 0
  for (let r = 0; r < size; r++) {
    const row = modules[r]!
    for (let c = 0; c < size; c++) {
      if (row[c]) dark++
    }
  }
  const total = size * size
  const deviation = Math.floor(Math.abs(dark * 20 - total * 10) / total)
  score += deviation * 10
  return score
}

/** 将 UTF-8 字符串编码为 ISO/IEC 18004 Byte 模式（Version 1–12，纠错等级 M）二维码矩阵。 */
export function encodeQr(text: string): QrMatrix {
  const bytes = new TextEncoder().encode(text)
  const spec = selectVersion(bytes.length)
  const size = 17 + 4 * spec.version
  const dataCodewords = encodeDataCodewords(bytes, spec)
  const interleaved = interleaveBlocks(dataCodewords, spec)

  const base = createGrid(size)
  const isFunction = createGrid(size)
  reserveFunctionPatterns(base, isFunction, spec)
  placeCodewords(base, isFunction, interleaved)

  let bestMask = 0
  let bestModules = applyMask(base, isFunction, 0)
  let bestPenalty = penaltyScore(bestModules)

  for (let mask = 1; mask < 8; mask++) {
    const candidate = applyMask(base, isFunction, mask)
    const score = penaltyScore(candidate)
    if (score < bestPenalty) {
      bestPenalty = score
      bestMask = mask
      bestModules = candidate
    }
  }

  return {
    version: spec.version,
    size,
    mask: bestMask,
    modules: bestModules,
  }
}

function escapeXml(value: string): string {
  return value
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;')
}

/** 将矩阵深色模块按水平游程合并为单条 SVG path `d` 字符串。 */
export function qrPathData(qr: QrMatrix, margin = 4): string {
  const pad = Math.max(0, Math.floor(margin))
  const commands: string[] = []
  for (let r = 0; r < qr.size; r++) {
    const row = qr.modules[r]!
    let c = 0
    while (c < qr.size) {
      if (!row[c]) {
        c++
        continue
      }
      const start = c
      while (c < qr.size && row[c]) c++
      const run = c - start
      commands.push(`M${start + pad} ${r + pad}h${run}v1h-${run}z`)
    }
  }
  return commands.join('')
}

/** 将二维码矩阵或文本渲染为无锯齿单 `<path>` 矢量 SVG 字符串。 */
export function renderQrSvg(qrOrText: QrMatrix | string, options: QrSvgOptions = {}): string {
  const qr = typeof qrOrText === 'string' ? encodeQr(qrOrText) : qrOrText
  const margin = Math.max(0, Math.floor(options.margin ?? 4))
  const darkColor = options.darkColor ?? '#181715'
  const lightColor = options.lightColor ?? '#fdfcfa'
  const viewSize = qr.size + margin * 2
  const path = qrPathData(qr, margin)

  const titleNode = options.title ? `<title>${escapeXml(options.title)}</title>` : ''
  const bgNode =
    lightColor === 'none'
      ? ''
      : `<rect width="${viewSize}" height="${viewSize}" fill="${escapeXml(lightColor)}"/>`
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${viewSize} ${viewSize}" shape-rendering="crispEdges" role="img">${titleNode}${bgNode}<path fill="${escapeXml(darkColor)}" d="${path}"/></svg>`
}
