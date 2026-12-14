//! 零依赖二维码编码器测试：覆盖矩阵尺寸、功能图形、BCH 编码、全版本 RS 纠错与 SVG 渲染。
import assert from 'node:assert/strict'
import test from 'node:test'
import {
  encodeQr,
  formatInfoBits,
  MAX_QR_BYTES,
  renderQrSvg,
  versionInfoBits,
} from '../../src/qr.ts'

/** @typedef {import('../../src/qr.ts').QrMatrix} QrMatrix */
/**
 * @typedef {object} VersionSpec
 * @property {number} version
 * @property {number} ecPerBlock
 * @property {number} g1
 * @property {number} d1
 * @property {number} g2
 * @property {number} d2
 * @property {readonly number[]} alignment
 */
/**
 * @typedef {object} QrBlock
 * @property {Uint8Array} data
 * @property {Uint8Array} ec
 */

/** @type {readonly VersionSpec[]} */
const VERSION_SPECS = [
  { version: 1, ecPerBlock: 10, g1: 1, d1: 16, g2: 0, d2: 0, alignment: [] },
  { version: 2, ecPerBlock: 16, g1: 1, d1: 28, g2: 0, d2: 0, alignment: [6, 18] },
  { version: 3, ecPerBlock: 26, g1: 1, d1: 44, g2: 0, d2: 0, alignment: [6, 22] },
  { version: 4, ecPerBlock: 18, g1: 2, d1: 32, g2: 0, d2: 0, alignment: [6, 26] },
  { version: 5, ecPerBlock: 24, g1: 2, d1: 43, g2: 0, d2: 0, alignment: [6, 30] },
  { version: 6, ecPerBlock: 16, g1: 4, d1: 27, g2: 0, d2: 0, alignment: [6, 34] },
  { version: 7, ecPerBlock: 18, g1: 4, d1: 31, g2: 0, d2: 0, alignment: [6, 22, 38] },
  { version: 8, ecPerBlock: 22, g1: 2, d1: 38, g2: 2, d2: 39, alignment: [6, 24, 42] },
  { version: 9, ecPerBlock: 22, g1: 3, d1: 36, g2: 2, d2: 37, alignment: [6, 26, 46] },
  { version: 10, ecPerBlock: 26, g1: 4, d1: 43, g2: 1, d2: 44, alignment: [6, 28, 50] },
  { version: 11, ecPerBlock: 30, g1: 1, d1: 50, g2: 4, d2: 51, alignment: [6, 30, 54] },
  { version: 12, ecPerBlock: 22, g1: 6, d1: 36, g2: 2, d2: 37, alignment: [6, 32, 58] },
]

// 独立 GF(256) 校验器用于验证 RS 伴随式恒为零
const GF_EXP = new Uint8Array(512)
const GF_LOG = new Uint8Array(256)
{
  let x = 1
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x
    GF_LOG[x] = i
    x = (x << 1) ^ (x & 0x80 ? 0x11d : 0)
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255]
}

/**
 * @param {number} a
 * @param {number} b
 * @returns {number}
 */
function gfMul(a, b) {
  return a === 0 || b === 0 ? 0 : GF_EXP[GF_LOG[a] + GF_LOG[b]]
}

/**
 * @param {number} mask
 * @param {number} r
 * @param {number} c
 * @returns {boolean}
 */
