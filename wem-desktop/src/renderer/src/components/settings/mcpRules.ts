/**
 * MCP server 表单的校验（纯函数，node --test 直接跑）
 *
 * 规则与 daemon 的工具名拼法同源：工具叫 mcp__<名字>__<工具>，所以名字不能空、
 * 不能重、不能含 __ 或 :；两种形态各自必填的字段也在这里先拦一道。
 */

export interface McpRowShape {
  name: string
  kind: 'stdio' | 'http'
  command: string
  url: string
  env: Array<[string, string]>
  headers: Array<[string, string]>
}

export function validateMcpRows(rows: McpRowShape[]): string | null {
  const names = rows.map((row) => row.name.trim())
  const seen = new Set<string>()
  for (let index = 0; index < rows.length; index++) {
    const name = names[index]
    if (name === '') return `第 ${index + 1} 个 server 还没有名字`
    if (name.includes('__') || name.includes(':')) return `名字「${name}」不能含 __ 或 :（工具名按 mcp__名字__工具 拼）`
    if (seen.has(name)) return `server 名字重复：${name}`
    seen.add(name)
  }
  for (let index = 0; index < rows.length; index++) {
    const row = rows[index]
    const label = names[index]
    if (row.kind === 'http' && !/^https?:\/\//i.test(row.url.trim())) {
      return `「${label}」的地址要以 http:// 或 https:// 开头`
    }
    if (row.kind === 'stdio' && row.command.trim() === '') return `「${label}」要填启动命令`
    const envDup = firstDuplicate(row.env)
    if (envDup !== null) return `「${label}」的环境变量名重复：${envDup}`
    const headerDup = firstDuplicate(row.headers)
    if (headerDup !== null) return `「${label}」的请求头名重复：${headerDup}`
  }
  return null
}

function firstDuplicate(pairs: Array<[string, string]>): string | null {
  const seen = new Set<string>()
  for (const [key] of pairs) {
    const trimmed = key.trim()
    if (trimmed === '') continue
    if (seen.has(trimmed)) return trimmed
    seen.add(trimmed)
  }
  return null
}