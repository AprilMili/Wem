/**
 * SessionLanding — 启动页：当前目录的会话列表（新建 / 打开 / 删除）
 */

import type { HostState } from './bridge'
import type { SessionSummary } from './generated/SessionSummary'

export function SessionLanding({
  folder,
  daemon,
  sessions,
  onNew,
  onOpen,
  onDelete,
}: {
  folder: string | null
  daemon: HostState['daemon']
  sessions: SessionSummary[]
  onNew(): void
  onOpen(id: string): void
  onDelete(id: string): void
}): React.ReactElement {
  const folderName = folder?.split(/[\\/]/).filter(Boolean).pop() ?? '当前目录'
  return (
    <div className="app landing-app">
      <header className="landing-top">
        <div className="brand-row">
          <span className="codicon codicon-sparkle brand-icon" />
          <span className="brand">Wem</span>
        </div>
        <span className={'connection-pill ' + daemon}>
          {daemon === 'connected' ? '本地模式' : '连接中'}
        </span>
      </header>

      <main className="landing">
        <section className="landing-hero">
          <span className="codicon codicon-sparkle hero-mark" />
          <h1>从一段对话开始</h1>
          <p>{folderName}</p>
          {folder && <code>{folder}</code>}
          <button className="new-session-button" onClick={onNew}>
            <span className="codicon codicon-add" />
            新会话
          </button>
        </section>

        <section className="session-list-section">
          <header>
            <span>当前目录的会话</span>
            <span className="session-count">{sessions.length}</span>
          </header>
          {sessions.length === 0 ? (
            <div className="session-empty">
              <span className="codicon codicon-history" />
              <span>还没有会话。创建一个开始工作。</span>
            </div>
          ) : (
            <div className="session-list">
              {sessions.map((session) => (
                <div className="session-card" key={session.id}>
                  <button className="session-card-main" onClick={() => onOpen(session.id)}>
                    <span className="session-card-title">{session.title || session.id}</span>
                    <span className="session-card-meta">
                      {session.message_count} 条消息 · {formatSessionTime(session.updated_at)}
                    </span>
                  </button>
                  <button
                    className="icon-button session-delete"
                    onClick={() => onDelete(session.id)}
                    title="删除会话"
                  >
                    <span className="codicon codicon-trash" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </section>
      </main>

      <footer className="landing-footer">
        <span className="codicon codicon-folder" />
        <span>{folder ?? '未打开工作区'}</span>
      </footer>
    </div>
  )
}

function formatSessionTime(value: string): string {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  const now = new Date()
  if (date.toDateString() === now.toDateString()) {
    return date.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })
  }
  return date.toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' })
}