function maskBit(mask, r, c) {
  switch (mask) {
    case 0:
      return (r + c) % 2 === 0
    case 1:
      return r % 2 === 0
    case 2:
      return c % 3 === 0
    case 3:
      return (r + c) % 3 === 0
    case 4:
      return (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0
    case 5:
      return ((r * c) % 2) + ((r * c) % 3) === 0
    case 6:
      return (((r * c) % 2) + ((r * c) % 3)) % 2 === 0
    case 7:
      return (((r + c) % 2) + ((r * c) % 3)) % 2 === 0
    default:
      throw new Error(`非法掩模 ${mask}`)
  }
}

/**
 * 独立从二维码矩阵反解格式信息、校验 RS 伴随式并还原 UTF-8 文本，验证全链路符合 ISO/IEC 18004。
 * @param {QrMatrix} qr
 * @returns {string}
 */
function decodeAndVerifyQr(qr) {
  const { version, size, mask, modules } = qr
  const spec = VERSION_SPECS[version - 1]
  assert.equal(size, 17 + 4 * version)
  assert.equal(modules.length, size)
  for (const row of modules) assert.equal(row.length, size)

  // 验证固定深色模块
  assert.equal(modules[size - 8][8], true, '固定深色模块必须为深色')

  // 验证两份格式信息完全一致且与 BCH(15,5) 预期匹配
  let fmt1 = 0
  for (let i = 0; i <= 5; i++) if (modules[i][8]) fmt1 |= 1 << i
  if (modules[7][8]) fmt1 |= 1 << 6
  if (modules[8][8]) fmt1 |= 1 << 7
  if (modules[8][7]) fmt1 |= 1 << 8
  for (let i = 9; i < 15; i++) if (modules[8][14 - i]) fmt1 |= 1 << i

  let fmt2 = 0
  for (let i = 0; i < 8; i++) if (modules[8][size - 1 - i]) fmt2 |= 1 << i
  for (let i = 8; i < 15; i++) if (modules[size - 15 + i][8]) fmt2 |= 1 << i

  const expectedFmt = formatInfoBits(mask)
  assert.equal(fmt1, expectedFmt, '左上格式信息与 BCH 预期不一致')
  assert.equal(fmt2, expectedFmt, '右上/左下格式信息与 BCH 预期不一致')

  // 验证 Version 7+ 两份版本信息完全一致
  if (version >= 7) {
    let ver1 = 0
    let ver2 = 0
    for (let i = 0; i < 18; i++) {
      const a = size - 11 + (i % 3)
      const b = Math.floor(i / 3)
      if (modules[a][b]) ver1 |= 1 << i
      if (modules[b][a]) ver2 |= 1 << i
    }
    const expectedVer = versionInfoBits(version)
    assert.equal(ver1, expectedVer, '左下版本信息与 BCH(18,6) 预期不一致')
    assert.equal(ver2, expectedVer, '右上版本信息与 BCH(18,6) 预期不一致')
  }

  // 标记功能区以便读取数据区比特流
  /** @type {boolean[][]} */
  const fn = Array.from({ length: size }, () => Array(size).fill(false))
  /**
   * @param {number} r0
   * @param {number} c0
   * @param {number} r1
   * @param {number} c1
   * @returns {void}
   */
  const markRect = (r0, c0, r1, c1) => {
    for (let r = Math.max(0, r0); r <= Math.min(size - 1, r1); r++) {
      for (let c = Math.max(0, c0); c <= Math.min(size - 1, c1); c++) fn[r][c] = true
    }
  }
  markRect(0, 0, 8, 8)
  markRect(0, size - 8, 8, size - 1)
  markRect(size - 8, 0, size - 1, 8)
  for (let i = 0; i < size; i++) {
    fn[6][i] = true
    fn[i][6] = true
  }
  const coords = spec.alignment
  const last = coords.length - 1
  for (let r = 0; r < coords.length; r++) {
    for (let c = 0; c < coords.length; c++) {
      if ((r === 0 && c === 0) || (r === 0 && c === last) || (r === last && c === 0)) continue
      markRect(coords[r] - 2, coords[c] - 2, coords[r] + 2, coords[c] + 2)
    }
  }
  if (version >= 7) {
    markRect(size - 11, 0, size - 9, 5)
    markRect(0, size - 11, 5, size - 9)
  }

  // 之字形反解比特流并去掩模
  /** @type {number[]} */
  const rawBits = []
  let upward = true
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5
    for (let step = 0; step < size; step++) {
      const r = upward ? size - 1 - step : step
      for (let offset = 0; offset < 2; offset++) {
        const c = right - offset
        if (fn[r][c]) continue
        const bit = modules[r][c] !== maskBit(mask, r, c)
        rawBits.push(bit ? 1 : 0)
      }
    }
    upward = !upward
  }

  const totalData = spec.g1 * spec.d1 + spec.g2 * spec.d2
  const totalBlocks = spec.g1 + spec.g2
  const totalCodewords = totalData + totalBlocks * spec.ecPerBlock
  const codewords = new Uint8Array(totalCodewords)
  for (let i = 0; i < totalCodewords; i++) {
    let byte = 0
    for (let b = 0; b < 8; b++) byte = (byte << 1) | rawBits[i * 8 + b]
    codewords[i] = byte
  }

  // 反交织数据块与纠错块，并对每个块计算全部 RS 伴随式
  /** @type {QrBlock[]} */
  const blocks = []
  for (let i = 0; i < spec.g1; i++)
    blocks.push({ data: new Uint8Array(spec.d1), ec: new Uint8Array(spec.ecPerBlock) })
  for (let i = 0; i < spec.g2; i++)
    blocks.push({ data: new Uint8Array(spec.d2), ec: new Uint8Array(spec.ecPerBlock) })
  let read = 0
  const maxData = Math.max(spec.d1, spec.d2)
  for (let i = 0; i < maxData; i++) {
    for (const block of blocks) {
      if (i < block.data.length) block.data[i] = codewords[read++]
    }
  }
  for (let i = 0; i < spec.ecPerBlock; i++) {
    for (const block of blocks) block.ec[i] = codewords[read++]
  }

  for (const block of blocks) {
    const full = new Uint8Array(block.data.length + block.ec.length)
    full.set(block.data)
    full.set(block.ec, block.data.length)
    for (let rootIdx = 0; rootIdx < spec.ecPerBlock; rootIdx++) {
      const root = GF_EXP[rootIdx]
      let evalVal = 0
      for (let j = 0; j < full.length; j++) evalVal = gfMul(evalVal, root) ^ full[j]
      assert.equal(evalVal, 0, `V${version} RS 伴随式 root=${rootIdx} 必须为 0`)
    }
  }

  // 拼接还原数据比特流并解码 Byte 模式 UTF-8 字符串
  const dataBytes = new Uint8Array(totalData)
  let pos = 0
  for (const block of blocks) {
    dataBytes.set(block.data, pos)
    pos += block.data.length
  }
  /** @type {number[]} */
  const bitStream = []
  for (const byte of dataBytes) {
    for (let b = 7; b >= 0; b--) bitStream.push((byte >>> b) & 1)
  }
  let cursor = 0
  /**
   * @param {number} len
   * @returns {number}
   */
  const readBits = (len) => {
    let val = 0
    for (let i = 0; i < len; i++) val = (val << 1) | bitStream[cursor++]
    return val
  }
  assert.equal(readBits(4), 0b0100, '模式指示位应为 Byte 模式 0100')
  const count = readBits(version <= 9 ? 8 : 16)
  const payload = new Uint8Array(count)
  for (let i = 0; i < count; i++) payload[i] = readBits(8)
  return new TextDecoder().decode(payload)
}

