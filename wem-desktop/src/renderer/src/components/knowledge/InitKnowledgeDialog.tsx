/**
 * InitKnowledgeDialog — 在工作台文件夹底下建一个子文件夹并把它初始化成知识库
 *
 * 名字默认 WemNotes，可以改。那个位置已经是一个知识库就直接打开它；已经存在但不是知识库的
 * 文件夹不往里写 .wem，报清楚让用户换个名字。空名字与非法名字由 initIn 统一校验，错误就地显示。
 */

import { useRef, useState } from 'react'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { DEFAULT_KNOWLEDGE_FOLDER } from '@/stores/knowledgeBases'
import { fileBaseName } from '@/lib/paths'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

interface Props {
  /** 建在哪个工作台文件夹下面（入口在选了文件夹时才可点） */
  folder: string
  onClose(): void
}

export function InitKnowledgeDialog({ folder, onClose }: Props) {
  const initIn = useWorkspaceStore((s) => s.initIn)
  /** 打开它的那个按钮：输入框 autoFocus 会先抢走焦点，关掉时得把焦点还回打开的控件 */
  const opener = useRef<HTMLElement | null>(
    typeof document !== 'undefined' &&
      document.activeElement instanceof HTMLElement &&
      document.activeElement !== document.body
      ? document.activeElement
      : null,
  )
  const [name, setName] = useState(DEFAULT_KNOWLEDGE_FOLDER)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const trimmed = name.trim()

  const submit = (): void => {
    if (busy) return
    setBusy(true)
    setError(null)
    // 空名字、点开头、带斜杠都由 initIn 的 checkKnowledgeFolderName 给一句人话
    void initIn(folder, trimmed)
      .then(onClose)
      .catch((cause: unknown) => {
        setError(describe(cause))
        setBusy(false)
      })
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next && !busy) onClose()
      }}
    >
      <DialogContent className="sm:max-w-sm" finalFocus={() => opener.current}>
        <form
          className="flex flex-col gap-4"
          onSubmit={(event) => {
            event.preventDefault()
            submit()
          }}
        >
          <DialogHeader>
            <DialogTitle>初始化知识库</DialogTitle>
            <DialogDescription>
              在「{fileBaseName(folder)}」底下建一个子文件夹，里面建 .wem——它的文档和索引都放在那儿。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-2">
            <Label htmlFor="new-knowledge-folder" className="text-sm font-normal">
              文件夹名字
            </Label>
            <Input
              id="new-knowledge-folder"
              autoFocus
              value={name}
              disabled={busy}
              aria-invalid={error !== null}
              onChange={(event) => {
                setName(event.target.value)
                setError(null)
              }}
            />
          </div>
          {error !== null && (
            <p role="alert" className="text-xs text-danger select-text">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose} disabled={busy}>
              取消
            </Button>
            <Button type="submit" disabled={busy}>
              {busy ? '正在初始化…' : trimmed === '' ? '初始化' : `初始化「${trimmed}」`}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
