/**
 * 托盘图标的源头：生成 resources/tray.png
 *
 *   node scripts/make-tray-icon.mjs
 *
 * 32×32 RGBA（Windows 托盘 100% 缩放按 16 逻辑像素显示，32 覆盖到 200% 屏），
 * 画一个环加中心点。图标是二进制产物，光有 png 没法改形状、也没法补 @2x——
 * 所以源头留在这里：改尺寸/颜色/形状都在这个文件里改，然后重跑。
 *
 * 不引图形库：PNG 只有 IHDR/IDAT/IEND 三段，像素直接写 RGBA，zlib 是标准库。
 */
import { deflateSync } from 'node:zlib'
import { mkdirSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

/** 画布边长（像素）。要出 @2x 就把这里加倍再存成 tray@2x.png */
const SIZE = 32

/** 图形颜色（RGBA）。与界面主色一致 */
const COLOR = { r: 124, g: 92, b: 255 }

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')

/** 每个像素的 alpha：环（外圈）与中心点不透明，其余透明 */
function alphaAt(x, y) {
  const distance = Math.hypot(x - (SIZE - 1) / 2, y - (SIZE - 1) / 2)
  const onRing = distance > SIZE * 0.28 && distance < SIZE * 0.41
  const onDot = distance < SIZE * 0.125
  return onRing || onDot ? 255 : 0
}

function crc32(bytes) {
  let crc = 0xffffffff
  for (const byte of bytes) {
    crc ^= byte
    for (let bit = 0; bit < 8; bit++) crc = crc & 1 ? 0xedb88320 ^ (crc >>> 1) : crc >>> 1
  }
  return (crc ^ 0xffffffff) >>> 0
}

function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length)
  out.writeUInt32BE(data.length, 0)
  out.write(type, 4, 'ascii')
  data.copy(out, 8)
  out.writeUInt32BE(crc32(Buffer.concat([Buffer.from(type, 'ascii'), data])), 8 + data.length)
  return out
}

// 每行开头一个 filter 字节（0 = 不过滤），后跟 RGBA
const pixels = Buffer.alloc((SIZE * 4 + 1) * SIZE)
for (let y = 0; y < SIZE; y++) {
  const row = y * (SIZE * 4 + 1)
  for (let x = 0; x < SIZE; x++) {
    const at = row + 1 + x * 4
    pixels[at] = COLOR.r
    pixels[at + 1] = COLOR.g
    pixels[at + 2] = COLOR.b
    pixels[at + 3] = alphaAt(x, y)
  }
}

const header = Buffer.alloc(13)
header.writeUInt32BE(SIZE, 0)
header.writeUInt32BE(SIZE, 4)
header[8] = 8 // 位深
header[9] = 6 // 颜色类型：RGBA

const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk('IHDR', header),
  chunk('IDAT', deflateSync(pixels, { level: 9 })),
  chunk('IEND', Buffer.alloc(0)),
])

mkdirSync(path.join(root, 'resources'), { recursive: true })
const target = path.join(root, 'resources', 'tray.png')
writeFileSync(target, png)
console.log(`wrote ${target} (${png.length} bytes, ${SIZE}×${SIZE})`)
