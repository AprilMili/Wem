/**
 * 文件大小给人看的写法：1024 以下按字节，再往上按 KB / MB。
 * 文件树的条目、二进制预览与图片查看器头部是同一个数，只留这一份。
 */
export function formatBytes(bytes: bigint | number): string {
  const value = Number(bytes)
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`
  return `${(value / 1024 / 1024).toFixed(1)} MB`
}
