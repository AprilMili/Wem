/**
 * 对话 store 测试共用的会话快照替身：store 只读 main_agent 的 history / run_state / 待办与 roster 数组，
 * 这里把别的生成字段塞最小值，省得每个 store 测试各造一份。
 */
import type { AgentRunStateView } from '@/api/generated/AgentRunStateView'
import type { SessionSnapshot } from '@/api/generated/SessionSnapshot'

export function sessionSnapshot(
  sessionId: string,
  options: { runState?: AgentRunStateView | null; resumedFrom?: bigint | null } = {},
): SessionSnapshot {
  return {
    session_id: sessionId,
    folder: 'L:\\w',
    roster: { main_agent: { id: 'main' }, sub_agents: [], tasks: [] },
    queued_inputs: [],
    main_agent: {
      session_id: sessionId,
      agent_id: 'main',
      kind: 'main',
      parent: null,
      name: 'main',
      summary: '',
      run_state: options.runState ?? 'idle',
      config: { model: 'test/model', thinking: null, enabled_sources: [] },
      history: { entries: [], next_cursor: null },
      stream_epoch: 'epoch-1',
      last_seq: 0,
      resumed_from: options.resumedFrom ?? null,
      pending_approval: null,
      pending_question: null,
      usage: {
        input_tokens: null,
        output_tokens: null,
        cached_input_tokens: null,
        cache_creation_input_tokens: null,
        context_used: 0,
        context_max: 0,
      },
      last_run: null,
    },
  } as unknown as SessionSnapshot
}