/**
 * FileEditor — 文件标签的内容：Monaco 编辑器（VSCode 同款）
 *
 * 正文来自 daemon 的 fs.read（按文件夹）；保存走 fs.write，交回读到时的 version：磁盘上那份
 * 变了就回 conflict，这里给人三个出口，不自动覆盖。草稿住在 fileEditorStore 里，切标签不丢。
 * 只读查看（文件在已打开的文件夹之外，按它自己的文件夹读）、二进制、被截断、超过大小或行数
 * 上限、后端没给版本号——这些情况只给看，不给存。
 */

import { useEffect, useState } from 'react'
import Editor, { DiffEditor, type OnMount } from '@monaco-editor/react'
import { ExternalLink, FolderOpen } from 'lucide-react'
import { openExternally, readFile, writeFile } from '@/api/fs'
import type { FileContent } from '@/api/fs'
import { fetchServerInfo } from '@/api/serverInfo'
import { fileBaseName, fileExtension } from '@/api/fileKind'
import { Button } from '@/components/ui/button'
import { isWithin, parentDir } from '@/lib/paths'
import { enterContext } from '@/lib/enterContext'
import { editLimit } from '@/lib/fileEditPolicy'
import { applyMonacoTheme, languageForPath } from '@/lib/monaco'
import { isDirty, useFileEditorStore } from '@/stores/fileEditorStore'
import { useFolderStore } from '@/stores/folderStore'
import { useTheme } from '@/theme'
import { Breadcrumb } from './Breadcrumb'

type Loaded = { path: string; file: FileContent } | { path: string; error: string }

