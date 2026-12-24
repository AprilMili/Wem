/**
 * McpSettings — MCP server 配置（增删改 + 保存）
 *
 * 保存是合并语义：只写 agent.mcp_servers 这一节，wem.json 其余内容
 * （providers、hooks、手写注释）不动。保存即热重载——daemon 按新配置对齐
 * 连接（新加的连上、删掉的断开、配置变了的重连），用户不用重启。
 *
 * 表单按形态切换字段：stdio 是 command / args / env，HTTP 是 url / headers。
 * env 与 headers 的值可以写 ${VAR} 取环境变量：只在建连接时展开，配置里保持
 * 占位符原文，明文 token 不必落盘。读回来的值是打码值（*** 尾四位）：
 * 原样存回去 = 没改动，daemon 按 server 名 + 键名还原旧真值。
 *
 * 「最近失败」来自 agent.mcp.status：daemon 每次对齐后留下每个 server 最近
 * 一次没连上的原因，这里按名字对上号显示。
 */

import { useCallback, useEffect, useId, useState } from 'react'
import { Plus, Trash2, Save, Loader2 } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { IconButton } from '@/components/ui/icon-button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import type { McpServerConfig } from '@/api/generated/McpServerConfig'
import { readMcpServers, readMcpStatus, writeMcpServers } from '@/api/agent'
import { validateMcpRows } from './mcpRules'
import { SettingsPanelHeader } from './SettingsPanelHeader'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** 一种形态的字段：url 有值走 HTTP，否则 stdio（与后端配置语义一致） */
type ServerKind = 'stdio' | 'http'

const KIND_OPTIONS: Array<{ value: ServerKind; label: string }> = [
  { value: 'stdio', label: 'stdio（本地命令）' },
  { value: 'http', label: 'HTTP（远程端点，可带鉴权头）' },
]
const KIND_ITEMS = KIND_OPTIONS.map((option) => ({ value: option.value, label: option.label }))

/** 表单里的一行。键值对留成有序行，不在编辑途中压成对象——两个空键会互相覆盖 */
interface ServerRow {
  name: string
  kind: ServerKind
  command: string
  args: string[]
  env: Array<[string, string]>
  url: string
  headers: Array<[string, string]>
}

const EMPTY_ROW: ServerRow = {
  name: '',
  kind: 'stdio',
  command: '',
  args: [],
  env: [],
  url: '',
  headers: [],
}

function recordOf(rows: Array<[string, string]>): Record<string, string> {
  return Object.fromEntries(
    rows.filter(([key]) => key.trim() !== '').map(([key, value]) => [key.trim(), value]),
  )
}

/** 配置里的键值对象 → 有序编辑行 */
function pairs(record: Record<string, string | undefined> | null | undefined): Array<[string, string]> {
  return Object.entries(record ?? {}).map(([key, value]): [string, string] => [key, value ?? ''])
}

function toRow(config: McpServerConfig): ServerRow {
  return {
    name: config.name,
    kind: config.url ? 'http' : 'stdio',
    command: config.command,
    args: config.args,
    env: pairs(config.env),
    url: config.url ?? '',
    headers: pairs(config.headers),
  }
}

/** 只留这一种形态的字段：另一种形态的残留内容不写进文件，免得读者猜哪份生效 */
function toConfig(row: ServerRow): McpServerConfig {
  const name = row.name.trim()
  if (row.kind === 'http') {
    return { name, command: '', args: [], env: {}, url: row.url.trim(), headers: recordOf(row.headers) }
  }
  return {
    name,
    command: row.command.trim(),
    args: row.args.map((arg) => arg.trim()).filter((arg) => arg !== ''),
    env: recordOf(row.env),
    url: null,
    headers: {},
  }
}

interface Feedback { ok: boolean; text: string }

