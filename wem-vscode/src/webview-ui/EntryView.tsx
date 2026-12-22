/**
 * EntryView — 对话流里一条消息的渲染（用户 / 助手与思考折叠 / 工具 / 提示 / 边界 / 错误）
 */

import { useState } from 'react'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import type { Entry } from './chatState'

export function EntryView({ entry }: { entry: Entry }): React.ReactElement {
  const [open, setOpen] = useState(false)
  if (entry.kind === 'user') {
    return (
      <article className="message user">
        <div className="entry-meta">
          <span>You</span>
        </div>
        <p>{entry.content}</p>
      </article>
    )
  }
  if (entry.kind === 'assistant') {
    return (
      <article className="message assistant">
        <header className="entry-meta">
          <span>Wem</span>
          {entry.thinking && (
            <button className="disclosure" onClick={() => setOpen(!open)}>
              <span className="codicon codicon-lightbulb" />
              {open ? '收起思考' : '思考过程'}
            </button>
          )}
        </header>
        {open && entry.thinking && <pre className="thinking">{entry.thinking}</pre>}
        <div className="markdown">
          <ReactMarkdown remarkPlugins={[remarkGfm]}>{entry.content}</ReactMarkdown>
        </div>
        {entry.content && <CopyButton text={entry.content} />}
      </article>
    )
  }
  if (entry.kind === 'tool') {
    const icon =
      entry.status === 'running'
        ? 'codicon-sync spin'
        : entry.status === 'error'
          ? 'codicon-error'
          : 'codicon-pass'
    return (
      <details className={`tool ${entry.status}`}>
        <summary>
          <span className={`codicon ${icon}`} />
          <span className="tool-name">{entry.name}</span>
          <span className="tool-args">{entry.argsSummary}</span>
          <span className="tool-state">
            {entry.status === 'running' ? '运行中' : entry.status === 'error' ? '失败' : '完成'}
          </span>
        </summary>
        {entry.result && <pre>{entry.result}</pre>}
      </details>
    )
  }
  if (entry.kind === 'notice') return <div className="notice">{entry.text}</div>
  if (entry.kind === 'boundary') {
    return (
      <div className="boundary" title={entry.detail}>
        <span className="boundary-line" />
        <span className="boundary-text">{entry.text}</span>
        <span className="boundary-line" />
      </div>
    )
  }
  return <div className="error">{entry.message}</div>
}

function CopyButton({ text }: { text: string }): React.ReactElement {
  const [copied, setCopied] = useState(false)
  async function copy(): Promise<void> {
    await navigator.clipboard.writeText(text).catch(() => {})
    setCopied(true)
    setTimeout(() => setCopied(false), 1200)
  }
  return (
    <button className="entry-action" onClick={() => void copy()} title="复制">
      <span className={`codicon ${copied ? 'codicon-pass' : 'codicon-copy'}`} />
      {copied ? '已复制' : '复制'}
    </button>
  )
}