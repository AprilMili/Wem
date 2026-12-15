/**
 * 图片地址的解析（node --test 跑）：外链、本地绝对路径、相对路径三种各一条，外加画不出来的几种。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { localFileUrl, resolveImageSource, resolveLocalPath } from './imageSource.ts'

const FOLDER = { kind: 'folder', dir: 'L:\\work\\demo' } as const
const NOTE = { kind: 'note', assetUrl: (id: string) => `http://127.0.0.1:1/assets/w/d/${id}` } as const

test('外链原样用', () => {
  assert.deepEqual(resolveImageSource('https://example.com/a.png', FOLDER), { kind: 'url', src: 'https://example.com/a.png' })
})

test('本地绝对路径：盘符开头的原样，变成 file 地址', () => {
  assert.deepEqual(resolveImageSource('L:\\work\\demo\\shot.png', FOLDER), { kind: 'url', src: 'file:///L:/work/demo/shot.png' })
  assert.deepEqual(resolveImageSource('/home/me/a b.png', { kind: 'folder', dir: '/home/me' }), { kind: 'url', src: 'file:///home/me/a%20b.png' })
})

test('相对路径按工作台文件夹展开：. 和 .. 都认，跑出文件夹的不画（和 fs.read 一样不出文件夹）', () => {
  assert.deepEqual(resolveImageSource('./shot.png', FOLDER), { kind: 'url', src: 'file:///L:/work/demo/shot.png' })
  assert.deepEqual(resolveImageSource('img/../shot.png', FOLDER), { kind: 'url', src: 'file:///L:/work/demo/shot.png' })
  assert.deepEqual(resolveImageSource('img\\..\\shot.png', FOLDER), { kind: 'url', src: 'file:///L:/work/demo/shot.png' })
  assert.equal(resolveImageSource('..\\shot.png', FOLDER).kind, 'unsupported')
  assert.equal(resolveImageSource('shot.png', { kind: 'folder', dir: null }).kind, 'unsupported')
})

test('笔记里的 ref 是资源 ID，按工作空间和文档取', () => {
  assert.deepEqual(resolveImageSource('9f2c7b04', NOTE), { kind: 'url', src: 'http://127.0.0.1:1/assets/w/d/9f2c7b04' })
})

test('不支持的协议明确说不支持，不静默', () => {
  assert.deepEqual(resolveImageSource('data:image/png;base64,AAAA', FOLDER), { kind: 'unsupported', reason: '不支持 data: 地址的图片' })
  assert.deepEqual(resolveImageSource(undefined, FOLDER), { kind: 'unsupported', reason: '图片块没有地址' })
})

test('路径展开：根之上的 .. 停在根，分隔符跟基准走', () => {
  assert.equal(resolveLocalPath('C:\\work', '..\\..\\x.png'), 'C:\\x.png')
  assert.equal(resolveLocalPath('/home/me', '../../x.png'), '/x.png')
  assert.equal(localFileUrl('\\\\server\\share\\a.png'), 'file://server/share/a.png')
})