export function McpSettings() {
  const [rows, setRows] = useState<ServerRow[]>([])
  const [baseline, setBaseline] = useState<string | null>(null)
  const [failures, setFailures] = useState<Record<string, string>>({})
  const [loading, setLoading] = useState(true)
  const [saving, setSaving] = useState(false)
  const [message, setMessage] = useState<Feedback | null>(null)

  const load = useCallback(async (silent = false): Promise<void> => {
    if (!silent) setLoading(true)
    try {
      const [servers, status] = await Promise.all([readMcpServers(), readMcpStatus()])
      const next = servers.map(toRow)
      setRows(next)
      setBaseline(JSON.stringify(next))
      setFailures(status)
    } catch (e) {
      setMessage({ ok: false, text: `读取失败：${describe(e)}` })
    } finally {
      if (!silent) setLoading(false)
    }
  }, [])

  useEffect(() => { void load() }, [load])

  const editRows = (updater: (previous: ServerRow[]) => ServerRow[]): void => {
    setRows(updater)
    setMessage(null)
  }

  const patchRow = (idx: number, patch: Partial<ServerRow>): void => {
    editRows((all) => all.map((row, i) => (i === idx ? { ...row, ...patch } : row)))
  }

  const addRow = (): void => editRows((all) => [...all, EMPTY_ROW])

  const removeRow = (idx: number): void => editRows((all) => all.filter((_, i) => i !== idx))

  const handleSave = async (): Promise<void> => {
    const invalid = validateMcpRows(rows)
    if (invalid !== null) {
      setMessage({ ok: false, text: invalid })
      return
    }
    setSaving(true)
    setMessage(null)
    try {
      await writeMcpServers(rows.map(toConfig))
      setMessage({
        ok: true,
        text: '已生效——热重载按新配置对齐了连接，不用重启（连不上的原因见各条下方）',
      })
      await load(true)
    } catch (e) {
      setMessage({ ok: false, text: `保存失败：${describe(e)}` })
    } finally {
      setSaving(false)
    }
  }

  const dirty = baseline !== null && JSON.stringify(rows) !== baseline

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <SettingsPanelHeader title="MCP">
        {!loading && (
          <>
            <Button type="button" variant="ghost" size="xs" className="text-muted-foreground" onClick={addRow}>
              <Plus /> 添加 MCP server
            </Button>
            {dirty && !saving && <span className="text-xs text-muted-foreground">有未保存的修改</span>}
            <Button onClick={() => void handleSave()} disabled={saving} size="sm" className="gap-2">
              {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Save className="h-3.5 w-3.5" />}
              保存
            </Button>
          </>
        )}
      </SettingsPanelHeader>
      <div className="flex min-h-4 shrink-0 items-center gap-3 text-xs">
        {message !== null && (
          <p
            role={message.ok ? 'status' : 'alert'}
            className={`min-w-0 select-text ${message.ok ? 'text-muted-foreground' : 'text-danger'}`}
          >
            {message.text}
          </p>
        )}
      </div>
      {loading ? (
        <div className="flex flex-1 items-center justify-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="h-4 w-4 animate-spin" /> 读取配置中…
        </div>
      ) : (
        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto pr-1 pb-1">
          {rows.map((row, idx) => (
            <ServerCard
              key={idx}
              row={row}
              failure={failures[row.name.trim()]}
              onChange={(patch) => patchRow(idx, patch)}
              onRemove={() => removeRow(idx)}
            />
          ))}
        </div>
      )}
    </div>
  )
}

// ─── server 卡片 ───────────────────────────────────────────────

