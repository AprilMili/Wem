/**
 * 装配自检显示文本的单元测试（档位词 + 原因）
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { readinessLine } from './readiness.ts'

test('装配自检发现按档位带 [错误] / [警告] 前缀', () => {
  assert.equal(readinessLine({ level: 'error', message: '工作目录不存在' }), '[错误] 工作目录不存在')
  assert.equal(readinessLine({ level: 'warning', message: '缺少 GITHUB_TOKEN' }), '[警告] 缺少 GITHUB_TOKEN')
})