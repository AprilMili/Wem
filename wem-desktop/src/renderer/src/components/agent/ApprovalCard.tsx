/**
 * ApprovalCard — 审批卡：这一步要用户点头才继续（允许一次 / 拒绝）
 */

import { Check, Wrench, X } from 'lucide-react'
import type { ApprovalDecision } from '@/api/agent'
import type { PendingApproval } from '@/stores/chat'
import { Button } from '@/components/ui/button'

export function ApprovalCard({
  approval,
  onApprove,
}: {
  approval: PendingApproval
  onApprove(decision: ApprovalDecision): void
}) {
  return (
    <div className="shrink-0 rounded-md bg-surface p-3">
      {/* 决定并进标题行右侧：动作不另起一行 */}
      <div className="flex items-center gap-2">
        <Wrench className="h-4 w-4 text-primary shrink-0" />
        <span className="min-w-0 flex-1 truncate text-sm font-medium">{approval.toolName}</span>
        <Button size="sm" onClick={() => onApprove({ action: 'allow_once' })}>
          <Check /> 允许
        </Button>
        {/* 次要操作：只有「允许」是实心主按钮；拒绝用危险色文字，底色只在悬停时出现 */}
        <Button
          size="sm"
          variant="ghost"
          onClick={() => onApprove({ action: 'deny' })}
          className="text-danger hover:bg-danger/10 hover:text-danger"
        >
          <X /> 拒绝
        </Button>
      </div>
      <p className="mt-1 ml-6 max-h-40 overflow-y-auto whitespace-pre-wrap text-xs text-muted-foreground">{approval.message}</p>
    </div>
  )
}