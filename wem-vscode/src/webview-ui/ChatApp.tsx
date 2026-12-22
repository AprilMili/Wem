/**
 * ChatApp — 侧栏主界面：会话生命周期（开 / 切 / 新建 / 删除 / 退订）、事件订阅、
 * 模型与思考档位、输入区。消息渲染、启动页、审批卡、提问面板、用量显示、IDE 上下文
 * 整形各在自己的文件。
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ApprovalCard } from './ApprovalCard'
import { ContextPanel } from './ContextPanel'
import { EntryView } from './EntryView'
import { QuestionPanel } from './QuestionPanel'
import { SessionLanding } from './SessionLanding'
import { UsageBadge } from './UsageBadge'
import { renderIdeContext } from './ideContext'
import { readinessLabel } from './readiness'
import {
  type ApprovalDecision,
  abortSession,
  compactSession,
  createSession,
  destroySession,
  cancelAgent,
  subscribeAgent,
  subscribeSession,
  unsubscribeAgent,
  unsubscribeSession,
  listModels,
  listSessions,
  modelMatches,
  resolveApproval,
  sendMessage,
  sendSubAgentMessage,
  updateIdeContext,
  updateSessionModel,
} from './chatApi'
import {
  applyChatEvent,
  emptyChatState,
  historyToEntries,
  resetChatIds,
  usageFromSnapshot,
  type ChatState,
} from './chatState'
import {
  connect,
  currentHostState,
  onHostState,
  onIdeContext,
  onNotification,
  onPrefill,
  type HostState,
} from './bridge'
import type { AgentErrorNotification } from './generated/AgentErrorNotification'
import type { AgentStreamEvent } from './generated/AgentStreamEvent'
import type { RosterEntryView } from './generated/RosterEntryView'
import type { SessionMetadataNotification } from './generated/SessionMetadataNotification'
import type { SessionSummary } from './generated/SessionSummary'
import type { ThinkingLevelConfig } from './generated/ThinkingLevelConfig'
import { rpcNotifications } from './generated/rpcMethods'

type ThinkingValue = 'default' | ThinkingLevelConfig

/**
 * 档位标签，声明顺序就是下拉里的顺序（默认档在最前）。
 * 用 Record 盯住枚举：协议加一档而这里没跟上，编译就红。
 */
const THINKING_LABELS: Record<ThinkingValue, string> = {
  default: '默认',
  off: '关闭',
  low: '低',
  medium: '中',
  high: '高',
}

const THINKING_OPTIONS = (Object.keys(THINKING_LABELS) as ThinkingValue[]).map((value) => ({
  value,
  label: THINKING_LABELS[value],
}))

/** 档位 → RPC 的 thinking 字段（'default' → null = 跟随下层：模型 > 端点 > 全局） */
function thinkingToRpc(value: ThinkingValue): ThinkingLevelConfig | null {
  return value === 'default' ? null : value
}

