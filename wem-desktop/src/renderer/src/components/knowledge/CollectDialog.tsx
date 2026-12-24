/**
 * CollectDialog — 「收录到知识库」：挑收进哪个知识库、哪个文件夹，把一篇单文件 .wemd 移进去
 *
 * 列表是全局那个加上当前工作台里的全部知识库；目标默认全局，文件夹留空就是根，已有的文件夹（含空文件夹）列成候选，
 * 也可以就地把这个文件夹新建出来。收录之后文件和索引都归知识库，原来那个单文件标签换绑成知识库里的文档标签（见 collect.ts）。
 * 知识库列表在弹框打开后才变（例如列表还在加载）时，目标按全局或第一个现推，不会停在「没得选」。
 */

import { useEffect, useState } from 'react'
import { createFolder, listDocumentsAndFolders } from '@/api/knowledge'
import { fileBaseName } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { basesForCollect } from '@/stores/knowledgeBases'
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
import { normalizeFolderPath } from './knowledgeTree'
import { scopeLabel } from './labels'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

export function CollectDialog({ path, onClose }: { path: string; onClose(): void }) {
  const all = useWorkspaceStore((s) => s.list)
  const current = useWorkspaceStore((s) => s.current)
  const workbench = useFolderStore((s) => s.dir)
  const bases = basesForCollect(all, workbench)
  const [chosenId, setChosenId] = useState<string | null>(current)
  const [folder, setFolder] = useState('')
  /** 哪个知识库里已经有的文件夹（填的时候可以挑）；还没拉回来的、或者不是这个知识库的不显示 */
  const [listedFolders, setListedFolders] = useState<{ targetId: string; folders: string[] } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [folderBusy, setFolderBusy] = useState(false)
  /** 新建文件夹成功后的那句反馈，跟着知识库走：换库不显示上一个库的结果 */
  const [folderNote, setFolderNote] = useState<{ targetId: string; text: string } | null>(null)
  // 用户点过哪个就用哪个（它已不在列表里就重新推）；没点时用全局，再没有就是第一个
  const target =
    bases.find((base) => base.id === chosenId) ??
    bases.find((base) => base.id === current) ??
    bases[0] ??
    null
  const targetId = target?.id ?? null
  const folders = listedFolders !== null && listedFolders.targetId === targetId ? listedFolders.folders : []

  useEffect(() => {
    if (targetId === null) return
    let cancelled = false
    listDocumentsAndFolders(targetId)
      .then(({ documents, folders: listed }) => {
        if (cancelled) return
        const next = [
          ...new Set([...listed.map((folder) => folder.path), ...documents.map((doc) => doc.folder)]),
        ]
          .filter((name) => name !== '')
          .sort()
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

  const createFolderInTarget = (): void => {
    if (busy || folderBusy || target === null) return
    const path = normalizeFolderPath(folder)
    if (path === '') {
      setError('文件夹名字不能为空')
      return
    }
    setFolderBusy(true)
    setError(null)
    setFolderNote(null)
    void createFolder(target.id, path)
      .then(() => {
        setFolderNote({ targetId: target.id, text: `已新建文件夹「${path}」` })
        setFolder(path)
        setListedFolders((previous) => {
          const base = previous !== null && previous.targetId === target.id ? previous.folders : []
          return { targetId: target.id, folders: [...new Set([...base, path])].sort() }
        })
      })
      .catch((cause: unknown) => setError(`新建文件夹失败：${describe(cause)}`))
      .finally(() => setFolderBusy(false))
  }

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
            <span className="block text-sm font-normal text-foreground">收进哪个知识库</span>
            {bases.length === 0 ? (
              <p className="text-xs text-muted-foreground">还没有打开任何知识库，先初始化一个</p>
            ) : (
              <ul aria-label="收进哪个知识库" className="max-h-40 overflow-y-auto rounded-md bg-muted/30 p-1">
                {bases.map((base) => (
                  <li key={base.id}>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => setChosenId(base.id)}
                      title={base.root}
                      aria-pressed={base.id === targetId}
                      className={`w-full justify-start gap-2 px-2 text-sm font-normal ${
                        base.id === targetId
                          ? 'bg-accent text-foreground'
                          : 'text-muted-foreground'
                      }`}
                    >
                      <span className="min-w-0 flex-1 truncate text-left">{base.name}</span>
                      <span className="shrink-0 text-xs font-normal text-muted-foreground">{scopeLabel(base)}</span>
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>
          <div className="space-y-2">
            <Label htmlFor="collect-folder" className="text-sm font-normal">
              文件夹
            </Label>
            <div className="flex items-center gap-2">
              <Input
                id="collect-folder"
                list="collect-folders"
                value={folder}
                disabled={busy}
                placeholder="根（留空）"
                className="min-w-0 flex-1"
                onChange={(event) => {
                  setFolder(event.target.value)
                  setError(null)
                  setFolderNote(null)
                }}
              />
              <Button
                type="button"
                variant="outline"
                className="shrink-0"
                disabled={busy || folderBusy || target === null || folder.trim() === ''}
                title="在选中的知识库里新建这个文件夹（可多级）"
                onClick={createFolderInTarget}
              >
                {folderBusy ? '新建中…' : '新建'}
              </Button>
            </div>
            <datalist id="collect-folders">
              {folders.map((name) => (
                <option key={name} value={name} />
              ))}
            </datalist>
            <p className="text-xs text-muted-foreground">
              相对知识库根的文件夹，留空就放在根上；可以点「新建」先建好，不在就建出来。
            </p>
            {folderNote !== null && folderNote.targetId === targetId && (
              <p role="status" className="text-xs text-muted-foreground">
                {folderNote.text}
              </p>
            )}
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
            <Button type="submit" disabled={busy || target === null}>
              {busy ? '正在收录…' : '收录'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
