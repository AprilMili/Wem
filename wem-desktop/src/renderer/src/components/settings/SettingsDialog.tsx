/**
 * SettingsDialog — 设置对话框：左侧分类导航 + 右侧当前分类面板
 *
 * 分类访问过就留在树上（hidden 切换），不卸载：模型 / MCP / 语音 / 个人空间各自拿着未保存的草稿，
 * 切去看别的分类再回来不该丢。对话框关掉才整体卸载。
 */

import { useState } from 'react'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Settings, Paintbrush, Bot, Mic, Info, Server, FolderOpen, UserRound } from 'lucide-react'
import { showOpenDialog, isElectron } from '@/api/fs'
import { defaultPersonalDir, useFolderStore } from '@/stores/folderStore'
import { useWorkspaceStore } from '@/stores/workspaceStore'
import { useSettingsStore } from '@/stores/settingsStore'
import { useTheme, type ThemeMode } from '@/theme'
import { Switch } from '@/components/ui/switch'
import { Label } from '@/components/ui/label'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { isAbsolutePath } from '@/lib/paths'
import { ModelSettings } from './ModelSettings'
import { McpSettings } from './McpSettings'
import { AudioSettings } from './AudioSettings'
import { SettingsPanelHeader } from './SettingsPanelHeader'

function describe(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

// ─── 分类定义：名字、图标、面板就在这一条里 ──────────────────────

/** 加一个设置分类 = 在这张表里加一行（导航项与面板都从它来） */
const CATEGORIES = [
  { id: 'editor', label: '编辑器', icon: Settings, panel: <EditorPanel /> },
  { id: 'agent', label: 'Agent', icon: Bot, panel: <ModelSettings /> },
  { id: 'mcp', label: 'MCP', icon: Server, panel: <McpSettings /> },
  { id: 'audio', label: '语音', icon: Mic, panel: <AudioSettings /> },
  { id: 'appearance', label: '外观', icon: Paintbrush, panel: <AppearancePanel /> },
  { id: 'space', label: '个人空间', icon: UserRound, panel: <PersonalSpacePanel /> },
  { id: 'about', label: '关于', icon: Info, panel: <AboutPanel /> },
] as const

type Category = (typeof CATEGORIES)[number]['id']

// ─── 分类面板 ───

function EditorPanel() {
  const settings = useSettingsStore((s) => s.settings)
  const updateEditor = useSettingsStore((s) => s.updateEditor)
  const resetEditor = useSettingsStore((s) => s.resetEditor)
  const loadError = useSettingsStore((s) => s.loadError)
  const saveError = useSettingsStore((s) => s.saveError)
  const reload = useSettingsStore((s) => s.loadRemote)
  const { editor } = settings
  const problem = loadError ?? saveError

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-5">
      <SettingsPanelHeader title="编辑器">
        <Button variant="ghost" size="xs" className="text-muted-foreground" onClick={resetEditor}>
          恢复默认设置
        </Button>
      </SettingsPanelHeader>
      <div className="min-h-0 flex-1 space-y-6 overflow-y-auto pr-1 pb-1">
        {problem !== null && (
          <div
            role="alert"
            className="flex items-start gap-2 rounded-md bg-danger/10 px-3 py-2 text-xs text-danger"
          >
            <span className="min-w-0 flex-1 select-text">{problem}</span>
            {loadError !== null && (
              <Button variant="outline" size="xs" className="shrink-0" onClick={() => void reload()}>
                重试读取
              </Button>
            )}
          </div>
        )}
        <SettingSection title="编辑行为">
          <SettingRow label="标题自动编号" description="形如 1.1、1.1.1">
            <Switch
              aria-label="标题自动编号"
              checked={editor.headingNumbering}
              onCheckedChange={(v) => updateEditor('headingNumbering', v)}
            />
          </SettingRow>
          <SettingRow label="代码块自动换行">
            <Switch
              aria-label="代码块自动换行"
              checked={editor.codeBlockWrap}
              onCheckedChange={(v) => updateEditor('codeBlockWrap', v)}
            />
          </SettingRow>
        </SettingSection>
      </div>
    </div>
  )
}

