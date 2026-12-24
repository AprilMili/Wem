import assert from 'node:assert/strict'
import { test } from 'node:test'
import { daemonBanner } from './daemonBanner.ts'

test('启动失败：带原因与日志路径，给重试按钮', () => {
  const banner = daemonBanner({ kind: 'failed', reason: '30 秒内退出 4 次', logPath: 'C:\\wem\\logs\\desktop-daemon.log' })
  assert.deepEqual(banner, {
    kind: 'failed',
    title: 'daemon 没有启动起来',
    detail: '30 秒内退出 4 次',
    logPath: 'C:\\wem\\logs\\desktop-daemon.log',
    retryLabel: '重试启动',
  })
})

test('协议版本不符：两个版本号都写出来；对方不报版本写「未知」而不是 null', () => {
  const numeric = daemonBanner({ kind: 'version_mismatch', runningProtocol: 1, expectedProtocol: 2 })
  assert.equal(numeric?.kind, 'version_mismatch')
  assert.match(numeric?.detail ?? '', /daemon 的协议版本是 1，本程序需要 2/)
  assert.equal(numeric?.logPath, null)
  const unknown = daemonBanner({ kind: 'version_mismatch', runningProtocol: null, expectedProtocol: 2 })
  assert.match(unknown?.detail ?? '', /协议版本是 未知/)
  assert.doesNotMatch(unknown?.detail ?? '', /null|undefined/)
})

test('正常态不占提示条：就绪、连接中、启动中、停止、还没读到的状态都是 null', () => {
  for (const status of [
    null,
    { kind: 'ready', version: 'abc', owned: true, port: 6809 },
    { kind: 'connecting' },
    { kind: 'starting' },
    { kind: 'stopped' },
  ] as const) {
    assert.equal(daemonBanner(status), null, JSON.stringify(status))
  }
})