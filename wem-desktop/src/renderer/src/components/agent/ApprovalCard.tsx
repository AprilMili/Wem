/**
 * ApprovalCard — 审批卡：这一步要用户点头才继续（允许一次 / 拒绝）
 */

import { Check, Wrench, X } from 'lucide-react'
import type { ApprovalDecision } from '@/api/agent'
import type { PendingApproval } from '@/stores/chat'

export function ApprovalCard({
  approval,
  onApprove,
}: {
  approval: PendingApproval
  onApprove(decision: ApprovalDecision): void
}) {
  return (
    <div className="shrink-0 border-t border-border p-3 bg-muted/30">
      <div className="flex items-center gap-2 mb-1">
        <Wrench className="h-4 w-4 text-primary shrink-0" />
        <span className="text-sm font-medium">{approval.toolName}</span>
      </div>
      <p className="text-xs text-muted-foreground mb-2 ml-6">{approval.message}</p>
      <div className="flex gap-2 ml-6">
        <button
          onClick={() => onApprove({ action: 'allow_once' })}
          className="flex items-center gap-1 px-3 py-1 rounded-md bg-primary text-primary-foreground text-xs cursor-pointer hover:opacity-90 transition-opacity"
        >
          <Check className="h-3 w-3" /> 允许
        </button>
        <button
          onClick={() => onApprove({ action: 'deny' })}
          className="flex items-center gap-1 px-3 py-1 rounded-md bg-destructive/10 text-destructive text-xs cursor-pointer hover:bg-destructive/20 transition-colors"
        >
          <X className="h-3 w-3" /> 拒绝
        </button>
      </div>
    </div>
  )
}