function AppearancePanel() {
  const { mode, setMode } = useTheme()

  const themes: { value: ThemeMode; label: string }[] = [
    { value: 'system', label: '跟随系统' },
    { value: 'light', label: '浅色' },
    { value: 'dark', label: '深色' },
  ]

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-5">
      <SettingsPanelHeader title="外观" />
      <div className="min-h-0 flex-1 space-y-6 overflow-y-auto pr-1 pb-1">
        <SettingSection title="主题">
          <div className="flex gap-2" role="group" aria-label="主题">
            {themes.map((t) => (
              <Button
                key={t.value}
                type="button"
                variant={mode === t.value ? 'secondary' : 'outline'}
                aria-pressed={mode === t.value}
                className="flex-1"
                onClick={() => setMode(t.value)}
              >
                {t.label}
              </Button>
            ))}
          </div>
        </SettingSection>
      </div>
    </div>
  )
}

function AboutPanel() {
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-5">
      <SettingsPanelHeader title="关于" />
      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1 pb-1">
        <div>
          <p className="text-base font-medium text-foreground">Wem</p>
          <p className="text-xs text-muted-foreground">v0.1.0</p>
        </div>
        <p className="max-w-prose text-sm leading-relaxed text-muted-foreground">
          Wem 是本地 agent 工作台：会话、笔记与文件在同一个窗口里，数据都在本机。
        </p>
      </div>
    </div>
  )
}

/**
 * 个人空间的数据路径：对话以它为工作目录，知识库是它下面的 .wem/。
 * 默认 ~/.wem/space；改了之后知识库立刻按新路径重开，打不开的原因就显示在这里。
 */
function PersonalSpacePanel() {
  const personalDir = useFolderStore((s) => s.personalDir)
  const [draft, setDraft] = useState(personalDir)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [saved, setSaved] = useState(false)
  const next = draft.trim()
  const absolute = isAbsolutePath(next)
  const dirty = next !== personalDir
  const canSave = !busy && next !== '' && absolute && dirty

  const edit = (value: string): void => {
    setDraft(value)
    setError(null)
    setSaved(false)
  }

  const save = async (): Promise<void> => {
    if (!canSave) return
    setBusy(true)
    setError(null)
    setSaved(false)
    const previous = useFolderStore.getState().personalDir
    useFolderStore.getState().setPersonalDir(next)
    try {
      await useWorkspaceStore.getState().open(next)
      setSaved(true)
    } catch (cause) {
      // 打不开就退回原来的路径：草稿还留着，改对或 daemon 回来后能再点保存，不把坏的路径写死在设置里
      useFolderStore.getState().setPersonalDir(previous)
      useWorkspaceStore.setState({ error: null })
      setError(describe(cause))
    } finally {
      setBusy(false)
    }
  }

  const browse = (): void => {
    void showOpenDialog('directory')
      .then((picked) => {
        if (picked !== null) edit(picked)
      })
      .catch((cause: unknown) => setError(`打开文件夹对话框失败：${describe(cause)}`))
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-5">
      <SettingsPanelHeader title="个人空间">
        {dirty && next !== '' && absolute && !busy && (
          <span className="text-xs text-muted-foreground">有未保存的修改</span>
        )}
        <Button
          variant="ghost"
          size="xs"
          className="text-muted-foreground"
          onClick={() => edit(defaultPersonalDir())}
        >
          恢复默认
        </Button>
        <Button size="sm" disabled={!canSave} onClick={() => void save()}>
          {busy ? '保存中…' : '保存'}
        </Button>
      </SettingsPanelHeader>
      <div className="min-h-0 flex-1 space-y-6 overflow-y-auto pr-1 pb-1">
        <SettingSection title="数据路径">
        <Label htmlFor="personal-dir" className="text-sm font-normal">
          个人空间文件夹
        </Label>
        <p className="mt-1 text-xs text-muted-foreground">
          个人空间的对话以它为工作目录，知识库是它下面的 .wem/；默认是家目录下的 .wem/space。
        </p>
        <div className="mt-2 flex items-center gap-2">
          <Input
            id="personal-dir"
            value={draft}
            aria-invalid={next !== '' && !absolute}
            placeholder={defaultPersonalDir()}
            onChange={(event) => edit(event.target.value)}
            className="font-mono text-xs"
          />
          {isElectron() && (
            <Button variant="outline" size="sm" className="shrink-0" onClick={browse}>
              <FolderOpen /> 浏览…
            </Button>
          )}
        </div>
        {next !== '' && !absolute && (
          <p className="mt-1 text-xs text-danger">
            要写绝对路径（盘符根如 C:\Users\你\.wem\space，或 /home/你/.wem/space）
          </p>
        )}
        {error !== null && (
          <p role="alert" className="mt-1 text-xs text-danger select-text">
            {error}
          </p>
        )}
        {saved && error === null && (
          <p role="status" className="mt-1 text-xs text-muted-foreground">
            已保存，知识库已按新路径重开
          </p>
        )}
        </SettingSection>
      </div>
    </div>
  )
}

