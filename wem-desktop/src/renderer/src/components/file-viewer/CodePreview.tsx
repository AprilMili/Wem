/**
 * CodePreview — 代码/文本预览（CodeMirror 6，只读）
 *
 * 内容来自 daemon 的 fs.read（会话作用域）：渲染进程不碰本地文件系统。截断由 daemon
 * 表达（truncated + size_bytes + returned_bytes），这里如实显示——不静默少一段；想
 * 看全文就「打开完整文件」，把这件事交回系统应用。
 */

import { useEffect, useRef, useState } from 'react'
import { EditorState } from '@codemirror/state'
import { EditorView, lineNumbers } from '@codemirror/view'
import { defaultHighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { ExternalLink, FolderOpen } from 'lucide-react'
import { openExternally, revealInFolder, readFile } from '@/api/fs'
import type { FileContent } from '@/api/fs'
import { fileBaseName, fileExtension, languageFromPath } from '@/api/fileKind'
import { getLanguageExtension } from '@/components/editor/blocks/codeblock/cm6-languages'
import { wemCmHighlight, wemCmTheme } from '@/components/editor/blocks/codeblock/cm6-theme'
import { useAgentStore } from '@/stores/agentStore'

type Loaded = { path: string; file: FileContent } | { path: string; error: string }

/** 大小显示：KB 以下按字节，再往上按 KB/MB（协议里是 u64，ts-rs 生成的是 bigint） */
function formatBytes(bytes: bigint | number): string {
  const value = Number(bytes)
  if (value < 1024) return `${value} B`
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`
  return `${(value / 1024 / 1024).toFixed(1)} MB`
}

export function CodePreview({ filePath }: { filePath: string }) {
  const sessionId = useAgentStore((s) => s.ctx.sessionId)
  const [loaded, setLoaded] = useState<Loaded | null>(null)
  const containerRef = useRef<HTMLDivElement>(null)
  const viewRef = useRef<EditorView | null>(null)

  useEffect(() => {
    if (sessionId === null) return
    let cancelled = false
    readFile(sessionId, filePath)
      .then((file) => {
        if (!cancelled) setLoaded({ path: filePath, file })
      })
      .catch((error: unknown) => {
        if (!cancelled) setLoaded({ path: filePath, error: error instanceof Error ? error.message : String(error) })
      })
    return () => {
      cancelled = true
    }
  }, [sessionId, filePath])

  const current = loaded !== null && loaded.path === filePath ? loaded : null
  const text = current !== null && 'file' in current && !current.file.is_binary ? current.file.content : null

  // CodeMirror 实例：只读、带行号、按扩展名挑语言
  useEffect(() => {
    const container = containerRef.current
    if (container === null || text === null) return
    viewRef.current?.destroy()
    const view = new EditorView({
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers(),
          wemCmTheme,
          wemCmHighlight,
          syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
          getLanguageExtension(languageFromPath(filePath)),
          EditorState.readOnly.of(true),
          EditorView.editable.of(false),
          EditorView.lineWrapping,
        ],
      }),
      parent: container,
    })
    viewRef.current = view
    return () => {
      view.destroy()
      viewRef.current = null
    }
  }, [text, filePath])

  if (sessionId === null) {
    return <Hint>文件属于会话的工作目录：先在文件夹对话里开一个会话</Hint>
  }
  if (current === null) return <Hint>加载中…</Hint>
  if ('error' in current) return <Hint>打不开：{current.error}</Hint>

  const { file } = current
  const lines = file.content === '' ? 0 : file.content.split('\n').length

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border px-3 py-1 text-[11px] text-muted-foreground">
        <span className="font-medium text-foreground">{fileBaseName(filePath)}</span>
        <span>{languageFromPath(filePath)}</span>
        <span>{formatBytes(file.size_bytes)}</span>
        {fileExtension(filePath) === 'wemd' && <span className="text-amber-600">未对上知识库文档，显示原始内容</span>}
        <div className="flex-1" />
        <button
          onClick={() => void openExternally(filePath).catch(() => {})}
          className="flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent/40 hover:text-foreground cursor-pointer"
          title="用系统默认应用打开完整文件"
        >
          <ExternalLink className="h-3 w-3" /> 打开完整文件
        </button>
        <button
          onClick={() => void revealInFolder(filePath).catch(() => {})}
          className="flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent/40 hover:text-foreground cursor-pointer"
          title="在资源管理器里定位"
        >
          <FolderOpen className="h-3 w-3" /> 定位
        </button>
      </div>

      {file.is_binary ? (
        <Hint>二进制文件，没有正文预览（{formatBytes(file.size_bytes)}）</Hint>
      ) : (
        <>
          {file.truncated && (
            <div className="shrink-0 border-b border-amber-500/30 bg-amber-500/10 px-3 py-1 text-[11px] text-amber-700">
              已截断：文件共 {formatBytes(file.size_bytes)}，这里给出前 {formatBytes(file.returned_bytes)}（{lines} 行）。
              完整内容请「打开完整文件」。
            </div>
          )}
          <div ref={containerRef} className="min-h-0 flex-1 overflow-auto" />
        </>
      )}
    </div>
  )
}

function Hint({ children }: { children: React.ReactNode }) {
  return <p className="px-3 py-4 text-center text-xs text-muted-foreground">{children}</p>
}
