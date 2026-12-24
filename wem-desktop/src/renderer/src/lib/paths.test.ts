import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  fileBaseName,
  fileExtension,
  isAbsolutePath,
  isWithin,
  joinSegments,
  parentDir,
  relativeSegments,
} from './paths.ts'

test('isWithin：分隔符方向、大小写、长路径前缀、尾斜杠都不影响；兄弟目录的前缀相同不算在内', () => {
  assert.equal(isWithin('L:\\CCSpace\\Wem', 'L:/ccspace/wem/wem-rs/Cargo.toml'), true)
  assert.equal(isWithin('l:\\CCSpace\\Wem\\', '\\\\?\\L:\\CCSpace\\Wem\\wem-desktop\\package.json'), true)
  assert.equal(isWithin('L:\\CCSpace\\Wem', 'L:\\CCSpace\\Wem-notes\\a.md'), false)
  assert.equal(isWithin(null, 'L:\\CCSpace\\Wem\\a.md'), false)
})

test('parentDir：去掉最后一段；盘符根补回分隔符', () => {
  assert.equal(parentDir('L:\\CCSpace\\Note\\a.md'), 'L:\\CCSpace\\Note')
  assert.equal(parentDir('L:/CCSpace/Note/a.md'), 'L:/CCSpace/Note')
  assert.equal(parentDir('C:\\a.txt'), 'C:\\')
})

test('relativeSegments：文件夹里的文件按段拆开、大小写保留原样；文件夹外是 null', () => {
  assert.deepEqual(relativeSegments('L:\\CCSpace\\Wem', 'L:/ccspace/wem/wem-desktop/src/lib.rs'), [
    'wem-desktop',
    'src',
    'lib.rs',
  ])
  assert.deepEqual(relativeSegments('L:\\CCSpace\\Wem', 'L:\\CCSpace\\Wem\\lib.rs'), ['lib.rs'])
  assert.equal(relativeSegments('L:\\CCSpace\\Wem', 'L:\\CCSpace\\Wem-notes\\a.md'), null)
})

test('joinSegments：跟着基准路径用的那种分隔符接回去，基准路径末尾多出的分隔符不重复', () => {
  assert.equal(joinSegments('L:\\CCSpace\\Wem', ['crates', 'wem']), 'L:\\CCSpace\\Wem\\crates\\wem')
  assert.equal(joinSegments('/home/u/wem/', ['crates']), '/home/u/wem/crates')
})

test('fileBaseName / fileExtension：两种分隔符都认；点开头的文件名没有扩展名；扩展名小写', () => {
  assert.equal(fileBaseName('/a/b/c.ts'), 'c.ts')
  assert.equal(fileBaseName('C:\\a\\b\\c.ts'), 'c.ts')
  assert.equal(fileBaseName('\\\\?\\C:\\a\\b\\c.ts'), 'c.ts')
  assert.equal(fileBaseName(''), '')
  assert.equal(fileExtension('/a/.gitignore'), '')
  assert.equal(fileExtension('/a/b.TS'), 'ts')
  assert.equal(fileExtension('C:\\a\\notes'), '')
})

test('isAbsolutePath：盘符根、UNC、POSIX 根算绝对；盘符相对、相对路径、空串不算', () => {
  for (const path of ['C:\\Users\\me', 'd:/work', '\\\\server\\share\\x', '/home/me', '  /tmp/x  ']) {
    assert.equal(isAbsolutePath(path), true, path)
  }
  for (const path of ['', '  ', 'work\\x', './x', '../x', 'C:relative', 'C:', '\\\\server']) {
    assert.equal(isAbsolutePath(path), false, path)
  }
})