// BCH 格式信息与版本信息匹配 ISO/IEC 18004 附录 C/D 标准值
test('format and version BCH codes match ISO 18004 reference tables', () => {
  assert.equal(formatInfoBits(0), 0x5412)
  assert.equal(formatInfoBits(1), 0x5125)
  assert.equal(formatInfoBits(2), 0x5e7c)
  assert.equal(formatInfoBits(3), 0x5b4b)
  assert.equal(formatInfoBits(4), 0x45f9)
  assert.equal(formatInfoBits(5), 0x40ce)
  assert.equal(formatInfoBits(6), 0x4f97)
  assert.equal(formatInfoBits(7), 0x4aa0)
  assert.equal(versionInfoBits(7), 0x07c94)
  assert.equal(versionInfoBits(8), 0x085bc)
  assert.equal(versionInfoBits(12), 0x0c762)
})

// 定位图案、分隔区与时序线满足标准几何不变量
test('finder patterns, separators, and timing lines match QR invariants', () => {
  const qr = encodeQr('https://wenxu.edu.cn/s/demo?ch=302教室')
  const { size, modules } = qr
  const origins = [
    [0, 0],
    [0, size - 7],
    [size - 7, 0],
  ]
  for (const [top, left] of origins) {
    for (let dy = 0; dy < 7; dy++) {
      for (let dx = 0; dx < 7; dx++) {
        const expected =
          dx === 0 || dx === 6 || dy === 0 || dy === 6 || (dx >= 2 && dx <= 4 && dy >= 2 && dy <= 4)
        assert.equal(modules[top + dy][left + dx], expected, `定位图案 (${top + dy},${left + dx})`)
      }
    }
  }
  // 白色分隔区
  for (let i = 0; i < 8; i++) {
    assert.equal(modules[7][i], false)
    assert.equal(modules[i][7], false)
    assert.equal(modules[7][size - 1 - i], false)
    assert.equal(modules[size - 8][i], false)
  }
  // 时序线交替深浅
  for (let i = 8; i < size - 8; i++) {
    assert.equal(modules[6][i], i % 2 === 0)
    assert.equal(modules[i][6], i % 2 === 0)
  }
})

