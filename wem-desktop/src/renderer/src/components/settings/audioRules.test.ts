import assert from 'node:assert/strict'
import { test } from 'node:test'
import { effectiveAudioDefault, validateAudioForm } from './audioRules.ts'

test('默认服务：显式默认在列表里就用它；不在了退回第一个；没有服务是 null', () => {
  const providers = [
    { id: 'a', wire: 'openai' as const, base_url: 'https://x', model: 'm' },
    { id: 'b', wire: 'local' as const, base_url: '', model: 'sense-voice' },
  ]
  assert.equal(effectiveAudioDefault({ default: 'b', providers }), 'b')
  assert.equal(effectiveAudioDefault({ default: null, providers }), 'a')
  assert.equal(effectiveAudioDefault({ default: 'gone', providers }), 'a')
  assert.equal(effectiveAudioDefault({ default: null, providers: [] }), null)
  // 第一个还没填 ID 时不算默认：退回第一个有 ID 的
  assert.equal(
    effectiveAudioDefault({ default: null, providers: [{ id: ' ', wire: 'openai', base_url: '', model: '' }, ...providers] }),
    'a',
  )
})

test('校验：ID 不能空、不能重；openai 要服务地址，local 要模型目录名', () => {
  const ok = [
    { id: 'a', wire: 'openai' as const, base_url: 'https://api.x/v1', model: '' },
    { id: 'b', wire: 'local' as const, base_url: '', model: 'sense-voice' },
  ]
  assert.equal(validateAudioForm({ providers: ok }), null)
  assert.match(validateAudioForm({ providers: [{ ...ok[0], id: ' ' }] }) ?? '', /ID 不能为空/)
  assert.match(validateAudioForm({ providers: [ok[0], { ...ok[1], id: 'a' }] }) ?? '', /ID 重复：a/)
  assert.match(validateAudioForm({ providers: [{ ...ok[0], base_url: ' ' }] }) ?? '', /需要服务地址/)
  assert.match(validateAudioForm({ providers: [{ ...ok[1], model: '' }] }) ?? '', /需要模型目录名/)
})