export function ChatApp(): React.ReactElement {
  const [host, setHost] = useState<HostState>(currentHostState)
  const [chat, setChat] = useState<ChatState>(() => emptyChatState())
  const [sessions, setSessions] = useState<SessionSummary[]>([])
  const [screen, setScreen] = useState<'home' | 'chat'>('home')
  const [models, setModels] = useState<string[]>([])
  const [model, setModel] = useState('')
  const [thinking, setThinking] = useState<ThinkingValue>('default')
  const [input, setInput] = useState('')
  const [ready, setReady] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [followOutput, setFollowOutput] = useState(true)
  const [agents, setAgents] = useState<RosterEntryView[]>([])
  const [selectedAgent, setSelectedAgent] = useState('main')
  const [contextOpen, setContextOpen] = useState(false)

  const chatRef = useRef(chat)
  const selectedAgentRef = useRef('main')
  const messagesRef = useRef<HTMLDivElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const folderRef = useRef<string | null>(null)
  const modelsRef = useRef<string[]>([])
  const bootRef = useRef(false)
  const settingsSyncRef = useRef<Promise<boolean>>(Promise.resolve(true))
  useEffect(() => {
    chatRef.current = chat
  }, [chat])
  useEffect(() => {
    selectedAgentRef.current = selectedAgent
  }, [selectedAgent])
  useEffect(() => {
    modelsRef.current = models
  }, [models])

  useEffect(() => {
    if (!followOutput) return
    const el = messagesRef.current
    if (el) el.scrollTop = el.scrollHeight
  }, [chat.entries, chat.activity, chat.queuedInputs, followOutput])

  useEffect(() => {
    const el = textareaRef.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 150)}px`
  }, [input])

  useEffect(() => {
    if (ready) textareaRef.current?.focus()
  }, [ready, chat.sessionId])

  const refreshSessions = async (folder: string) => {
    const summaries = await listSessions(folder)
    setSessions(summaries)
    return summaries
  }

  /** 离开当前会话视图（切会话、回列表、新建、删除）：退掉它在 daemon 侧的转发——
   *  订阅归连接、不随视图释放。选中成员不是主 agent 时它另有一条事件流，一并退；
   *  下一个还是同一个会话时只退成员那条，会话本身马上重订 */
  const leaveCurrentView = async (nextSessionId?: string): Promise<void> => {
    const sessionId = chatRef.current.sessionId
    if (!sessionId) return
    if (selectedAgentRef.current !== 'main') {
      await unsubscribeAgent(sessionId, selectedAgentRef.current).catch(() => {})
    }
    if (sessionId !== nextSessionId) await unsubscribeSession(sessionId).catch(() => {})
  }

  const openSession = async (sessionId: string) => {
    await leaveCurrentView(sessionId)
    const snapshot = await subscribeSession(sessionId)
    resetChatIds()
    settingsSyncRef.current = Promise.resolve(true)
    if (snapshot.main_agent.config.model) setModel(snapshot.main_agent.config.model)
    setChat({
      ...emptyChatState(sessionId),
      entries: historyToEntries(snapshot.main_agent.history.entries),
      usage: usageFromSnapshot(snapshot.main_agent.usage),
    })
    setAgents([snapshot.roster.main_agent, ...snapshot.roster.sub_agents])
    setSelectedAgent('main')
    setScreen('chat')
  }

  const switchAgent = async (agentId: string) => {
    const sessionId = chatRef.current.sessionId
    if (!sessionId) return
    // 上一个选中成员的事件流不再看：退掉，别让它挂到连接关闭
    if (selectedAgentRef.current !== 'main') {
      await unsubscribeAgent(sessionId, selectedAgentRef.current).catch(() => {})
    }
    const snapshot = await subscribeAgent(sessionId, agentId)
    resetChatIds()
    setChat({
      ...emptyChatState(sessionId),
      entries: historyToEntries(snapshot.history.entries),
      usage: usageFromSnapshot(snapshot.usage),
      pendingApproval: snapshot.pending_approval
        ? {
            approvalId: snapshot.pending_approval.approval_id,
            toolName: snapshot.pending_approval.tool_name,
            message: snapshot.pending_approval.message,
          }
        : null,
      pendingQuestions: snapshot.pending_question?.questions ?? [],
    })
    setSelectedAgent(agentId)
  }

  const boot = async (folder: string) => {
    const modelList = await listModels()
    setModels(modelList.models)
    setModel((current) => current || modelList.defaultModel)
    await refreshSessions(folder)
    setReady(true)
  }

  useEffect(() => {
    return onHostState((state) => {
      setHost(state)
      folderRef.current = state.folder
      if (state.daemon !== 'connected' || !state.folder || bootRef.current) return
      bootRef.current = true
      void boot(state.folder).catch((cause: unknown) => {
        setError(cause instanceof Error ? cause.message : String(cause))
      })
    })
  }, [])

  useEffect(() => {
    void connect().catch((cause: unknown) => {
      setError(cause instanceof Error ? cause.message : String(cause))
    })
  }, [])

  useEffect(() => {
    return onNotification((params, method) => {
      if (method === rpcNotifications.agent_event) {
        const notification = params as AgentStreamEvent
        if (
          notification.session_id !== chatRef.current.sessionId ||
          notification.agent_id !== selectedAgentRef.current
        ) {
          return
        }
        setChat((current) => applyChatEvent(current, notification.event))
        if (
          notification.event.type === 'run_settled' &&
          folderRef.current
        ) {
          void refreshSessions(folderRef.current).catch(() => {})
        }
        return
      }
      if (method === rpcNotifications.session_metadata) {
        const notification = params as SessionMetadataNotification
        if (notification.session_id !== chatRef.current.sessionId) return
        setAgents([notification.roster.main_agent, ...notification.roster.sub_agents])
        return
      }
      if (method === rpcNotifications.agent_error) {
        const notification = params as AgentErrorNotification
        if (notification.session_id !== chatRef.current.sessionId) return
        setChat((current) =>
          applyChatEvent(current, { type: 'error', message: notification.error }),
        )
      }
    })
  }, [])

  useEffect(() => {
    let last = 0
    return onIdeContext((context) => {
      const sessionId = chatRef.current.sessionId
      const text = renderIdeContext(context)
      if (!sessionId || !text) return
      const now = Date.now()
      if (now - last < 800) return
      last = now
      void updateIdeContext(sessionId, text).catch(() => {})
    })
  }, [])

  useEffect(() => {
    return onPrefill((text) => {
      void send(text)
    })
  }, [])

  async function send(text: string): Promise<void> {
    const value = text.trim()
    const sessionId = chatRef.current.sessionId
    if (!sessionId || !value || chatRef.current.streaming) return
    const settingsSynced = await settingsSyncRef.current
    if (!settingsSynced) return
    setFollowOutput(true)
    setInput('')
    setChat((current) => ({ ...current, streaming: true, activity: '思考中' }))
    try {
      if (selectedAgentRef.current === 'main') {
        await sendMessage(sessionId, value)
      } else {
        await sendSubAgentMessage(sessionId, selectedAgentRef.current, value)
      }
    } catch (cause) {
      setChat((current) =>
        applyChatEvent(current, {
          type: 'error',
          message: cause instanceof Error ? cause.message : String(cause),
        }),
      )
    }
  }

  async function newSession(): Promise<void> {
    const folder = folderRef.current
    if (!folder) return
    await leaveCurrentView()
    const sessionId = await createSession({
      folder,
      model: model || modelsRef.current[0],
      thinking: thinkingToRpc(thinking),
    })
    const snapshot = await subscribeSession(sessionId)
    settingsSyncRef.current = Promise.resolve(true)
    resetChatIds()
    setChat(emptyChatState(sessionId))
    setAgents([snapshot.roster.main_agent, ...snapshot.roster.sub_agents])
    setSelectedAgent('main')
    await refreshSessions(folder)
    setScreen('chat')
  }

  async function removeSession(id: string): Promise<void> {
    if (chatRef.current.sessionId === id) await leaveCurrentView()
    await destroySession(id)
    const folder = folderRef.current
    if (folder) {
      const summaries = await refreshSessions(folder)
      if (chatRef.current.sessionId === id) {
        if (summaries[0]) await openSession(summaries[0].id)
        else {
          setChat(emptyChatState())
          setScreen('home')
        }
      }
    }
  }

  async function changeSession(id: string): Promise<void> {
    await openSession(id)
  }

  async function goHome(): Promise<void> {
    await leaveCurrentView()
    setScreen('home')
    if (folderRef.current) await refreshSessions(folderRef.current)
  }

  async function stopCurrent(): Promise<void> {
    const sessionId = chatRef.current.sessionId
    if (!sessionId) return
    if (selectedAgentRef.current === 'main') {
      await abortSession(sessionId).catch(() => {})
    } else {
      await cancelAgent(sessionId, selectedAgentRef.current).catch(() => {})
    }
  }

  async function changeModel(next: string): Promise<void> {
    const previous = model
    setModel(next)
    const sessionId = chatRef.current.sessionId
    if (!sessionId) return
    const synced = await syncSessionSettings({ sessionId, model: next })
    if (!synced) setModel(previous)
  }

  async function changeThinking(next: ThinkingValue): Promise<void> {
    const previous = thinking
    setThinking(next)
    const sessionId = chatRef.current.sessionId
    if (!sessionId) return
    const synced = await syncSessionSettings({
      sessionId,
      thinking: thinkingToRpc(next),
    })
    if (!synced) setThinking(previous)
  }

  function syncSessionSettings(input: {
    sessionId: string
    model?: string
    thinking?: ThinkingLevelConfig | null
  }): Promise<boolean> {
    const operation = updateSessionModel(input)
      .then(() => true)
      .catch((cause: unknown) => {
        const message = cause instanceof Error ? cause.message : String(cause)
        setChat((current) =>
          applyChatEvent(current, {
            type: 'error',
            message: `模型设置失败：${message}`,
          }),
        )
        return false
      })
    settingsSyncRef.current = operation
    return operation
  }

  async function decideApproval(
    approvalId: string,
    decision: ApprovalDecision,
  ): Promise<void> {
    const sessionId = chatRef.current.sessionId
    if (!sessionId) return
    try {
      await resolveApproval(sessionId, approvalId, decision)
      setChat((current) =>
        current.pendingApproval?.approvalId === approvalId
          ? { ...current, pendingApproval: null }
          : current,
      )
    } catch (cause) {
      setChat((current) =>
        applyChatEvent(current, {
          type: 'error',
          message: `审批提交失败：${cause instanceof Error ? cause.message : String(cause)}`,
        }),
      )
    }
  }

  const currentSession = chat.sessionId
  const pendingApproval = chat.pendingApproval
  const closeContext = useCallback(() => setContextOpen(false), [])
  const currentSessionTitle = useMemo(
    () => sessions.find((item) => item.id === currentSession)?.title ?? '新会话',
    [currentSession, sessions],
  )
  // 当前模型在会话配置里是裸名、清单条目是选择串：下拉值与标题按模型部分对到条目
  const currentModelEntry = models.find((entry) => modelMatches(entry, model)) ?? ''
  const selectedAgentView = agents.find((agent) => agent.id === selectedAgent)
  const readiness = selectedAgentView?.readiness ?? []

  if (error) return <div className="state-page error">初始化失败：{error}</div>
  if (!ready) {
    if (host.daemon !== 'connected') {
      return <div className="state-page">正在连接 Wem daemon…</div>
    }
    if (!host.folder) return <div className="state-page">请先打开一个工作区</div>
    return <div className="state-page">正在准备会话…</div>
  }

  if (screen === 'home') {
    return (
      <SessionLanding
        folder={host.folder}
        daemon={host.daemon}
        sessions={sessions}
        onNew={() => void newSession()}
        onOpen={(id) => void changeSession(id)}
        onDelete={(id) => void removeSession(id)}
      />
    )
  }

  return (
    <div className="app">
      <header className="toolbar">
        <button className="icon-button" onClick={() => void goHome()} title="返回会话列表">
          <span className="codicon codicon-arrow-left" />
        </button>
        <div className="chat-heading">
          <span className="chat-title">{currentSessionTitle}</span>
          <span className="brand-meta">{currentModelEntry || model || '默认模型'}</span>
        </div>
        <select
          className="agent-switcher"
          value={selectedAgent}
          onChange={(event) => void switchAgent(event.target.value)}
          title="切换主/子 Agent"
        >
          {agents.map((agent) => (
            <option key={agent.id} value={agent.id}>
              {agent.id === 'main'
                ? '主 Agent'
                : agent.name || agent.summary || agent.id.slice(0, 8)}
              {agent.readiness.length > 0 ? ' ⚠' : ''}
            </option>
          ))}
        </select>
        <button className="icon-button" onClick={() => void newSession()} title="新建会话">
          <span className="codicon codicon-add" />
        </button>
        <button
          className="icon-button"
          disabled={!currentSession || chat.streaming}
          onClick={() => currentSession && void compactSession(currentSession)}
          title="压缩上下文"
        >
          <span className="codicon codicon-collapse-all" />
        </button>
        <button
          className="icon-button"
          disabled={!currentSession}
          onClick={() => setContextOpen(true)}
          title="上下文：查看 token 构成与条目"
        >
          <span className="codicon codicon-pie-chart" />
        </button>
      </header>

      <main
        className="messages"
        ref={messagesRef}
        onScroll={(event) => {
          const el = event.currentTarget
          const distance = el.scrollHeight - el.scrollTop - el.clientHeight
          setFollowOutput(distance < 48)
        }}
      >
        {chat.entries.length === 0 && !chat.streaming && (
          <div className="empty">
            <span className="codicon codicon-sparkle empty-icon" />
            <strong>让 Wem 接手一段工作</strong>
            <span>描述任务、粘贴代码，或右键发送当前选区。</span>
            <div className="quick-actions">
              <button onClick={() => setInput('解释当前选中的代码')}>
                <span className="codicon codicon-code" /> 解释选区
              </button>
              <button onClick={() => setInput('检查当前文件夹的未提交改动，列出风险')}>
                <span className="codicon codicon-diff" /> 检查改动
              </button>
            </div>
          </div>
        )}
        <div className="timeline">
          {chat.entries.map((entry) => (
            <EntryView key={entry.id} entry={entry} />
          ))}
        </div>
        {chat.streaming && (
          <div className="activity">
            <span className="spinner" />
            {chat.activity ?? '处理中'}
          </div>
        )}
        {!followOutput && (
          <button
            className="scroll-bottom"
            onClick={() => {
              setFollowOutput(true)
              const el = messagesRef.current
              if (el) el.scrollTop = el.scrollHeight
            }}
          >
            <span className="codicon codicon-arrow-down" /> 最新
          </button>
        )}
      </main>

      {pendingApproval && (
        <ApprovalCard
          approval={pendingApproval}
          onDecide={(decision) => void decideApproval(pendingApproval.approvalId, decision)}
        />
      )}

      {chat.pendingQuestions.length > 0 && currentSession && (
        <QuestionPanel
          sessionId={currentSession}
          questions={chat.pendingQuestions}
          onResolved={() =>
            setChat((current) => ({ ...current, pendingQuestions: [] }))
          }
        />
      )}

      {/* 装配自检：跑不起来或第一次用到那一块才会碰壁的原因，挂在输入区上方 */}
      {readiness.length > 0 && (
        <div className="readiness" role="status">
          <strong className="readiness-head">
            <span aria-hidden>⚠</span> 装配自检有发现
          </strong>
          {readiness.map((finding, index) => (
            <span
              key={index}
              className={finding.level === 'error' ? 'readiness-error' : undefined}
            >
              {readinessLabel(finding.level)} {finding.message}
            </span>
          ))}
        </div>
      )}

      <footer className="composer">
        {host.daemon !== 'connected' && (
          <div className="composer-alert">daemon 已断开，正在重连…</div>
        )}
        {chat.queuedInputs.map((item) => (
          <div key={item.id} className="queued-input">
            <span className="codicon codicon-clock" />
            {item.text}
          </div>
        ))}
        {chat.notice && <div className="composer-note">{chat.notice}</div>}
        <div className="composer-card">
        <textarea
          ref={textareaRef}
          rows={1}
          value={input}
          placeholder={chat.streaming ? '追加指令，稍后继续执行…' : '给 Wem 下指令…'}
          onChange={(event) => setInput(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.shiftKey) {
              event.preventDefault()
              void send(input)
            }
            if (event.key === 'Escape' && chat.streaming && currentSession) {
              event.preventDefault()
              void stopCurrent()
            }
          }}
        />
        <div className="composer-bar">
          <div className="composer-settings">
            <select
              value={currentModelEntry || model}
              onChange={(event) => void changeModel(event.target.value)}
            >
              {models.length === 0 && <option value="">默认模型</option>}
              {model !== '' && currentModelEntry === '' && <option value={model}>{model}</option>}
              {models.map((item) => (
                <option key={item} value={item}>
                  {item}
                </option>
              ))}
            </select>
            <select
              value={thinking}
              onChange={(event) => void changeThinking(event.target.value as ThinkingValue)}
            >
              {THINKING_OPTIONS.map((item) => (
                <option key={item.value} value={item.value}>
                  {item.label}
                </option>
              ))}
            </select>
          </div>
          <div className="composer-actions">
            <UsageBadge usage={chat.usage} />
            {chat.streaming ? (
              <button
                className="icon-button danger"
                onClick={() =>
                  currentSession && void stopCurrent()
                }
                title="停止（Esc）"
              >
                <span className="codicon codicon-debug-stop" />
              </button>
            ) : (
              <button
                className="icon-button primary"
                disabled={!input.trim()}
                onClick={() => void send(input)}
                title="发送（Enter）"
              >
                <span className="codicon codicon-send" />
              </button>
            )}
          </div>
        </div>
        </div>
        <div className="composer-hint">Enter 发送 · Shift+Enter 换行 · Esc 停止</div>
      </footer>

      {contextOpen && currentSession && (
        <ContextPanel
          sessionId={currentSession}
          agentId={selectedAgent}
          streaming={chat.streaming}
          onClose={closeContext}
        />
      )}
    </div>
  )
}
