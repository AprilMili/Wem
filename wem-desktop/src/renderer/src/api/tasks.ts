/**
 * 后台任务输出的只读视图
 *
 * 清单不在客户端攒：任务行来自会话的 roster（`session.subscribe` 的快照与
 * `session.metadata` 推送里的 `roster.tasks`）。输出只有按 id 读这一条路：
 * `session.task_output(session_id, task_id, offset)`——`offset` 是**字符**偏移
 * （daemon 侧按 `.chars()` 跳），每次返回 offset 之后的一段，所以界面按 offset
 * 轮询增量，不做全量重拉。
 *
 * 协议上没有任务输出的推送，任务行也没有时间戳/退出码/stdout-stderr 区分：
 * 这些字段到了再接，现在不编。状态字串怎么判在跑还是结束，见 taskActivity.ts（纯函数，有单测）。
 */

import type { TaskOutputResult } from './generated/TaskOutputResult'
import { rpcMethods } from './generated/rpcMethods'
import { wsClient } from './ws'

/** 读一段任务输出；offset 为 null 表示从头读（首拉） */
export function readTaskOutput(
  sessionId: string,
  taskId: string,
  offset: number | null,
): Promise<TaskOutputResult> {
  return wsClient.rpc<TaskOutputResult>(rpcMethods.session_task_output, {
    session_id: sessionId,
    task_id: taskId,
    offset,
  })
}
