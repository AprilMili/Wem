/**
 * daemon 的对外状态
 *
 * 主进程产出、界面消费的唯一一份（docs/06-clients/desktop/02-implementation.md
 * 「Supervisor API」）。两个进程都要懂它，所以它住在 shared/，不归任何一边。
 */
export type DaemonStatus =
  | { kind: 'connecting' }
  | { kind: 'ready'; version: string; owned: boolean; port: number }
  | { kind: 'version_mismatch'; running: string; expected: string }
  | { kind: 'starting' }
  | { kind: 'failed'; reason: string; logPath: string }
  | { kind: 'stopped' }