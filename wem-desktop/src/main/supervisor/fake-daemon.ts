/**
 * 假 sidecar —— 只在 supervisor 的单测里被 spawn
 *
 * 用法：node fake-daemon.ts <mode> <port> <version> <protocolVersion> [markerFile]
 *   exit-immediately  起手就退（模拟 exe 根本起不来）
 *   resident          应答 health 并常驻
 *   crash-once        markerFile 不存在：应答 health 后自行退出一次；存在：常驻
 *
 * 为什么用真进程 + 真 HTTP：supervisor 要验的一半是「探活与握手」，注入假探活
 * 函数会把那一半绕过去。这个替身只伪造 daemon 的外表（health 里的两个版本号、什么时候
 * 死），不伪造它的生命周期。
 */

import { createServer } from 'node:http'
import { existsSync, writeFileSync } from 'node:fs'

const [mode, portArg, version = 'test', protocolArg = '1', marker] = process.argv.slice(2)
const port = Number(portArg)
const protocolVersion = Number(protocolArg)

if (mode === 'exit-immediately') process.exit(1)

/** 要崩几次：crash-once 的第一次（标记文件还没写），之后一律常驻 */
const crashAfterMs =
  mode === 'crash-once' && marker !== undefined && !existsSync(marker) ? 400 : null
if (crashAfterMs !== null && marker !== undefined) writeFileSync(marker, 'crashed')

const server = createServer((request, response) => {
  if (request.url === '/api/v1/health') {
    response.writeHead(200, { 'content-type': 'application/json' })
    response.end(JSON.stringify({ status: 'ok', version, protocol_version: protocolVersion }))
    return
  }
  response.writeHead(404)
  response.end()
})
server.listen(port, '127.0.0.1', () => {
  // 这行输出会被 supervisor 重定向进日志文件，测试靠它确认「拉起过几次」
  process.stdout.write(`fake-daemon listening ${port}\n`)
})

if (crashAfterMs !== null) {
  setTimeout(() => {
    server.close()
    process.stdout.write('fake-daemon crash\n')
    // 让 stdout 落到日志文件再退
    setTimeout(() => process.exit(1), 50)
  }, crashAfterMs)
}