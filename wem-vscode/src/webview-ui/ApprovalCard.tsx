/**
 * ApprovalCard — 审批卡：这一步要用户点头才继续（允许一次 / 拒绝）
 */

import type { ApprovalDecision } from './chatApi'
import type { PendingApproval } from './chatState'

export function ApprovalCard({
  approval,
  onDecide,
}: {
  approval: PendingApproval
  onDecide(decision: ApprovalDecision): void
}): React.ReactElement {
  return (
    <section className="approval">
      <header>
        <strong>{approval.toolName}</strong>
        <span>请求批准</span>
      </header>
      <p>{approval.message}</p>
      <div className="actions">
        <button className="primary" onClick={() => onDecide({ action: 'allow_once' })}>
          允许
        </button>
        <button className="danger" onClick={() => onDecide({ action: 'deny' })}>
          拒绝
        </button>
      </div>
    </section>
  )
}