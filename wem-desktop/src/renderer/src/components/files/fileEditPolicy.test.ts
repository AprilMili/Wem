import assert from 'node:assert/strict'
import { test } from 'node:test'
import { EDIT_MAX_BYTES, EDIT_MAX_LINES, editLimit, type EditableFile } from './fileEditPolicy.ts'

function textFile(content: string, overrides: Partial<EditableFile> = {}): EditableFile {
  return {
    size_bytes: BigInt(content.length),
    is_binary: false,
    content,
    truncated: false,
    ...overrides,
  }
}

test('可编辑：普通文本、没截断、带版本号', () => {
  assert.deepEqual(editLimit(textFile('hello\n')), { editable: true, reason: null })
})

test('不可编辑：二进制、被截断、超大、超行数，各给一句原因', () => {
  assert.equal(editLimit(textFile('', { is_binary: true })).reason, '二进制文件不能编辑')
  assert.match(editLimit(textFile('', { truncated: true })).reason ?? '', /截断/)
  assert.match(editLimit(textFile('', { size_bytes: BigInt(EDIT_MAX_BYTES + 1) })).reason ?? '', /256 KB/)
  assert.match(editLimit(textFile('x\n'.repeat(EDIT_MAX_LINES + 1))).reason ?? '', /4000 行/)
})