// ─── 通用布局组件 ───

function SettingSection({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div>
      <h3 className="mb-3 text-sm font-medium text-foreground">{title}</h3>
      <div className="space-y-3">{children}</div>
    </div>
  )
}

function SettingRow({
  label,
  description,
  children,
}: {
  label: string
  description?: string
  children: React.ReactNode
}) {
  return (
    <div className="flex items-center justify-between gap-4 py-1">
      <div className="min-w-0">
        <span className="block text-sm text-foreground">{label}</span>
        {description && <p className="mt-1 text-xs text-muted-foreground">{description}</p>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  )
}

// ─── 主对话框 ───

interface SettingsDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
}

/** 设置的内容本体：分类导航 + 当前分类 */
function SettingsBody() {
  const [active, setActive] = useState<Category>('editor')
  const [visited, setVisited] = useState<ReadonlySet<Category>>(() => new Set<Category>(['editor']))

  const show = (id: Category): void => {
    setActive(id)
    setVisited((previous) => (previous.has(id) ? previous : new Set(previous).add(id)))
  }

  return (
    <div className="flex h-full min-h-0">
      {/* 左侧分类导航 */}
      <nav
        aria-label="设置分类"
        className="flex w-44 shrink-0 flex-col gap-0.5 bg-muted/40 p-2"
      >
        {CATEGORIES.map((cat) => {
          const Icon = cat.icon
          const isActive = active === cat.id
          return (
            <Button
              key={cat.id}
              type="button"
              variant="ghost"
              size="sm"
              aria-current={isActive ? 'page' : undefined}
              onClick={() => show(cat.id)}
              className={`w-full justify-start gap-2 px-3 text-sm font-normal ${
                isActive ? 'bg-accent text-foreground' : 'text-muted-foreground'
              }`}
            >
              <Icon className="size-4" />
              {cat.label}
            </Button>
          )
        })}
      </nav>

      {/* 右侧设置内容：访问过的面板留在树上（hidden），切换分类不丢草稿 */}
      <div className="flex min-h-0 flex-1 flex-col p-6">
        {CATEGORIES.map((cat) =>
          visited.has(cat.id) ? (
            <section key={cat.id} hidden={cat.id !== active} className="flex min-h-0 flex-1 flex-col">
              {cat.panel}
            </section>
          ) : null,
        )}
      </div>
    </div>
  )
}

export function SettingsDialog({ open, onOpenChange }: SettingsDialogProps) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex h-130 flex-col gap-0 overflow-hidden p-0 sm:max-w-2xl">
        <DialogTitle className="sr-only">设置</DialogTitle>
        <SettingsBody />
      </DialogContent>
    </Dialog>
  )
}
