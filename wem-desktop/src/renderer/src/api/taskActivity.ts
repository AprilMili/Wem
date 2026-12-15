/**
 * 任务状态的宽判（纯函数，不碰传输层；与 api/tasks.ts 分开住，因为那份引着 ws，进不了 node --test）
 *
 * **状态取自 daemon 的登记状态列（`RosterEntry.status`），取值没有在协议里固定**，
 * 所以这里只做宽判：认识的在跑词算 active、认识的终态词算 finished，其余一律当
 * active——宁可多轮询一会儿，也不在任务还在跑的时候停掉输出（那会变成「输出卡住」）。
 * 未知终态由「任务行从 roster 里消失就停」兜住。
 */

export type TaskActivity = 'active' | 'finished'

/** 认识的「还在跑」字样 */
const ACTIVE_WORDS = ['running', 'started', 'active', 'pending', 'working', 'in_progress', 'spawned']

/** 认识的终态字样；用 includes 匹配，好兜住 `exited(0)`、`failed: ...` 这类带尾巴的写法 */
const FINISHED_WORDS = [
  'done', 'finished', 'complete', 'exit', 'success', 'fail', 'error',
  'cancel', 'kill', 'stop', 'timeout', 'interrupt', 'abort',
]

export function taskActivity(status: string): TaskActivity {
  const normalized = status.toLowerCase()
  if (FINISHED_WORDS.some((word) => normalized.includes(word))) return 'finished'
  if (ACTIVE_WORDS.some((word) => normalized.includes(word))) return 'active'
  return 'active'
}
