/**
 * CollectDialog — 「收录到知识库」：挑收进哪个知识库、哪个文件夹，把一篇单文件 .wemd 移进去
 *
 * 目标知识库默认是当前选中的那个；文件夹留空就是根，已有的文件夹列成候选。收录之后文件和索引都归
 * 知识库，原来那个单文件标签换绑成知识库里的文档标签（见 collect.ts）。
 */

import { useEffect, useState } from 'react'
import { listDocuments } from '@/api/knowledge'
import { fileBaseName } from '@/lib/paths'
import { useWorkspaceStore } from '@/stores/workspaceStore'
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
import { collectToKnowledge } from './collect'
import { scopeLabel } from './labels'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function CollectDialog({ path, onClose }: { path: string; onClose(): void }) {
  const bases = useWorkspaceStore((s) => s.list)
  const current = useWorkspaceStore((s) => s.current)
  const [targetId, setTargetId] = useState<string | null>(current ?? bases[0]?.id ?? null)
  const [folder, setFolder] = useState('')
  /** 哪个知识库里已经有的文件夹（填的时候可以挑）；还没拉回来的、或者不是这个知识库的不显示 */
  const [listedFolders, setListedFolders] = useState<{ targetId: string; folders: string[] } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const target = bases.find((base) => base.id === targetId) ?? null
  const folders = listedFolders !== null && listedFolders.targetId === targetId ? listedFolders.folders : []

  useEffect(() => {
    if (targetId === null) return
    let cancelled = false
    listDocuments(targetId)
      .then((docs) => {
        if (cancelled) return
        const next = [...new Set(docs.map((doc) => doc.folder).filter((name) => name !== ''))].sort()
        setListedFolders({ targetId, folders: next })
      })
      .catch(() => {
        // 列不出文档就不给候选：文件夹照样能手填，收录时 daemon 会建
        if (!cancelled) setListedFolders({ targetId, folders: [] })
      })
    return () => {
      cancelled = true
    }
  }, [targetId])

  const submit = (): void => {
    if (busy || target === null) return
    setBusy(true)
    setError(null)
    void collectToKnowledge(target, folder.trim(), path)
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
      <DialogContent className="sm:max-w-md">
        <form
          className="flex flex-col gap-4"
          onSubmit={(event) => {
            event.preventDefault()
            submit()
          }}
        >
          <DialogHeader>
            <DialogTitle>收录到知识库</DialogTitle>
            <DialogDescription>
              把「{fileBaseName(path)}」移进知识库的文件夹，收录之后它在文档树和搜索里都找得到；原文件会被移走。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-2">
            <Label className="text-sm font-normal">收进哪个知识库</Label>
            {bases.length === 0 ? (
              <p className="text-xs text-muted-foreground">还没有打开任何知识库，先初始化一个</p>
            ) : (
              <ul className="max-h-40 overflow-y-auto rounded-md border border-border-subtle p-1">
                {bases.map((base) => (
                  <li key={base.id}>
                    <button
                      type="button"
                      onClick={() => setTargetId(base.id)}
                      title={base.root}
                      className={`flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm transition-colors cursor-pointer ${
                        base.id === targetId
                          ? 'bg-accent text-foreground'
                          : 'text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground'
                      }`}
                    >
                      <span className="min-w-0 flex-1 truncate">{base.name}</span>
                      <span className="shrink-0 text-xs text-muted-foreground">{scopeLabel(base)}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>
          <div className="space-y-2">
            <Label htmlFor="collect-folder" className="text-sm font-normal">
              文件夹
            </Label>
            <Input
              id="collect-folder"
              list="collect-folders"
              value={folder}
              disabled={busy}
              placeholder="根（留空）"
              onChange={(event) => {
                setFolder(event.target.value)
                setError(null)
              }}
            />
            <datalist id="collect-folders">
              {folders.map((name) => (
                <option key={name} value={name} />
              ))}
            </datalist>
            <p className="text-xs text-muted-foreground">相对知识库根的文件夹，留空就放在根上；不在就建出来。</p>
          </div>
          {error !== null && <p className="text-xs text-destructive">{error}</p>}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose} disabled={busy}>
              取消
            </Button>
            <Button type="submit" disabled={busy || target === null}>
              {busy ? '正在收录…' : '收录'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
