/**
 * 删除前的确认对话框：文案由 treeDeleteCopy 给，文件与文档写明「进回收站」，
 * 知识库空文件夹按 folders.delete 的后端规则写清只删空目录。
 */

import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import type { DeleteConfirmCopy } from './treeDeleteCopy'

export function DeleteConfirmDialog({
  copy,
  busy = false,
  finalFocus,
  onConfirm,
  onCancel,
}: {
  copy: DeleteConfirmCopy
  busy?: boolean
  /** 关闭后把焦点还回哪一行 */
  finalFocus?: () => HTMLElement | null
  onConfirm(): void
  onCancel(): void
}) {
  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next && !busy) onCancel()
      }}
    >
      <DialogContent className="sm:max-w-sm" finalFocus={finalFocus}>
        <DialogHeader>
          <DialogTitle>{copy.title}</DialogTitle>
          <DialogDescription>{copy.description}</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onCancel} disabled={busy}>
            取消
          </Button>
          <Button type="button" variant="destructive" onClick={onConfirm} disabled={busy}>
            {busy ? '正在删除…' : copy.confirmLabel}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}