/** 大小显示：KB 以下按字节，再往上按 KB/MB（协议里是 u64，ts-rs 生成的是 bigint） */
function formatBytes(bytes: bigint | number): string {
  const value = Number(bytes)
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`
  return `${(value / 1024 / 1024).toFixed(1)} MB`
}

export function FileEditor({ filePath }: { filePath: string }) {
  const workingFolder = useFolderStore((s) => s.dir)
  /** 「只读查看」：按文件自己的文件夹读。记着是哪个文件，换文件不带走 */
  const [readOnly, setReadOnly] = useState<{ file: string; folder: string } | null>(null)
  const viewingReadOnly = readOnly !== null && readOnly.file === filePath
  const folder = viewingReadOnly ? readOnly.folder : workingFolder
  const session = useFileEditorStore((s) => s.sessions[filePath])
  const [loaded, setLoaded] = useState<Loaded | null>(null)
  const [failure, setFailure] = useState<string | null>(null)
  const [version, setVersion] = useState<string | null>(null)
  const [cursor, setCursor] = useState({ line: 1, column: 1 })
  const [comparing, setComparing] = useState(false)
  const resolved = useTheme().resolved
  const themeName = `wem-${resolved}`

  useEffect(() => {
    if (folder === null) return
    // 有没保存的改动时不重读：重读会把草稿冲掉。session 不进依赖，重读只在换文件/换文件夹时触发
    if (isDirty(session)) return
    let cancelled = false
    readFile(folder, filePath)
      .then((file) => {
        if (cancelled) return
        setLoaded({ path: filePath, file })
        setFailure(null)
        useFileEditorStore.getState().loaded(filePath, { content: file.content, version: file.version })
      })
      .catch((error: unknown) => {
        if (cancelled) return
        setFailure(error instanceof Error ? error.message : String(error))
      })
    return () => {
      cancelled = true
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [folder, filePath])

  useEffect(() => {
    if (failure === null) return
    void fetchServerInfo()
      .then((info) => setVersion(info.version))
      .catch(() => setVersion(null))
  }, [failure])

  useEffect(() => {
    // 等 ThemeProvider 把 .dark 挂到 <html> 上之后再取令牌：它的 effect 在父层，晚于这里执行
    const frame = requestAnimationFrame(() => applyMonacoTheme(resolved))
    return () => cancelAnimationFrame(frame)
  }, [resolved])

  /** 保存：交回读到时的 version；传了 expected 就是「保留我的」（以冲突时的磁盘版本再写一次） */
  const save = async (expected?: string | null): Promise<void> => {
    const current = useFileEditorStore.getState().sessions[filePath]
    const folderNow = useFolderStore.getState().dir
    if (current === undefined || current.saving || folderNow === null) return
    const store = useFileEditorStore.getState()
    store.saving(filePath)
    try {
      const outcome = await writeFile(folderNow, filePath, current.draft, expected === undefined ? current.baseVersion : expected)
      if (outcome.conflict !== null) {
        store.conflicted(filePath, {
          currentVersion: outcome.conflict.current_version,
          disk: outcome.conflict.content,
        })
        return
      }
      store.saved(filePath, outcome.version)
      setLoaded((previous) =>
        previous !== null && 'file' in previous
          ? { ...previous, file: { ...previous.file, content: current.draft } }
          : previous,
      )
    } catch (error) {
      store.failed(filePath, error instanceof Error ? error.message : String(error))
    }
  }

  /** 用它的：丢掉我的改动，按磁盘现状重读 */
  const takeTheirs = async (): Promise<void> => {
    const current = useFileEditorStore.getState().sessions[filePath]
    if (current === undefined || current.conflict === null) return
    setComparing(false)
    const fresh = folder !== null ? await readFile(folder, filePath).catch(() => null) : null
    const content = fresh?.content ?? current.conflict.disk
    useFileEditorStore.getState().loaded(filePath, {
      content,
      version: fresh?.version ?? current.conflict.currentVersion,
    })
    if (fresh !== null) setLoaded({ path: filePath, file: fresh })
  }

  const onMount: OnMount = (editor, monacoApi) => {
    editor.addCommand(monacoApi.KeyMod.CtrlCmd | monacoApi.KeyCode.KeyS, () => void save())
    editor.onDidChangeCursorPosition((event) =>
      setCursor({ line: event.position.lineNumber, column: event.position.column }),
    )
  }

  if (folder === null || failure !== null) {
    return (
      <ReadError
        file={filePath}
        workingFolder={workingFolder}
        message={failure}
        version={version}
        onOpenFolder={() => void enterContext({ kind: 'workbench', folder: parentDir(filePath) })}
        onReadOnly={() => setReadOnly({ file: filePath, folder: parentDir(filePath) })}
      />
    )
  }
  const file = loaded !== null && loaded.path === filePath && 'file' in loaded ? loaded.file : null
  if (file === null) return <Hint>加载中…</Hint>

  const limit = editLimit(file)
  const locked = viewingReadOnly || !limit.editable
  const lockedReason = viewingReadOnly ? `只读查看：按文件自己的文件夹读取（${readOnly.folder}）` : limit.reason
  const dirty = isDirty(session)
  // 回调里拿不到 session.conflict 的收窄，先取出来
  const conflict = session?.conflict ?? null
  const lines = file.content.split('\n').length
  const language = languageForPath(filePath)

  if (comparing && session !== undefined && session.conflict !== null) {
    return (
      <div className="flex h-full min-h-0 flex-col">
        <div className="flex shrink-0 items-center gap-2 border-b border-border px-3 py-1 text-xs text-muted-foreground">
          <span className="min-w-0 flex-1 truncate">
            左：磁盘上现在的 · 右：我的（{fileBaseName(filePath)}）
          </span>
          <Button variant="outline" size="xs" onClick={() => setComparing(false)}>
            返回编辑
          </Button>
        </div>
        {/* keepCurrent*：不让封装在卸载时先销毁模型，Monaco 的 diff 部件重置模型时发现已被销毁会抛错 */}
        <DiffEditor
          theme={themeName}
          language={language}
          original={session.conflict.disk}
          modified={session.draft}
          keepCurrentOriginalModel
          keepCurrentModifiedModel
          options={{ readOnly: true, renderSideBySide: true, automaticLayout: true }}
        />
      </div>
    )
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      {locked && (
        <div className="flex shrink-0 items-center gap-2 border-b border-border bg-muted/30 px-3 py-1 text-[11px] text-muted-foreground">
          <span className="min-w-0 flex-1 truncate">{lockedReason}</span>
          {viewingReadOnly && (
            <button onClick={() => setReadOnly(null)} className="shrink-0 underline cursor-pointer hover:text-foreground">
              恢复
            </button>
          )}
        </div>
      )}
      {conflict !== null && (
        <div className="flex shrink-0 items-center gap-2 border-b border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs text-foreground">
          <span className="min-w-0 flex-1 truncate">
            磁盘上的文件在你读过之后被改过（agent 或别的工具）。先对比，再决定留哪一份。
          </span>
          <Button variant="outline" size="xs" onClick={() => setComparing(true)}>
            对比
          </Button>
          <Button variant="outline" size="xs" onClick={() => void save(conflict.currentVersion)}>
            保留我的
          </Button>
          <Button variant="outline" size="xs" onClick={() => void takeTheirs()}>
            用它的
          </Button>
        </div>
      )}
      {session !== undefined && session.error !== null && (
        <div className="shrink-0 border-b border-destructive/30 bg-destructive/10 px-3 py-1.5 text-xs text-destructive">
          保存失败：{session.error}
        </div>
      )}

      <div className="flex shrink-0 items-center gap-2 border-b border-border px-3 py-1 text-[11px] text-muted-foreground">
        <Breadcrumb key={filePath} folder={folder} filePath={filePath} />
        {fileExtension(filePath) === 'wemd' && (
          <span className="shrink-0 text-amber-600">未对上知识库文档，显示原始内容</span>
        )}
        {/* 只拿到了前一段、或者大到了不进编辑器的文件：完整的那份交给系统应用 */}
        {(file.truncated || !limit.editable) && (
          <Button
            variant="outline"
            size="xs"
            className="shrink-0"
            onClick={() => void openExternally(filePath).catch(() => {})}
          >
            <ExternalLink /> 打开完整文件
          </Button>
        )}
      </div>

      {file.is_binary ? (
        <div className="flex flex-col items-center gap-3 p-6 text-center">
          <p className="text-sm text-muted-foreground">
            二进制文件，没有正文预览（{formatBytes(file.size_bytes)}）。要看就用系统应用打开。
          </p>
          <Button variant="outline" size="sm" onClick={() => void openExternally(filePath).catch(() => {})}>
            <ExternalLink /> 用系统应用打开
          </Button>
        </div>
      ) : (
        <>
          {file.truncated && (
            <div className="shrink-0 border-b border-amber-500/30 bg-amber-500/10 px-3 py-1 text-[11px] text-amber-700">
              已截断：文件共 {formatBytes(file.size_bytes)}，这里给出前 {formatBytes(file.returned_bytes)}（{lines} 行）。
              完整内容请「打开完整文件」。
            </div>
          )}
          <div className="min-h-0 flex-1">
            <Editor
              theme={themeName}
              path={filePath}
              language={language}
              value={session?.draft ?? file.content}
              onChange={(value) => useFileEditorStore.getState().edit(filePath, value ?? '')}
              onMount={onMount}
              options={{
                readOnly: locked,
                minimap: { enabled: false },
                automaticLayout: true,
                fontSize: 13,
                scrollBeyondLastLine: false,
                renderWhitespace: 'selection',
                tabSize: 2,
              }}
            />
          </div>
        </>
      )}

      <div className="flex h-6 shrink-0 items-center gap-3 border-t border-border px-2 text-[11px] text-muted-foreground">
        <span className="min-w-0 flex-1 truncate" title={filePath}>
          {filePath}
        </span>
        <span>
          行 {cursor.line}，列 {cursor.column}
        </span>
        <span>UTF-8</span>
        {dirty && <span className="text-primary">● 未保存</span>}
        {!locked && (
          <Button variant="ghost" size="xs" disabled={!dirty || session?.saving === true} onClick={() => void save()}>
            {session?.saving === true ? '保存中…' : '保存'}
          </Button>
        )}
      </div>
    </div>
  )
}

/**
 * 读失败的出口。daemon 只回一句「路径不可读：路径在工作目录之外」，不带是哪个文件、
 * 哪个文件夹；两个字符串客户端都有，这里拼成能行动的一句，再给三条出路。
 */
function ReadError({
  file,
  workingFolder,
  message,
  version,
  onOpenFolder,
  onReadOnly,
}: {
  file: string
  workingFolder: string | null
  message: string | null
  version: string | null
  onOpenFolder(): void
  onReadOnly(): void
}) {
  const noFolder = workingFolder === null
  // 客户端先按同一套形态判一次；daemon 说「之外」也算（符号链接展开后在文件夹外，客户端判不出）
  const outside = !noFolder && (!isWithin(workingFolder, file) || (message ?? '').includes('之外'))
  const reason = noFolder
    ? '还没有打开文件夹。'
    : outside
      ? `它在已打开的文件夹之外（${workingFolder}）。`
      : (message ?? '')
  return (
    <div className="flex flex-col items-center gap-3 p-6 text-center">
      <p className="text-sm text-foreground break-all">
        打不开「{file}」：{reason}
      </p>
      <div className="flex flex-wrap justify-center gap-2">
        {(noFolder || outside) && (
          <>
            <Button variant="outline" size="sm" onClick={onOpenFolder}>
              <FolderOpen /> 打开所在文件夹
            </Button>
            <Button variant="outline" size="sm" onClick={onReadOnly}>
              只读查看
            </Button>
          </>
        )}
        <Button variant="outline" size="sm" onClick={() => void openExternally(file).catch(() => {})}>
          <ExternalLink /> 用系统应用打开
        </Button>
      </div>
      {version !== null && <p className="text-[11px] text-muted-foreground">daemon {version}</p>}
    </div>
  )
}

function Hint({ children }: { children: React.ReactNode }) {
  return <p className="px-3 py-4 text-center text-xs text-muted-foreground">{children}</p>
}