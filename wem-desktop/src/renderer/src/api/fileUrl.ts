/**
 * 磁盘文件的字节地址：daemon 的 GET /file?path=…（api/file.rs）
 *
 * 图片与 PDF 不走 fs.read——那是 UTF-8 文本的 RPC，二进制只给标记不给正文；这里交回原样字节。
 * 地址只对「这个文件现在的内容」有意义：路径是绝对路径，服务端按扩展名给 Content-Type、
 * ETag 与 no-cache，文件变了自然失效。和 assetUrl 一样用 daemonHttpBase：WS 同端口，
 * 纯浏览器模式退回页面同源（由 vite 代理到 daemon）。
 */
import { daemonHttpBase } from './wsClient'

export function fileUrl(path: string): string {
  return `${daemonHttpBase()}/file?path=${encodeURIComponent(path)}`
}
