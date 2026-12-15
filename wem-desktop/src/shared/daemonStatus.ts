/**
 * daemon 的对外状态
 *
 * 主进程产出、界面消费的唯一一份（docs/06-clients/desktop/02-implementation.md
 * 「Supervisor API」）。两个进程都要懂它，所以它住在 shared/，不归任何一边。
 */
export type DaemonStatus =
  | { kind: 'connecting' }
  /** version 是 daemon 的构建标识（git 短哈希 + dirty）：只给人看，不参与兼容判定 */
  | { kind: 'ready'; version: string; owned: boolean; port: number }
  /**
   * 协议语义版本对不上：runningProtocol 为 null 是对方老到不报协议版本。
   * 构建哈希不同不算——桌面端每改一次代码重编它就变，协议没变就仍然兼容
   */
  | { kind: 'version_mismatch'; runningProtocol: number | null; expectedProtocol: number }
  | { kind: 'starting' }
  | { kind: 'failed'; reason: string; logPath: string }
  | { kind: 'stopped' }

/** 协议版本号给人看的写法：拿不到（对方没报、或本程序的生成物没带）就写「未知」，不把 null/undefined 拼给用户 */
export function describeProtocolVersion(version: number | null | undefined): string {
  return typeof version === 'number' ? String(version) : '未知'
}