// Version 1 至 Version 12 全量编码往返与 RS 伴随式校验
test('encodes and round-trip verifies all versions 1 through 12 including UTF-8 and boundaries', () => {
  const samples = [
    { text: '', expectedVersion: 1 },
    { text: 'Hello, world!', expectedVersion: 1 },
    { text: 'a'.repeat(14), expectedVersion: 1 },
    { text: 'a'.repeat(15), expectedVersion: 2 },
    { text: 'a'.repeat(42), expectedVersion: 3 },
    { text: 'a'.repeat(43), expectedVersion: 4 },
    { text: 'a'.repeat(62), expectedVersion: 4 },
    { text: 'a'.repeat(63), expectedVersion: 5 },
    {
      text: 'https://campus.example/s/0195a000-0000-7000-8000-000000000001?ch=一食堂海报',
      expectedVersion: 5,
    },
    { text: 'a'.repeat(106), expectedVersion: 6 },
    { text: 'a'.repeat(107), expectedVersion: 7 },
    { text: 'a'.repeat(152), expectedVersion: 8 },
    { text: 'a'.repeat(180), expectedVersion: 9 },
    { text: 'a'.repeat(181), expectedVersion: 10 },
    { text: 'a'.repeat(213), expectedVersion: 10 },
    { text: 'a'.repeat(214), expectedVersion: 11 },
    { text: 'a'.repeat(251), expectedVersion: 11 },
    { text: 'a'.repeat(252), expectedVersion: 12 },
    { text: 'a'.repeat(MAX_QR_BYTES), expectedVersion: 12 },
  ]

  for (const { text, expectedVersion } of samples) {
    const qr = encodeQr(text)
    assert.equal(
      qr.version,
      expectedVersion,
      `长度 ${text.length} 应选择 Version ${expectedVersion}`,
    )
    assert.equal(decodeAndVerifyQr(qr), text, `V${expectedVersion} 反解内容必须精确一致`)
  }
})

// 超出 Version 12 字节上限时明确抛错
test('throws clear error when payload exceeds Version 12 byte capacity', () => {
  assert.throws(() => encodeQr('a'.repeat(MAX_QR_BYTES + 1)), /超出支持上限/)
})

// renderQrSvg 输出单 path 矢量 SVG 并支持自定义配色与静区
test('renderQrSvg emits a single crisp path with custom margin and colors', () => {
  const qr = encodeQr('https://wenxu.test/s/abc')
  const svg = renderQrSvg(qr, {
    margin: 4,
    darkColor: '#181715',
    lightColor: '#f5f2eb',
    title: '问卷二维码 <测试>',
  })
  const expectedView = qr.size + 8
  assert.match(svg, new RegExp(`viewBox="0 0 ${expectedView} ${expectedView}"`))
  assert.match(svg, /shape-rendering="crispEdges"/)
  assert.match(svg, /<title>问卷二维码 &lt;测试&gt;<\/title>/)
  assert.match(svg, /<rect width="\d+" height="\d+" fill="#f5f2eb"\/>/)
  assert.equal((svg.match(/<path\b/g) ?? []).length, 1, '应仅输出单个合并 path 元素')
  assert.match(svg, /<path fill="#181715" d="M\d+ \d+h\d+v1h-\d+z/)

  const transparent = renderQrSvg('demo', { margin: 2, lightColor: 'none' })
  assert.doesNotMatch(transparent, /<rect\b/)
})