function ServerCard({
  row, failure, onChange, onRemove,
}: {
  row: ServerRow
  /** 最近一次连不上的原因（daemon 对齐后留下）；None = 没失败过 */
  failure?: string
  onChange: (patch: Partial<ServerRow>) => void
  onRemove: () => void
}) {
  const uid = useId()
  const shape = row.kind === 'http'
    ? row.url || 'HTTP 地址未填'
    : row.command || 'stdio 命令未填'

  return (
    <div className="space-y-3 rounded-md bg-muted/30 p-3">
      {/* 一眼看清这是哪个 server、什么形态、上次为什么没连上 */}
      <div className="flex items-baseline justify-between gap-2">
        <p className="min-w-0 truncate text-xs">
          <span className="font-medium text-foreground">{row.name.trim() || '（未命名）'}</span>
          <span className="text-muted-foreground"> · {row.kind === 'http' ? 'HTTP' : 'stdio'} · {shape}</span>
        </p>
        <IconButton aria-label="删除此 server" title="删除此 server" onClick={onRemove} className="shrink-0 hover:text-danger">
          <Trash2 aria-hidden="true" />
        </IconButton>
      </div>
      {failure !== undefined && failure !== '' && (
        <p className="text-xs text-danger select-text">最近失败：{failure}</p>
      )}

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <Label htmlFor={`${uid}-name`} className="text-xs">名字</Label>
          <Input
            id={`${uid}-name`}
            value={row.name}
            placeholder="github"
            onChange={(e) => onChange({ name: e.target.value })}
            className="font-mono text-xs"
          />
          <p className="text-xs text-muted-foreground">
            工具名按 mcp__{'<名字>'}__{'<工具>'} 拼，不能为空、不能重名、不能含 __ 或 :
          </p>
        </div>
        <div className="space-y-1">
          <Label htmlFor={`${uid}-kind`} className="text-xs">形态</Label>
          <Select
            items={KIND_ITEMS}
            value={row.kind}
            onValueChange={(value) => onChange({ kind: (value ?? 'stdio') as ServerKind })}
          >
            <SelectTrigger id={`${uid}-kind`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {KIND_OPTIONS.map((option) => (
                <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>

      {row.kind === 'stdio' ? (
        <>
          <div className="space-y-1">
            <Label htmlFor={`${uid}-command`} className="text-xs">命令</Label>
            <Input
              id={`${uid}-command`}
              value={row.command}
              placeholder="npx"
              onChange={(e) => onChange({ command: e.target.value })}
              className="font-mono text-xs"
            />
          </div>

          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <Label className="text-xs">参数</Label>
              <IconButton
                aria-label="添加参数"
                title="添加参数"
                onClick={() => onChange({ args: [...row.args, ''] })}
              >
                <Plus aria-hidden="true" />
              </IconButton>
            </div>
            {row.args.map((arg, i) => (
              <div key={i} className="flex items-center gap-2">
                <Input
                  value={arg}
                  aria-label="参数"
                  placeholder="-y @modelcontextprotocol/server-github"
                  onChange={(e) =>
                    onChange({ args: row.args.map((a, j) => (j === i ? e.target.value : a)) })
                  }
                  className="font-mono text-xs"
                />
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  onClick={() => onChange({ args: row.args.filter((_, j) => j !== i) })}
                  title="删除参数"
                  aria-label="删除参数"
                  className="shrink-0 text-muted-foreground hover:text-danger"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
          </div>

          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <Label className="text-xs">环境变量</Label>
              <IconButton
                aria-label="添加环境变量"
                title="添加环境变量"
                onClick={() => onChange({ env: [...row.env, ['', '']] })}
              >
                <Plus aria-hidden="true" />
              </IconButton>
            </div>
            <KeyValueRows
              rows={row.env}
              onChange={(env) => onChange({ env })}
              keyPlaceholder="GITHUB_TOKEN"
              valuePlaceholder="${GITHUB_TOKEN}"
            />
            <p className="text-xs text-muted-foreground">
              值可写 ${'{VAR}'} 取环境变量，建连接时才展开；*** 开头 = 已保存（未修改）
            </p>
          </div>
        </>
      ) : (
        <>
          <div className="space-y-1">
            <Label htmlFor={`${uid}-url`} className="text-xs">地址（url）</Label>
            <Input
              id={`${uid}-url`}
              value={row.url}
              placeholder="https://mcp.example.com/mcp"
              onChange={(e) => onChange({ url: e.target.value })}
              className="font-mono text-xs"
            />
            <p className="text-xs text-muted-foreground">只支持 http:// 与 https://</p>
          </div>

          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <Label className="text-xs">请求头</Label>
              <IconButton
                aria-label="添加请求头"
                title="添加请求头"
                onClick={() => onChange({ headers: [...row.headers, ['', '']] })}
              >
                <Plus aria-hidden="true" />
              </IconButton>
            </div>
            <KeyValueRows
              rows={row.headers}
              onChange={(headers) => onChange({ headers })}
              keyPlaceholder="Authorization"
              valuePlaceholder="Bearer ${MCP_TOKEN}"
            />
            <p className="text-xs text-muted-foreground">
              鉴权头写在这里；值可写 ${'{VAR}'} 取环境变量，明文 token 不必落盘；*** 开头 = 已保存（未修改）
            </p>
          </div>
        </>
      )}
    </div>
  )
}

// ─── 键值行（环境变量 / 请求头共用）────────────────────────────

function KeyValueRows({
  rows, onChange, keyPlaceholder, valuePlaceholder,
}: {
  rows: Array<[string, string]>
  onChange: (rows: Array<[string, string]>) => void
  keyPlaceholder: string
  valuePlaceholder: string
}) {
  return (
    <div className="space-y-2">
      {rows.map(([key, value], i) => (
        <div key={i} className="flex items-center gap-2">
          <Input
            value={key}
            aria-label="键"
            placeholder={keyPlaceholder}
            onChange={(e) =>
              onChange(rows.map((row, j) => (j === i ? [e.target.value, row[1]] : row)))
            }
            className="w-2/5 font-mono text-xs"
          />
          <Input
            value={value}
            aria-label="值"
            placeholder={valuePlaceholder}
            onChange={(e) =>
              onChange(rows.map((row, j) => (j === i ? [row[0], e.target.value] : row)))
            }
            className="flex-1 font-mono text-xs"
          />
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            onClick={() => onChange(rows.filter((_, j) => j !== i))}
            title="删除这一行"
            aria-label="删除这一行"
            className="shrink-0 text-muted-foreground hover:text-danger"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </Button>
        </div>
      ))}
    </div>
  )
}
