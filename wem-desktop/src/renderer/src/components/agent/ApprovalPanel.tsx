/**
 * ApprovalPanel — 等待你回应的审批（右栏「审批」标签）
 *
 * 审批不做全屏遮罩：它是「agent 在等你一句话」，不是「要你离开当前工作」，
 * 所以落在标签里，和别的事并排看。
 */

import { Check, Wrench, X } from 'lucide-react'
import { useAgentStore } from '@/stores/agentStore'

export function ApprovalPanel() {
  const pending = useAgentStore((s) => s.ctx.pendingApproval)
  const approve = useAgentStore((s) => s.approve)

  if (pending === null) {
    return <p className="px-3 py-4 text-center text-xs text-muted-foreground">没有等你审批的请求</p>
  }

  return (
    <div className="p-2 text-[11px]">
      <p className="flex items-center gap-1.5 font-medium text-foreground">
        <Wrench className="h-3.5 w-3.5 text-primary" />
        {pending.toolName}
      </p>
      <p className="mt-1 break-all text-muted-foreground">{pending.message}</p>
      <div className="mt-2 flex gap-2">
        <button
          onClick={() => void approve({ action: 'allow_once' })}
          className="flex items-center gap-1 rounded-md bg-primary px-2.5 py-1 text-primary-foreground cursor-pointer hover:opacity-90"
        >
          <Check className="h-3 w-3" /> 允许
        </button>
        <button
          onClick={() => void approve({ action: 'deny' })}
          className="flex items-center gap-1 rounded-md bg-destructive/10 px-2.5 py-1 text-destructive cursor-pointer hover:bg-destructive/20"
        >
          <X className="h-3 w-3" /> 拒绝
        </button>
      </div>
    </div>
  )
}