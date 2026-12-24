import assert from 'node:assert/strict'
import { test } from 'node:test'
import { validateMcpRows, type McpRowShape } from './mcpRules.ts'

function row(patch: Partial<McpRowShape> = {}): McpRowShape {
  return { name: 'github', kind: 'stdio', command: 'npx', url: '', env: [], headers: [], ...patch }
}

test('合法行通过：stdio 有命令、http 有 http(s) 地址', () => {
  assert.equal(validateMcpRows([row()]), null)
  assert.equal(validateMcpRows([row({ name: 'remote', kind: 'http', command: '', url: 'https://mcp.example.com/mcp' })]), null)
})

test('名字：空、含 __ 或 :、重复都在保存前拦下', () => {
  assert.match(validateMcpRows([row({ name: ' ' })]) ?? '', /没有名字/)
  assert.match(validateMcpRows([row({ name: 'a__b' })]) ?? '', /不能含 __ 或 :/)
  assert.match(validateMcpRows([row({ name: 'a:b' })]) ?? '', /不能含 __ 或 :/)
  assert.match(validateMcpRows([row(), row()]) ?? '', /重复/)
})

test('形态必填与键重复：http 地址协议、stdio 命令、env/header 各自不能重名', () => {
  assert.match(validateMcpRows([row({ kind: 'http', command: '', url: 'ftp://x' })]) ?? '', /http:\/\/ 或 https:\/\//)
  assert.match(validateMcpRows([row({ command: ' ' })]) ?? '', /启动命令/)
  assert.match(validateMcpRows([row({ env: [['A', '1'], [' A ', '2']] })]) ?? '', /环境变量名重复：A/)
  assert.match(validateMcpRows([row({ name: 'r', kind: 'http', command: '', url: 'http://x', headers: [['X', '1'], ['X', '2']] })]) ?? '', /请求头名重复：X/)
  // 同名键分别出现在 env 与 header 里不算冲突（两者是不同地方）
  assert.equal(
    validateMcpRows([row({ env: [['TOKEN', '1']], headers: [['TOKEN', '2']] })]),
    null,
  )
})