import assert from 'node:assert/strict'
import { test } from 'node:test'
import { modelChoices, validateModelForm } from './modelRules.ts'

test('默认模型必须是 <端点>/<模型>；最大 token 必须是正整数；服务商 id 不能空、不能重', () => {
  const ok = { model: 'deepseek/deepseek-v4', max_tokens: 8192, endpoints: [{ id: 'deepseek' }] }
  assert.equal(validateModelForm(ok), null)
  assert.match(validateModelForm({ ...ok, model: '' }) ?? '', /先选/)
  assert.match(validateModelForm({ ...ok, model: 'gpt-4o' }) ?? '', /端点或路由/)
  assert.match(validateModelForm({ ...ok, model: '/x' }) ?? '', /端点或路由/)
  assert.match(validateModelForm({ ...ok, max_tokens: 0 }) ?? '', /正整数/)
  assert.match(validateModelForm({ ...ok, max_tokens: 1.5 }) ?? '', /正整数/)
  assert.match(validateModelForm({ ...ok, endpoints: [{ id: ' ' }] }) ?? '', /标识/)
  assert.match(validateModelForm({ ...ok, endpoints: [{ id: 'a' }, { id: 'a' }] }) ?? '', /重复/)
})

test('模型候选：只列有 id 的服务商；当前值不在候选里也排最前，不让选择框显示空白', () => {
  const endpoints = [
    { id: 'openai', models: ['gpt-4o', { id: 'o3' }] },
    { id: '', models: ['ghost'] },
    { id: 'deepseek', models: ['deepseek-v4'] },
  ]
  assert.deepEqual(modelChoices(endpoints, 'openai/gpt-4o'), ['openai/gpt-4o', 'openai/o3', 'deepseek/deepseek-v4'])
  assert.deepEqual(modelChoices(endpoints, 'auto/gpt-4o'), ['auto/gpt-4o', 'openai/gpt-4o', 'openai/o3', 'deepseek/deepseek-v4'])
  assert.deepEqual(modelChoices(endpoints, undefined), ['openai/gpt-4o', 'openai/o3', 'deepseek/deepseek-v4'])
})