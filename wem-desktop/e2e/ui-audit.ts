/**
 * ui-audit — 界面审计基线：走六个屏，每屏截图加读数，按严重度列出问题。
 *
 * 用法：node e2e/ui-audit.ts
 *   环境变量 WEM_DAEMON_BIN 指向要审的 daemon（不给就用 wem-rs/target/debug/wem.exe）。
 *   产物：e2e/shots/ui-audit-*.png（每张截图一张）与 e2e/shots/ui-audit-report.txt（报告全文，
 *   同样的内容也打到 stdout）。
 *
 * 只读：不改任何界面代码，也不动真实数据——文档、会话、文件全在 harness 的沙箱里。
 * 一屏量这几样（读数只报事实，越线的才进问题榜）：
 *   对比度     可见文本节点的前景/背景对比度，含透明度合成；正文线 4.5:1、大字线 3:1
 *   溢出裁切   scrollWidth > clientWidth 的元素（分被裁、可滚、溢出可见三种）与省略号截断的文本
 *   焦点       Tab 走查：每一站有没有看得见的焦点环（outline 或 box-shadow）；标签条与命令面板输入框
 *              另走一组严格判据（影子带非零长度且不透明，环画在 focus-within 容器上也算，ring-0 的透明影子不算）
 *   弹层焦点   打开时焦点在不在弹层内、Tab 会不会漏出去、Esc 关掉后是不是还原到打开它的那个控件
 *   对齐       并排栏的 top 差（齐不齐）、列表项左右 padding（两侧一样不一样）
 *   颜色与按钮 一屏几种文字颜色、几个主操作按钮
 *
 * 判违规照文档里的不变量：正文对比度 ≥4.5:1、大字（≥24px，或 ≥19px 且 700 粗）≥3:1、
 * 一屏最多三种文字颜色、一屏一个主操作。并排栏用 top 差量，但同排里本来就高低不齐的
 * （图标与文字按中线对齐）只记读数不判违规。禁用控件的对比度单列，不算违规——WCAG 对
 * 非活动控件豁免。内嵌编辑器（Monaco、CodeMirror）自己定主题，不在这份审计的范围里，扫的时候
 * 跳过它们的子树。弹层打开时只审弹层自己的子树：底下的界面被遮罩压暗，混进来是假的不达标。
 *
 * 对话屏的数据是假的：沙箱里没有模型，工具卡、审批卡、系统提示由 e2e 的 WS 探针把
 * agent.event 通知直接投进页面（与 daemon 推的形状一模一样，见 injectChat）。
 */
import { mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { WAIT_MS, reloadPage } from './editor.ts'
import { withWem, type Wem } from './harness.ts'
import { contrastRatio, luminance, oklchToRgba, over, parseColor } from '../src/shared/color.ts'

const E2E_DIR = path.dirname(fileURLToPath(import.meta.url))
const SHOTS_DIR = path.join(E2E_DIR, 'shots')
const REPORT_FILE = path.join(SHOTS_DIR, 'ui-audit-report.txt')

// ─── 门槛（文档里的不变量；改这里就是改判据，报告抬头会原样印出来） ─────────

/** 判据：这几个数是文档「不变量」那一节的，改动先改文档 */
const THRESHOLDS = {
  /** 正文对比度下限（WCAG AA 正文）。低于它读起来吃力，尤其 12–13px 的小字 */
  contrastBody: 4.5,
  /** 大字下限：大字笔画粗，3:1 也够看清，按 3:1 判免得把标题误判成不达标 */
  contrastLarge: 3,
  /** 多大算「大字」：24px，或 19px 以上且加粗（WCAG 大字定义） */
  largePx: 24,
  largeBoldPx: 19,
  boldWeight: 700,
}

/** 一屏一个主操作：两个实心主色按钮抢同一件事的分量 */
const MAX_PRIMARY_BUTTONS = 1
/** 一屏中性文字档上限（foreground / muted / subtle 三层）；状态色当文字另算 */
const MAX_NEUTRAL_TIERS = 3
/** 一屏状态色（success / warning / info / danger）当文字的上限 */
const MAX_STATE_TONES = 2
/** 并排栏中线已对齐时，顶差到这个像素以内只记 note（行高不同就会顶差，中线才是「对没对齐」） */
const ALIGN_TOP_NOTE_PX = 4
/** 并排栏顶部差超过这么多像素算没对齐（1px 留给边框与取整） */
const ALIGN_TOLERANCE_PX = 1
/** 一屏不同的左边缘（对齐线）上限：再多就不是栅格，是随手摆（Refactoring UI：4–5 条） */
const MAX_LEFT_EDGES = 5
/** 一屏字号种类上限：再多就看不出哪一档是标题哪一档是正文 */
const MAX_FONT_SIZE_KINDS = 6
/** 字重下限：比 400 更细的字在实机屏上糊成一片，且中文没有细体（Refactoring UI：不用 <400） */
const MIN_FONT_WEIGHT = 400
/** 列表行高允许的范围：紧凑 28–32、舒展 36–44，取两档合起来的并集 */
const ROW_HEIGHT_MIN_PX = 28
const ROW_HEIGHT_MAX_PX = 44
/** 竖向滚动容器里，横向多出一条滚动条的宽度（Windows 11 实测约 12–17px）算噪声，不当溢出 */
const SCROLLBAR_ALLOWANCE_PX = 17
/** 页面重载的等待上限：机器上可能同时有别的 e2e 在跑，vite 优化依赖时首屏要十几秒 */
const NAVIGATION_TIMEOUT_MS = 120_000

// ─── 形状 ──────────────────────────────────────────────────────────────

type Severity = '高' | '中' | '低'
const SEVERITY_RANK: Record<Severity, number> = { 高: 0, 中: 1, 低: 2 }

interface Rgba {
  r: number
  g: number
  b: number
  a: number
}

/** 页面里注入的颜色工具（src/shared/color.ts 的源码，与主题校验、主进程首屏底色同一套） */
interface ColorKit {
  parseColor(css: string): Rgba | null
  contrastRatio(one: Rgba, other: Rgba): number
  over(top: Rgba, base: Rgba): Rgba
}

const COLOR_SOURCE = [parseColor, oklchToRgba, luminance, contrastRatio, over].map((fn) => fn.toString()).join('\n')

/** 装进页面：每次导航前执行，collectReadings 从 window.__wemColor 取换算 */
function installColorKit(source: string): void {
  const factory = new Function(`${source}\nreturn { parseColor, contrastRatio, over }`) as () => ColorKit
  ;(window as unknown as { __wemColor: ColorKit }).__wemColor = factory()
}

/** 一处的读数方式：rows 是并排的那一行的子项，lists 是列表项本身 */
interface AlignProbe {
  label: string
  selector: string
  /** 量项自身而不是它的孩子（标签栏这种没有包裹层的） */
  self?: boolean
}

interface CollectOptions {
  /** 只审这棵子树（弹层打开时用）；null = 整页 */
  root: string | null
  rows: AlignProbe[]
  lists: AlignProbe[]
  thresholds: typeof THRESHOLDS
}

interface LowContrast {
  selector: string
  text: string
  ratio: number
  required: number
  fontSize: number
  weight: number
  color: string
  background: string
  /** 前景色乘上这一支的透明度之后实际画上去的 alpha：为 0 就是「透明到看不见」 */
  alpha: number
}

interface OverflowRow {
  selector: string
  tag: string
  scrollWidth: number
  clientWidth: number
  overflowX: string
  text: string
  /** 它自己是一个正被用的竖向滚动容器：横向那点差多半是滚动条占的，不当溢出报 */
  scrollsVertically: boolean
}

/** 一条对齐线：文本起点的 x（px，四舍五入）与落在这条线上的文本节点数 */
interface LeftEdge {
  x: number
  count: number
}

interface ListRowHeight {
  selector: string
  items: number
  min: number
  median: number
  max: number
}

/** 按选择器汇总的硬线：每条边框几道边（取该选择器下最多的那个），出现过几次 */
interface BorderRow {
  selector: string
  edges: number
  count: number
}

interface TruncatedRow {
  selector: string
  text: string
  title: string
}

interface RowAlign {
  label: string
  selector: string
  items: number
  topSpread: number
  centerSpread: number
  heightSpread: number
}

interface ListAlign {
  label: string
  selector: string
  items: number
  paddingLeft: number[]
  paddingRight: number[]
}

interface CollectedReadings {
  textNodes: number
  /** 中性文字档（foreground / muted-foreground / subtle-foreground）：一屏最多三档 */
  neutralTiers: Array<{ name: string; count: number }>
  /** 状态色当文字（success / warning / info / danger / destructive）：一屏最多两种 */
  stateTones: Array<{ name: string; count: number }>
  /** 实底按钮上的反色字（on-action 角色）：不算中性档 */
  onActionTexts: number
  /** 既不是中性档也不是状态色的文字颜色：没走 token，或者漏登记的角色 */
  unclassifiedColors: Array<{ color: string; count: number }>
  contrastLowest: LowContrast[]
  contrastFailures: LowContrast[]
  contrastExemptDisabled: LowContrast[]
  weights: Array<{ weight: number; count: number }>
  fontSizes: Array<{ size: number; count: number }>
  buttons: number
  primaryButtons: Array<{ selector: string; text: string }>
  /** 实心主色但没文字标签的小按钮（发送箭头、关闭这类）：不数进「一屏一个主操作」 */
  primaryIconButtons: number
  overflows: OverflowRow[]
  truncated: TruncatedRow[]
  /** 可见硬线：按边计（四边框算四条），外加只画上下边的分隔线 */
  borderEdges: number
  borderElements: number
  dividerCount: number
  bordered: BorderRow[]
  dividers: BorderRow[]
  /** 块级行的左边缘（对齐线）：只取 p/h1–h6/li/section 这些容器里的行，控件内部文本不算 */
  leftEdges: LeftEdge[]
  /** 全量文本起点的左边缘簇：信息行，不作判据 */
  leftEdgesAll: LeftEdge[]
  /** 任意值（`p-[13px]` 这种 Tailwind 的方括号写法）：命中的元素数与去重后的 class 清单 */
  arbitraryElements: number
  arbitraryValues: string[]
  /** 列表（ul / ol / [role=list] / [role=tree]）的直接子元素行高 */
  /** 列表（ul / ol / [role=list] / [role=tree]）里叶子行的行高：镶着嵌套树的行不算 */
  listRowHeights: ListRowHeight[]
  /** 非 token 的颜色：裸调色板工具类、class 或 inline style 里的字面量色值 */
  tokenlessElements: number
  tokenlessColors: string[]
  rows: RowAlign[]
  lists: ListAlign[]
}

interface FocusState {
  tag: string
  title: string
  text: string
  selector: string
  outline: string
  boxShadow: string
  /** 宽判据：有 box-shadow（不是 none）或 outline 带宽度；Tab 走查与问题榜用这条 */
  visible: boolean
  /** 严判据：自己或往上两级的 box-shadow 至少一层带非零长度、颜色不透明（容器上的 focus-within 环也算）；ring-0 的零长透明层不算 */
  ring: boolean
  /** 焦点环画在谁身上：self / parent / grandparent，没画出来是空串 */
  ringHost: string
}

interface FocusProbe {
  active: FocusState
  insideContainer: boolean | null
}

interface FocusStop extends FocusState {
  step: number
}

interface ShotResult {
  label: string
  /** 相对 wem-desktop 的路径，报告里直接照抄 */
  file: string
  readings: CollectedReadings
  /** 同一屏在深色主题下的读数：在 <html> 上挂 .dark 再量一遍，量完摘掉 */
  readingsDark: CollectedReadings
  focus: FocusStop[]
  /** 屏特有的读数（焦点落点、弹层条目数这些） */
  notes: string[]
  /** Esc 关掉弹层之后，焦点有没有回到打开它的那个按钮（没回去算违规） */
  focusReturn: { returned: boolean; what: string; selector: string } | null
}

interface Problem {
  severity: Severity
  screen: string
  shot: string
  what: string
  selector: string
  fix: string
}

interface ScreenResult {
  id: string
  title: string
  shots: ShotResult[]
  problems: Problem[]
}

// ─── 沙箱里的数据 ────────────────────────────────────────────────────────

const INDEX_TS = `import { fileBaseName, joinSegments } from './src/paths'

/** 演示用的入口：给界面审计当代码预览的料 */
export function describe(path: string): string {
  const name = fileBaseName(path)
  return name === '' ? joinSegments(path, []) : name
}
`

const PATHS_TS = `/** 两个路径工具，演示用的 */
export function fileBaseName(file: string): string {
  const parts = file.split(/[\\\\/]/).filter((part) => part !== '')
  return parts[parts.length - 1] ?? ''
}

export function joinSegments(base: string, segments: string[]): string {
  return [base.replace(/[\\\\/]+$/, ''), ...segments].join('/')
}
`

const README_MD = `# 演示工作台

给界面审计当文件树的料，不是给模型读的。
`

/** 假事件要对话的那条会话的 id 由调用方填进去；seq 单调，续传表才认 */
function fakeChatEvents(sessionId: string): Array<{ method: string; params: unknown }> {
  let seq = 0
  const event = (payload: unknown): { method: string; params: unknown } => {
    seq += 1
    return {
      method: 'agent.event',
      params: { session_id: sessionId, agent_id: 'main', epoch: 'ui-audit', seq, event: payload },
    }
  }
  const diff = [
    '@@ -6,7 +6,7 @@ export function describe(path: string): string {',
    '   const name = fileBaseName(path)',
    '-  return name',
    '+  return name === \'\' ? joinSegments(path, []) : name',
    ' }',
  ].join('\n')
  return [
    event({ type: 'text_delta', text: '我先看一眼文件树，再动手改那一行。' }),
    event({ type: 'tool_call_begin', id: 'call-read', name: 'read_file', args: { path: 'src/paths.ts' } }),
    event({
      type: 'tool_call_end',
      id: 'call-read',
      result_summary: 'export function fileBaseName(file: string): string { … }\nexport function joinSegments(…) { … }',
      summary: '',
      is_error: false,
    }),
    event({ type: 'text_delta', text: '找到了，改两行。' }),
    event({ type: 'tool_call_begin', id: 'call-patch', name: 'apply_patch', args: { path: 'index.ts' } }),
    event({ type: 'tool_call_end', id: 'call-patch', result_summary: diff, summary: '', is_error: false }),
    event({
      type: 'context_changed',
      generation: 1,
      used: { total: 52300, system: 12000, environment: 3000, tools: 9300, summary: 0, messages: 28000 },
      budget_tokens: 128000,
      compact: 'idle',
    }),
    event({ type: 'system_notice', text: '后台任务「构建」已完成（退出码 0）。' }),
    event({
      type: 'permission_required',
      approval_id: 'audit-approval-1',
      tool_name: 'shell_exec',
      args: { command: 'npm run build' },
      message: '要执行命令 npm run build',
      reason: { type: 'default' },
      suggestions: [],
    }),
  ]
}

// ─── 页面侧：装进页面里跑的函数（puppeteer 序列化源码送进去，引用不到模块里的东西） ──

/**
 * 装一个 WebSocket 探针：把 fake 的 JSON-RPC 通知直接派给页面自己那条连接。
 * 必须在页面加载前装（evaluateOnNewDocument），否则捕捉不到主连接。
 */
function installWsProbe(): void {
  const Native = window.WebSocket
  const sockets: WebSocket[] = []
  class ProbedWebSocket extends Native {
    constructor(url: string | URL, protocols?: string | string[]) {
      super(url, protocols)
      sockets.push(this)
    }
  }
  // 静态常量（CONNECTING/OPEN/…）从父类继承着来；往子类上 Object.assign 会撞「只读属性」而抛异常
  window.WebSocket = ProbedWebSocket as unknown as typeof WebSocket
  const probeWindow = window as Window & { __wemAuditInject?: (method: string, params: unknown) => void }
  probeWindow.__wemAuditInject = (method, params) => {
    const open = sockets.filter((socket) => socket.readyState === 1).at(-1)
    if (open === undefined) throw new Error('没有打开的 WebSocket，注入不了通知')
    open.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ jsonrpc: '2.0', method, params }) }))
  }
}

/** 把个人空间与工作台写进 localStorage：布局走 preload，纯浏览器调试里存不住，只有这两样是本地状态 */
function seedFolders(seed: { personalDir: string; dir: string }): void {
  localStorage.setItem(
    'wem-folders',
    JSON.stringify({ state: { personalDir: seed.personalDir, dir: seed.dir, recent: [seed.dir] }, version: 0 }),
  )
}

/** 一屏的读数：对比度、溢出、截断、对齐、颜色与按钮 */
function collectReadings(options: CollectOptions): CollectedReadings {
  const SKIP = '.monaco-editor, .cm-editor, svg'
  const { thresholds } = options
  const scope: ParentNode = options.root === null ? document : (document.querySelector(options.root) ?? document)
  const scopeElement: Element = scope instanceof Element ? scope : document.body
  const dark =
    document.documentElement.dataset['mode'] === 'dark' ||
    getComputedStyle(document.documentElement).colorScheme.includes('dark')

  // ─── 颜色：算法与主题校验共用 src/shared/color.ts（页面里由 installColorKit 注入）───
  const colorKit = (window as unknown as { __wemColor: ColorKit }).__wemColor

  const parseCache = new Map<string, Rgba | null>()
  const toRgba = (css: string): Rgba | null => {
    const cached = parseCache.get(css)
    if (cached !== undefined) return cached
    const result = colorKit.parseColor(css)
    parseCache.set(css, result)
    return result
  }

  const contrastOf = colorKit.contrastRatio
  const over = colorKit.over

  /** 元素背后真正画出来的底色：从根往下把各层的背景半透明地叠上去 */
  const backgroundOf = (element: Element): Rgba => {
    let base: Rgba = dark ? { r: 0, g: 0, b: 0, a: 1 } : { r: 255, g: 255, b: 255, a: 1 }
    const chain: Element[] = []
    for (let node: Element | null = element; node !== null; node = node.parentElement) chain.unshift(node)
    for (const node of chain) {
      const background = toRgba(getComputedStyle(node).backgroundColor)
      if (background === null || background.a === 0) continue
      base = over(background, base)
    }
    return base
  }

  /** 元素这一支的透明度乘积：文字色与它下面的底色一起淡，按乘积算进前景 */
  const opacityOf = (element: Element): number => {
    let value = 1
    for (let node: Element | null = element; node !== null; node = node.parentElement) {
      const raw = Number.parseFloat(getComputedStyle(node).opacity)
      if (Number.isFinite(raw)) value *= raw
    }
    return value
  }

  // ─── 选择器与文本摘要 ───

  const shortSelector = (element: Element): string => {
    const parts: string[] = []
    let node: Element | null = element
    for (let depth = 0; node !== null && depth < 4; depth++) {
      const current: Element = node
      let part = current.tagName.toLowerCase()
      const id = current.getAttribute('id')
      const classes = [...current.classList].filter((name) => !name.includes(':') && !name.includes('[')).slice(0, 3)
      if (id !== null && id !== '') part = `#${id}`
      else if (classes.length > 0) part += `.${classes.join('.')}`
      const parent: Element | null = current.parentElement
      if (parent !== null) {
        const same = [...parent.children].filter((child) => child.tagName === current.tagName)
        if (same.length > 1) part += `:nth-of-type(${same.indexOf(current) + 1})`
      }
      parts.unshift(part)
      node = current.parentElement
    }
    return parts.join(' > ').slice(0, 180)
  }

  const textOf = (element: Element): string => {
    const value =
      element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement
        ? element.value || element.placeholder
        : (element.textContent ?? '')
    return value.replace(/\s+/g, ' ').trim().slice(0, 48)
  }

  const onScreen = (element: Element): boolean => {
    if (!element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false
    const rect = element.getBoundingClientRect()
    if (rect.width < 2 || rect.height < 2) return false
    if (rect.bottom <= 0 || rect.right <= 0 || rect.top >= window.innerHeight || rect.left >= window.innerWidth) return false
    return true
  }

  // ─── 主按钮：底色正好是 --primary 的实心按钮 ───

  const probe = document.createElement('div')
  probe.style.backgroundColor = 'var(--primary)'
  document.body.appendChild(probe)
  const primary = toRgba(getComputedStyle(probe).backgroundColor)
  probe.remove()
  const isPrimary = (background: Rgba | null): boolean =>
    background !== null &&
    primary !== null &&
    background.a >= 0.99 &&
    Math.abs(background.r - primary.r) < 3 &&
    Math.abs(background.g - primary.g) < 3 &&
    Math.abs(background.b - primary.b) < 3

  // ─── 对比度：逐个可见文本节点 ───

  const weightCounts = new Map<number, number>()
  const sizeCounts = new Map<number, number>()
  const failures: LowContrast[] = []
  const exempt: LowContrast[] = []
  const seen = new Set<Element>()
  /** 每个文本节点的起点 x：聚成簇就是这一屏的对齐线 */
  const textLefts: number[] = []
  /** 块级行（p / h1–h6 / li / section…）的文本起点：这才是栅格对齐线，控件内部文本不算 */
  const blockLefts: number[] = []
  let textNodes = 0

  // ─── 文字颜色的角色：中性档 / 状态色 / 实底按钮上的反色字 ───
  //   一屏最多三档中性文字色（foreground / muted / subtle），状态色当文字另计 ≤2；
  //   实底按钮上的反色字是一个 on-action 角色，不算中性档
  const tokenColor = (name: string): Rgba | null => {
    const raw = getComputedStyle(document.documentElement).getPropertyValue(name).trim()
    return raw === '' ? null : toRgba(raw)
  }
  const paletteOf = (names: string[]): Array<{ name: string; color: Rgba }> =>
    names.flatMap((name) => {
      const color = tokenColor(name)
      return color === null ? [] : [{ name, color }]
    })
  const neutralPalette = paletteOf(['--foreground', '--muted-foreground', '--subtle-foreground'])
  const statePalette = paletteOf(['--success', '--warning', '--danger'])
  const channelGap = (one: Rgba, other: Rgba): number =>
    Math.max(Math.abs(one.r - other.r), Math.abs(one.g - other.g), Math.abs(one.b - other.b))
  /** 颜色最像哪一个角色；差超过 12/255 就认不出（不是任何登记过的 token） */
  const roleOf = (color: Rgba): { kind: 'neutral' | 'state' | 'other'; name: string } => {
    let best: { kind: 'neutral' | 'state'; name: string; gap: number } | null = null
    for (const item of neutralPalette) {
      const gap = channelGap(color, item.color)
      if (best === null || gap < best.gap) best = { kind: 'neutral', name: item.name, gap }
    }
    for (const item of statePalette) {
      const gap = channelGap(color, item.color)
      if (best === null || gap < best.gap) best = { kind: 'state', name: item.name, gap }
    }
    if (best === null || best.gap > 12) return { kind: 'other', name: '未归类' }
    return { kind: best.kind, name: best.name }
  }
  /** 文字坐在实底按钮上（按钮自己有看得见的底色）：那是 on-action 反色字 */
  const onFilledAction = (element: Element): boolean => {
    const button = element.closest('button, [role="button"]')
    if (button === null) return false
    const background = toRgba(getComputedStyle(button).backgroundColor)
    return background !== null && background.a > 0
  }
  /**
   * 算对齐线的文本：块级容器里的行，且不在按钮、链接、行内 code、时间戳这些控件内部——
   * 控件里的文字起点由它自己的 padding 决定，不是栅格。
   */
  const BLOCK_ANCHORS = 'p, h1, h2, h3, h4, h5, h6, li, section, article, header, footer, aside, blockquote, dt, dd, figcaption, td, th'
  const CONTROL_ANCESTORS =
    'button, a, [role="button"], [role="tab"], [role="menuitem"], [role="option"], code, kbd, time, label, summary'
  const isBlockLine = (element: Element): boolean =>
    element.closest(BLOCK_ANCHORS) !== null && element.closest(CONTROL_ANCESTORS) === null
  const neutralCounts = new Map<string, number>()
  const stateCounts = new Map<string, number>()
  const otherCounts = new Map<string, number>()
  let onActionTexts = 0
  const bump = (bucket: Map<string, number>, key: string): void => {
    bucket.set(key, (bucket.get(key) ?? 0) + 1)
  }

  const walker = document.createTreeWalker(scope, NodeFilter.SHOW_TEXT)
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    const text = (node.nodeValue ?? '').replace(/\s+/g, ' ').trim()
    if (text === '') continue
    const element = node.parentElement
    if (element === null || seen.has(element)) continue
    if (element.closest(SKIP) !== null) continue
    if (!onScreen(element)) continue
    seen.add(element)
    textNodes += 1
    const range = document.createRange()
    range.selectNodeContents(node)
    const left = range.getBoundingClientRect().left
    textLefts.push(left)
    if (isBlockLine(element)) blockLefts.push(left)
    const style = getComputedStyle(element)

    const weight = Number(style.fontWeight) || 400
    const size = Number.parseFloat(style.fontSize)
    weightCounts.set(weight, (weightCounts.get(weight) ?? 0) + 1)
    sizeCounts.set(size, (sizeCounts.get(size) ?? 0) + 1)
    const foreground = toRgba(style.color)
    if (foreground === null) continue
    if (onFilledAction(element)) {
      onActionTexts += 1
    } else {
      const role = roleOf(foreground)
      if (role.kind === 'neutral') bump(neutralCounts, role.name)
      else if (role.kind === 'state') bump(stateCounts, role.name)
      else bump(otherCounts, style.color)
    }
    const background = backgroundOf(element)
    const alpha = Math.min(1, foreground.a * opacityOf(element))
    const painted = over({ ...foreground, a: alpha }, background)
    const ratio = contrastOf(painted, background)
    const large = size >= thresholds.largePx || (size >= thresholds.largeBoldPx && weight >= thresholds.boldWeight)
    const required = large ? thresholds.contrastLarge : thresholds.contrastBody
    if (ratio >= required - 0.005) continue
    const row: LowContrast = {
      selector: shortSelector(element),
      text: text.slice(0, 40),
      ratio,
      required,
      fontSize: size,
      weight,
      color: style.color,
      background: `rgb(${Math.round(background.r)}, ${Math.round(background.g)}, ${Math.round(background.b)})`,
      alpha,
    }
    if (element.closest('[disabled], [aria-disabled="true"], [data-disabled]') !== null) exempt.push(row)
    else failures.push(row)
  }

  // ─── 对齐线：文本起点两像素内聚成一簇，簇数就是「一屏有几条左边缘」 ───
  //   两个像素的容差留给字号差异与取整：不同字号的文本起点差 0.5–1px 很常见，不该各算一条
  const EDGE_TOLERANCE_PX = 2
  const cluster = (lefts: number[]): LeftEdge[] => {
    const clusters: LeftEdge[] = []
    for (const left of [...lefts].sort((a, b) => a - b)) {
      const last = clusters[clusters.length - 1]
      if (last !== undefined && left - last.x <= EDGE_TOLERANCE_PX) last.count += 1
      else clusters.push({ x: Math.round(left), count: 1 })
    }
    return clusters
  }
  const leftEdges = cluster(blockLefts)
  const leftEdgesAll = cluster(textLefts)

  // ─── 溢出、截断、主按钮 ───

  const overflows: OverflowRow[] = []
  const truncated: TruncatedRow[] = []
  const primaryButtons: Array<{ selector: string; text: string }> = []
  let primaryIconButtons = 0
  let buttons = 0
  for (const element of scopeElement.querySelectorAll('*')) {
    if (element.closest(SKIP) !== null) continue
    if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement || element instanceof HTMLSelectElement) {
      continue
    }
    // 1x1 的 sr-only 是给读屏的，肉眼看不见：它的「溢出」不是溢出
    if (element.scrollWidth > element.clientWidth + 1 && element.clientWidth > 1 && element.clientHeight > 1) {
      const style = getComputedStyle(element)
      if (style.textOverflow === 'ellipsis' && (element.textContent ?? '').trim() !== '') {
        truncated.push({
          selector: shortSelector(element),
          text: textOf(element),
          title: element.getAttribute('title') ?? '',
        })
      } else {
        overflows.push({
          selector: shortSelector(element),
          tag: element.tagName.toLowerCase(),
          scrollWidth: element.scrollWidth,
          clientWidth: element.clientWidth,
          overflowX: style.overflowX,
          text: textOf(element),
          scrollsVertically:
            (style.overflowY === 'auto' || style.overflowY === 'scroll') && element.scrollHeight > element.clientHeight + 1,
        })
      }
    }
    if (element instanceof HTMLButtonElement && onScreen(element)) {
      buttons += 1
      if (isPrimary(toRgba(getComputedStyle(element).backgroundColor))) {
        // 主操作只数带文字标签的实心按钮；纯图标的小钮（发送箭头、复制、关闭）不算
        const label = (element.textContent ?? '').replace(/\s+/g, ' ').trim()
        if (label === '') primaryIconButtons += 1
        else primaryButtons.push({ selector: shortSelector(element), text: label })
      }
    }
  }

  // ─── 任意值：Tailwind 方括号里的像素值（p-[13px]、text-[15px]、h-[300px]…） ───
  //   刻度之外的值一出现，「只用刻度值」那条就破了，所以只认「数字 + px」的方括号写法
  const ARBITRARY_PX = /-\[\d+(?:\.\d+)?px\]$/
  const arbitrary = new Set<string>()
  let arbitraryElements = 0
  for (const element of scopeElement.querySelectorAll('[class]')) {
    const hits = [...element.classList].filter((name) => ARBITRARY_PX.test(name))
    if (hits.length === 0) continue
    arbitraryElements += 1
    hits.forEach((hit) => arbitrary.add(hit))
  }

  // ─── 非 token 的色值：裸调色板工具类、class 里的任意颜色、inline style 里的字面量 ───
  const PALETTE_CLASS =
    /-(red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose|slate|gray|zinc|neutral|stone)-\d{2,3}(\/\d+)?$/
  const ARBITRARY_COLOR = /\[[^\]]*(?:#|rgb|hsl)[^\]]*\]/i
  const LITERAL_STYLE = /#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/i
  const tokenless = new Set<string>()
  let tokenlessElements = 0
  for (const element of scopeElement.querySelectorAll('[class], [style]')) {
    if (element.closest('.monaco-editor, .cm-editor') !== null) continue
    const hits: string[] = []
    for (const name of element.classList) {
      if (PALETTE_CLASS.test(name) || ARBITRARY_COLOR.test(name)) hits.push(name)
    }
    const inline = element.getAttribute('style') ?? ''
    if (LITERAL_STYLE.test(inline)) hits.push(`style=${inline.slice(0, 32)}`)
    if (hits.length === 0) continue
    tokenlessElements += 1
    hits.forEach((hit) => tokenless.add(hit))
  }

  // ─── 列表行高：ul / ol / [role=list] / [role=tree] 的直接子元素 ───
  const listRowHeights: ListRowHeight[] = []
  for (const list of scopeElement.querySelectorAll('ul, ol, [role="list"], [role="tree"]')) {
    if (list.closest('.monaco-editor, .cm-editor') !== null) continue
    const rows = [...list.children].filter((child): child is HTMLElement => {
      if (!(child instanceof HTMLElement) || !onScreen(child)) return false
      // 行里还嵌着另一棵树（可展开的库入口 + 展开的文档树，树本身是 div 行而不是 ul）：
      // 那是结构不是一行——一个 li 里不止一个可点行，就不量它的高度
      if (child.querySelector('ul, ol, [role="list"], [role="tree"]') !== null) return false
      return child.querySelectorAll('button, a, [role="button"]').length <= 1
    })
    if (rows.length === 0) continue
    const heights = rows.map((row) => row.offsetHeight).sort((a, b) => a - b)
    listRowHeights.push({
      selector: shortSelector(list),
      items: rows.length,
      min: heights[0] ?? 0,
      median: heights[Math.floor(heights.length / 2)] ?? 0,
      max: heights[heights.length - 1] ?? 0,
    })
  }

  // ─── 对齐：并排栏的 top 差、列表项左右 padding ───

  // ─── 硬线：看得见的边框（按边数，四边框算四条）与只画上下边的分隔线 ───
  //   「线条是最后手段」这条原则的直接度量：环形阴影（ring）不算线，所以只看 border-*
  let borderEdges = 0
  let borderElements = 0
  let dividerCount = 0
  const borderBySelector = new Map<string, BorderRow>()
  const dividerBySelector = new Map<string, BorderRow>()
  const tally = (rows: Map<string, BorderRow>, selector: string, edges: number): void => {
    const seen = rows.get(selector)
    if (seen === undefined) rows.set(selector, { selector, edges, count: 1 })
    else {
      seen.count += 1
      seen.edges = Math.max(seen.edges, edges)
    }
  }
  for (const element of scopeElement.querySelectorAll('*')) {
    if (element.closest('.monaco-editor, .cm-editor')) continue
    if (!onScreen(element)) continue
    const style = getComputedStyle(element)
    const painted: string[] = []
    for (const side of ['top', 'right', 'bottom', 'left']) {
      const width = Number.parseFloat(style.getPropertyValue(`border-${side}-width`))
      const line = style.getPropertyValue(`border-${side}-style`)
      // 透明边框（shadcn 的 `border border-transparent`）画不出来，不算线
      const color = toRgba(style.getPropertyValue(`border-${side}-color`))
      if (width > 0 && line === 'solid' && color !== null && color.a > 0) painted.push(side)
    }
    if (painted.length === 0) continue
    borderEdges += painted.length
    borderElements += 1
    const selector = shortSelector(element)
    tally(borderBySelector, selector, painted.length)
    if (painted.length === 1 && (painted[0] === 'top' || painted[0] === 'bottom')) {
      dividerCount += 1
      tally(dividerBySelector, selector, 1)
    }
  }
  const rank = (rows: Map<string, BorderRow>): BorderRow[] =>
    [...rows.values()].sort((a, b) => b.edges * b.count - a.edges * a.count).slice(0, 5)

  const rows: RowAlign[] = []
  for (const entry of options.rows) {
    const containers = entry.self === true ? [scopeElement] : [...scopeElement.querySelectorAll(entry.selector)]
    for (const container of containers) {
      const items = (entry.self === true ? [...container.querySelectorAll(entry.selector)] : [...container.children])
        .filter((child): child is Element => child instanceof Element && onScreen(child))
      if (items.length < 2) continue
      const rects = items.map((item) => item.getBoundingClientRect())
      const tops = rects.map((rect) => rect.top)
      const centers = rects.map((rect) => rect.top + rect.height / 2)
      const heights = rects.map((rect) => rect.height)
      rows.push({
        label: entry.label,
        selector: entry.self === true ? entry.selector : shortSelector(container),
        items: items.length,
        topSpread: Math.max(...tops) - Math.min(...tops),
        centerSpread: Math.max(...centers) - Math.min(...centers),
        heightSpread: Math.max(...heights) - Math.min(...heights),
      })
    }
  }

  const lists: ListAlign[] = []
  for (const entry of options.lists) {
    const items = [...scopeElement.querySelectorAll(entry.selector)].filter((item) => onScreen(item))
    if (items.length === 0) continue
    const left = new Set<number>()
    const right = new Set<number>()
    for (const item of items) {
      const style = getComputedStyle(item)
      left.add(Number.parseFloat(style.paddingLeft))
      right.add(Number.parseFloat(style.paddingRight))
    }
    lists.push({
      label: entry.label,
      selector: entry.selector,
      items: items.length,
      paddingLeft: [...left].sort((a, b) => a - b),
      paddingRight: [...right].sort((a, b) => a - b),
    })
  }

  const byCount = <T extends string | number>(counts: Map<T, number>): Array<{ key: T; count: number }> =>
    [...counts.entries()].map(([key, count]) => ({ key, count })).sort((a, b) => b.count - a.count)

  return {
    textNodes,
    neutralTiers: byCount(neutralCounts).map(({ key, count }) => ({ name: String(key), count })),
    stateTones: byCount(stateCounts).map(({ key, count }) => ({ name: String(key), count })),
    onActionTexts,
    unclassifiedColors: byCount(otherCounts).map(({ key, count }) => ({ color: String(key), count })),
    contrastLowest: [...failures, ...exempt]
      .sort((a, b) => a.ratio - b.ratio)
      .slice(0, 6),
    contrastFailures: failures.sort((a, b) => a.ratio - b.ratio),
    contrastExemptDisabled: exempt,
    weights: byCount(weightCounts).map(({ key, count }) => ({ weight: Number(key), count })),
    fontSizes: byCount(sizeCounts).map(({ key, count }) => ({ size: Number(key), count })),
    buttons,
    primaryButtons,
    primaryIconButtons,
    overflows,
    truncated,
    borderEdges,
    borderElements,
    dividerCount,
    bordered: rank(borderBySelector),
    dividers: rank(dividerBySelector),
    leftEdges,
    leftEdgesAll,
    arbitraryElements,
    arbitraryValues: [...arbitrary].sort(),
    listRowHeights,
    tokenlessElements,
    tokenlessColors: [...tokenless].sort(),
    rows,
    lists,
  }
}

/** 当前焦点在哪、有没有看得见的焦点环、在不在指定的弹层里 */
function probeFocus(containerSelector: string | null): FocusProbe {
  const active = document.activeElement instanceof HTMLElement ? document.activeElement : null
  const style = active === null ? null : getComputedStyle(active)
  const outlineStyle = style?.outlineStyle ?? ''
  const outlineWidth = Number.parseFloat(style?.outlineWidth ?? '0')
  const boxShadow = style?.boxShadow ?? ''
  /** box-shadow 真的画出来了：至少一层带非零长度、颜色不透明 */
  const paints = (shadow: string): boolean => {
    if (shadow === '' || shadow === 'none') return false
    return shadow.split(/,(?![^(]*\))/).some((layer) => {
      const lengths = layer.match(/-?[\d.]+px/g) ?? []
      if (!lengths.some((value) => Number.parseFloat(value) > 0)) return false
      // rgba() 的第四项、oklch() / color() 的 / alpha：0 就是看不见
      const rgba = layer.match(/rgba?\([^)]*,\s*([\d.]+)\s*\)/)
      if (rgba !== null) return Number.parseFloat(rgba[1]) > 0
      const alpha = layer.match(/\/\s*([\d.]+)%?\s*\)/)
      return alpha === null || Number.parseFloat(alpha[1]) > 0
    })
  }
  const visible = style !== null && (boxShadow !== 'none' || (outlineStyle !== 'none' && outlineWidth > 0))
  // 焦点环落在谁身上：自己和往上两级里第一个 box-shadow 真画出来的——命令面板这类把环画在 focus-within 容器上
  const ringHosts = ['self', 'parent', 'grandparent']
  let ringHost = ''
  for (let el: HTMLElement | null = active, up = 0; el !== null && up < ringHosts.length; up++, el = el.parentElement) {
    if (paints(up === 0 ? boxShadow : getComputedStyle(el).boxShadow)) {
      ringHost = ringHosts[up] ?? ''
      break
    }
  }
  const parts: string[] = []
  let node: Element | null = active
  for (let depth = 0; node !== null && node !== document.body && depth < 4; depth++) {
    const current: Element = node
    let part = current.tagName.toLowerCase()
    const classes = [...current.classList].filter((name) => !name.includes(':') && !name.includes('[')).slice(0, 3)
    if (classes.length > 0) part += `.${classes.join('.')}`
    const parent: Element | null = current.parentElement
    if (parent !== null) {
      const same = [...parent.children].filter((child) => child.tagName === current.tagName)
      if (same.length > 1) part += `:nth-of-type(${same.indexOf(current) + 1})`
    }
    parts.unshift(part)
    node = parent
  }
  const container = containerSelector === null ? null : document.querySelector(containerSelector)
  return {
    active: {
      tag: active === null ? '' : active.tagName.toLowerCase(),
      title: active?.getAttribute('title') ?? '',
      text: (active?.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 32),
      selector: parts.join(' > ').slice(0, 180),
      outline: `${outlineStyle} ${outlineWidth}px`,
      boxShadow: boxShadow.slice(0, 160),
      visible,
      ring: ringHost !== '',
      ringHost,
    },
    insideContainer: container === null || active === null ? null : container.contains(active),
  }
}

interface ClickQuery {
  selector: string
  textEquals?: string
  textIncludes?: string
  titleEquals?: string
  titleIncludes?: string
}

/** 点第一个看得见的匹配元素；找不到就把附近的候选列出来（省得猜是不是选择器写错了） */
function clickFirst(query: ClickQuery): { ok: boolean; hint: string } {
  const visible = (element: Element): boolean =>
    element instanceof HTMLElement && element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })
  const candidates = [...document.querySelectorAll(query.selector)].filter(
    (element): element is HTMLElement => element instanceof HTMLElement,
  )
  const match = (element: HTMLElement): boolean => {
    const text = (element.textContent ?? '').replace(/\s+/g, ' ').trim()
    const title = element.getAttribute('title') ?? ''
    if (query.textEquals !== undefined && text !== query.textEquals) return false
    if (query.textIncludes !== undefined && !text.includes(query.textIncludes)) return false
    if (query.titleEquals !== undefined && title !== query.titleEquals) return false
    if (query.titleIncludes !== undefined && !title.includes(query.titleIncludes)) return false
    return true
  }
  const hits = candidates.filter((element) => match(element) && visible(element))
  if (hits.length === 0) {
    const nearby = candidates
      .slice(0, 8)
      .map((element) => `「${(element.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 16)}」`)
      .join('')
    return { ok: false, hint: `${query.selector} 里没有匹配的可见元素；头几个候选：${nearby}` }
  }
  hits[0]!.click()
  return { ok: true, hint: '' }
}

/**
 * 等左侧边栏的会话列表出来，点第一条。不认 title（它是会话标题，可能空），认结构：
 * 侧栏头一格是「个人空间／文件夹选择器」，下一格的内容里 `ul > li > button` 就是会话行。
 */
function clickFirstSessionRow(): { ok: boolean; hint: string } {
  const header = document.querySelector<HTMLElement>('[data-sidebar="left"] > div > :first-child')
  if (header === null) return { ok: false, hint: '左侧边栏没开：找不到侧栏头部' }
  const row = header?.nextElementSibling?.querySelector('ul li button')
  if (!(row instanceof HTMLElement)) return { ok: false, hint: '侧边栏列表里还没有会话行' }
  row.click()
  return { ok: true, hint: '' }
}

// ─── node 侧：点、聚焦走查、截图加读数 ────────────────────────────────────

const DIALOG = '[data-slot="dialog-content"]'
const PALETTE = 'div.fixed.inset-0.z-50'

/**
 * 活动栏那一项的 title：侧栏收着时是「个人空间（展开侧边栏）」、展开后是「个人空间」
 * （见 ActivityBar 的 hint）。两种写法都得认，否则上一屏收没收侧栏会决定这一屏走不走得下去。
 */
function railButton(label: string, hint = '展开侧边栏'): string {
  return `button[title="${label}"], button[title="${label}（${hint}）"]`
}

/** 切到活动栏的某一项：当前项再点一下是折叠，所以只在它不是当前项时才点 */
async function ensureRailView(w: Wem, label: string): Promise<void> {
  await w.page.waitForFunction(
    (label: string) => {
      const button = [...document.querySelectorAll<HTMLElement>('button')].find(
        (candidate) => (candidate.getAttribute('title') ?? '').startsWith(label),
      )
      if (button === undefined) return false
      if (button.getAttribute('aria-current') !== 'page') button.click()
      return true
    },
    { timeout: WAIT_MS },
    label,
  )
}

/** 关键容器：并排栏（rows）与列表项（lists）各取几处，读数里逐条报 */
const SIDEBAR_HEADER: AlignProbe = { label: '侧栏头部', selector: '.shrink-0.items-center.border-b' }
const TAB_STRIP: AlignProbe = { label: '标签栏', selector: '[role="tab"]', self: true }
const COMPOSE_BAR: AlignProbe = { label: '输入卡底栏', selector: '.flex.items-center.gap-2.pt-2' }
const LIST_ROW: AlignProbe = { label: '列表行（px-2 py-2）', selector: '.rounded-sm.px-2.py-2' }
const SETTINGS_NAV: AlignProbe = { label: '设置分类项', selector: '[data-slot="dialog-content"] nav button' }
const PALETTE_ROW: AlignProbe = { label: '命令面板行', selector: 'div.fixed.inset-0.z-50 > div button' }

async function click(w: Wem, query: ClickQuery): Promise<void> {
  // 弹层内容、切换后的面板都是异步渲染的：点不到就等它出现，别在恰好渲染之前判死
  const deadline = Date.now() + WAIT_MS
  for (;;) {
    const result = await evaluateStable(w, clickFirst, query)
    if (result.ok) return
    if (Date.now() > deadline) throw new Error(`点不到：${result.hint}`)
    await sleep(200)
  }
}

/**
 * 别的 agent 正在改 renderer 时，vite 会整页重载：脚本脚下的执行上下文就没了
 * （Execution context was destroyed）。等重载落定重来一次，不让并发改动打断一整趟审计。
 */
async function evaluateStable<A, R>(w: Wem, fn: (arg: A) => R | Promise<R>, arg: A): Promise<R> {
  // puppeteer 的 evaluate 签名要求被求值的函数在页面里能拿 JSON 形状的参数，这里只转发，转一次型
  const evaluate = w.page.evaluate as unknown as (pageFunction: (input: A) => R | Promise<R>, input: A) => Promise<R>
  for (let attempt = 0; ; attempt++) {
    try {
      return await evaluate.call(w.page, fn, arg)
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      if (attempt >= 1 || !message.includes('Execution context was destroyed')) throw error
      await w.page.waitForNavigation({ timeout: 5000 }).catch(() => undefined)
      await sleep(300)
    }
  }
}

/** 会话要发过一句话才进 sessions.list（列表读的是 DB 索引行，光建会话不落行） */
async function waitForSessionInList(w: Wem, sessionId: string): Promise<void> {
  const deadline = Date.now() + WAIT_MS
  for (;;) {
    const listed = await w.rpc<{ sessions: Array<{ id: string }> }>('sessions.list', {})
    if (listed.sessions.some((item) => item.id === sessionId)) return
    if (Date.now() > deadline) throw new Error(`会话 ${sessionId} 发过一句话之后仍没进 sessions.list`)
    await sleep(200)
  }
}

/** 右侧知识库面板：收着就点开，开着不动（右活动栏那一项点一下是切换） */
async function ensureRightSidebarOpen(w: Wem): Promise<void> {
  const state = await w.page.evaluate(() => {
    const button = [...document.querySelectorAll('button')].find((candidate) =>
      (candidate.getAttribute('title') ?? '').startsWith('知识库'),
    )
    if (!(button instanceof HTMLElement)) return 'missing'
    if ((button.getAttribute('title') ?? '').includes('展开右侧边栏')) {
      button.click()
      return 'opened'
    }
    return 'already'
  })
  if (state === 'missing') throw new Error('右活动栏上没有知识库那一项')
}

/** Tab 走查：每一步看焦点在哪、有没有看得见的焦点环；走出文档（回到 body）就停 */
async function tabWalk(w: Wem, steps: number): Promise<FocusStop[]> {
  await w.page.bringToFront()
  await w.page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
  })
  const stops: FocusStop[] = []
  for (let step = 1; step <= steps; step++) {
    await w.page.keyboard.press('Tab')
    const probe = await w.page.evaluate(probeFocus, null)
    stops.push({ step, ...probe.active })
    if (probe.active.tag === '' || probe.active.tag === 'body' || probe.active.tag === 'html') break
  }
  return stops
}

/**
 * 标签条的焦点环：激活标签 → 它的关闭钮 →「全部标签」触发器 → 菜单打开后落到的行，逐站用键盘走到，
 * 按 probeFocus 的严判据（ring）判有环：标签静止态那圈 1px 内环、ring-0 的零长透明影子都不算。
 * 站号从 101 起，跟 tabWalk 的站分开，报告里一眼认得出是标签条这一组。
 */
async function tabStripFocusWalk(w: Wem): Promise<FocusStop[]> {
  await w.page.bringToFront()
  const stops: FocusStop[] = []
  const record = async (step: number): Promise<void> => {
    // 标签这些钮带 transition：焦点环随 box-shadow 一起淡入（120ms），不等过渡跑完量到的是起始的透明影子
    await waitForAnimations(w)
    const probe = await w.page.evaluate(probeFocus, null)
    stops.push({ step, ...probe.active, visible: probe.active.ring })
  }
  // 起点不靠上一次焦点记着：在标题栏第一个钮上坐定，Tab 的顺序由此往下
  await w.page.evaluate(() => {
    document.querySelector<HTMLElement>('button[title="菜单"]')?.focus()
  })
  let reachedTab = false
  for (let step = 1; step <= 40 && !reachedTab; step++) {
    await w.page.keyboard.press('Tab')
    reachedTab = await w.page.evaluate(() => document.activeElement?.getAttribute('role') === 'tab')
  }
  if (!reachedTab) throw new Error('Tab 走不到激活标签：标签条没法按键盘进')
  await record(101) // 激活标签
  await w.page.keyboard.press('Tab')
  await record(102) // 激活标签里的关闭钮
  await w.page.keyboard.press('Tab')
  await record(103) // 「全部标签」触发器
  await w.page.keyboard.press('Enter')
  await w.page.waitForFunction(() => document.activeElement?.getAttribute('role') === 'menuitemradio', {
    timeout: WAIT_MS,
  })
  await record(104) // 菜单打开后落到的激活行
  await w.page.keyboard.press('Escape')
  await w.page.waitForFunction(() => document.querySelector('[role="menu"][aria-label="全部标签"]') === null, {
    timeout: WAIT_MS,
  })
  return stops
}

function relativeToWeb(file: string): string {
  return path.relative(path.resolve(E2E_DIR, '..'), file).replace(/\\/g, '/')
}

interface ShootOptions {
  rows?: AlignProbe[]
  lists?: AlignProbe[]
  root?: string | null
}

/** 截图 + 读数。焦点走查分开做：走查会改变焦点，得等截图和读数都取完 */
async function shoot(w: Wem, name: string, label: string, options: ShootOptions = {}): Promise<ShotResult> {
  const collectOptions: CollectOptions = {
    root: options.root ?? null,
    rows: options.rows ?? [],
    lists: options.lists ?? [],
    thresholds: THRESHOLDS,
  }
  // 亮暗两遍都由脚本自己钉：headless Chrome 的系统配色可能是深色（这一版就是），
  // 不钉住的话「亮色」那一遍量到的还是深色令牌，两遍读数会一模一样
  // 进场动画要先跑完：弹层淡入到一半时量，透明度算进前景，对比度会读成 1.00:1
  await waitForAnimations(w)
  await setDark(w, false)
  const file = await w.shot(name)
  const readings = await evaluateStable(w, collectReadings, collectOptions)
  await setDark(w, true)
  const readingsDark = await evaluateStable(w, collectReadings, collectOptions)
  // 量完恢复环境本来的配色（页面自己下次挂载时会按系统偏好再挂上 .dark）
  await w.page.evaluate(() => {
    document.documentElement.dataset.mode = window.matchMedia('(prefers-color-scheme: dark)').matches
      ? 'dark'
      : 'light'
  })
  await nextFrame(w)
  return { label, file: relativeToWeb(file), readings, readingsDark, focus: [], notes: [], focusReturn: null }
}

/** 主题的切换方式就是 <html> 上的 data-mode（见 theme/applyTheme.ts）；换完等一帧让重排落定 */
async function setDark(w: Wem, dark: boolean): Promise<void> {
  await evaluateStable(
    w,
    (next: boolean) => {
      document.documentElement.dataset.mode = next ? 'dark' : 'light'
    },
    dark,
  )
  await nextFrame(w)
  await waitForAnimations(w)
}

async function nextFrame(w: Wem): Promise<void> {
  await evaluateStable(w, () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())), null)
}

/**
 * 等页面上的动画与过渡跑完（上限 2 秒：动画不停也算跑完，读数照样出）。
 * 弹层有入场淡入，换主题会触发颜色过渡，中途量到的透明度不是设计值。
 */
async function waitForAnimations(w: Wem): Promise<void> {
  await evaluateStable(
    w,
    (limitMs: number) =>
      new Promise<void>((resolve) => {
        const started = performance.now()
        const tick = (): void => {
          const running = document.getAnimations().some((animation) => animation.playState === 'running')
          if (!running || performance.now() - started > limitMs) resolve()
          else requestAnimationFrame(tick)
        }
        tick()
      }),
    2000,
  )
}

/** 方向性的线（不是问题榜里的违规）：过了就标 WARN，读数里逐条印出来 */
function warnsOf(readings: CollectedReadings): string[] {
  const warns: string[] = []
  if (readings.leftEdges.length > MAX_LEFT_EDGES) {
    warns.push(
      `WARN 块级左边缘 ${readings.leftEdges.length} 条（上限 ${MAX_LEFT_EDGES}）：${readings.leftEdges
        .slice(0, 5)
        .map((edge) => `${edge.x}px×${edge.count}`)
        .join(' ')}（全量文本簇 ${readings.leftEdgesAll.length} 条，仅作信息）`,
    )
  }
  if (readings.arbitraryElements > 0) {
    warns.push(
      `WARN 任意值命中 ${readings.arbitraryElements} 个元素、去重 ${readings.arbitraryValues.length} 个：${readings.arbitraryValues
        .slice(0, 8)
        .join(' ')}`,
    )
  }
  if (readings.fontSizes.length > MAX_FONT_SIZE_KINDS) {
    warns.push(
      `WARN 字号 ${readings.fontSizes.length} 种（上限 ${MAX_FONT_SIZE_KINDS}）：${readings.fontSizes
        .map((item) => `${item.size}px×${item.count}`)
        .join(' ')}`,
    )
  }
  const thin = readings.weights.filter((item) => item.weight < MIN_FONT_WEIGHT)
  if (thin.length > 0) {
    warns.push(`WARN 出现 <${MIN_FONT_WEIGHT} 的字重：${thin.map((item) => `${item.weight}×${item.count}`).join(' ')}`)
  }
  for (const row of readings.listRowHeights) {
    if (row.min >= ROW_HEIGHT_MIN_PX && row.max <= ROW_HEIGHT_MAX_PX) continue
    warns.push(
      `WARN 列表行高出了 ${ROW_HEIGHT_MIN_PX}–${ROW_HEIGHT_MAX_PX}：${row.selector} min ${row.min} / 中位 ${row.median} / max ${row.max}（${row.items} 行）`,
    )
  }
  if (readings.tokenlessElements > 0) {
    warns.push(
      `WARN 非 token 颜色命中 ${readings.tokenlessElements} 个元素、去重 ${readings.tokenlessColors.length} 个：${readings.tokenlessColors
        .slice(0, 8)
        .join(' ')}`,
    )
  }
  return warns
}

// ─── 读数 → 问题 ─────────────────────────────────────────────────────────

function deriveProblems(screenTitle: string, shot: ShotResult): Problem[] {
  const problems: Problem[] = []
  const push = (severity: Severity, what: string, selector: string, fix: string): void => {
    problems.push({ severity, screen: screenTitle, shot: shot.label, what, selector, fix })
  }
  const readings = shot.readings

  // 对比度：同一个选择器只报最差那一条，免得一份问题榜被同一处文字刷屏
  const worst = new Map<string, LowContrast>()
  for (const item of readings.contrastFailures) {
    const seen = worst.get(item.selector)
    if (seen === undefined || item.ratio < seen.ratio) worst.set(item.selector, item)
  }
  const contrastRows = [...worst.values()].sort((a, b) => a.ratio - b.ratio)
  for (const item of contrastRows.slice(0, 8)) {
    push(
      item.ratio < 3 ? '高' : '中',
      `正文对比度 ${item.ratio.toFixed(2)}:1（要求 ≥${item.required}:1，${item.fontSize}px/${item.weight}）「${item.text}」`,
      item.selector,
      `把这一点文字提到 ≥${item.required}:1：加深前景色或换深一档底色（改 token，别在组件里写死色值）`,
    )
  }
  if (contrastRows.length > 8) {
    push(
      '中',
      `另有 ${contrastRows.length - 8} 处对比度不足（最差的 8 处已列）`,
      '见读数「对比度最低」',
      '同一类问题一起改',
    )
  }

  // 深色是同一套令牌的另一份值：只在它是「亮色没出过的那一处」时才单列，免得同一个问题报两遍
  const darkWorst = new Map<string, LowContrast>()
  for (const item of shot.readingsDark.contrastFailures) {
    if (worst.has(item.selector)) continue
    const seen = darkWorst.get(item.selector)
    if (seen === undefined || item.ratio < seen.ratio) darkWorst.set(item.selector, item)
  }
  for (const item of [...darkWorst.values()].sort((a, b) => a.ratio - b.ratio).slice(0, 6)) {
    push(
      item.ratio < 3 ? '高' : '中',
      `【暗色】正文对比度 ${item.ratio.toFixed(2)}:1（要求 ≥${item.required}:1，${item.fontSize}px/${item.weight}）「${item.text}」`,
      item.selector,
      `暗色那份令牌里把这一点提到 ≥${item.required}:1（改 tokens.css 的 :root[data-mode="dark"] 那一半）`,
    )
  }

  // 溢出：被裁掉的算问题，可滚容器只是读数
  for (const row of readings.overflows.slice(0, 6)) {
    const clipped = row.overflowX === 'hidden' || row.overflowX === 'clip'
    // 竖向滚动容器里横向多出一条滚动条的宽度，不当溢出
    const scrollbarNoise =
      !clipped &&
      row.scrollsVertically &&
      row.scrollWidth - row.clientWidth <= SCROLLBAR_ALLOWANCE_PX
    if (scrollbarNoise) continue
    push(
      clipped ? '中' : '低',
      `${clipped ? '内容被裁掉' : '内容溢出容器'}（scrollWidth ${row.scrollWidth} > clientWidth ${row.clientWidth}，overflow-x ${row.overflowX}）「${row.text}」`,
      row.selector,
      clipped
        ? '给它 min-w-0 或 truncate，或者允许换行；别让内容断在看不见的地方'
        : '把内容收窄，或者让容器自己横向滚动（overflow-x-auto）',
    )
  }

  const noTitle = readings.truncated.filter((item) => item.title === '')
  if (readings.truncated.length > 0) {
    push(
      '低',
      `文本被省略号截断 ${readings.truncated.length} 处（无 title 兜底 ${noTitle.length} 处）：${readings.truncated
        .slice(0, 4)
        .map((item) => `「${item.text}」`)
        .join('')}`,
      readings.truncated[0]!.selector,
      '截断本身可以；没有 title 的补上 title，或者把该处列宽调够',
    )
  }

  // 文字颜色：只数中性文字档（实底按钮上的反色字不算），状态色当文字另算
  if (readings.neutralTiers.length > MAX_NEUTRAL_TIERS) {
    push(
      '中',
      `一屏 ${readings.neutralTiers.length} 档中性文字色（上限 ${MAX_NEUTRAL_TIERS}）：${readings.neutralTiers
        .map((tier) => `${tier.name}×${tier.count}`)
        .join(' ｜ ')}`,
      '见读数「文字颜色」',
      `中性文字只留下标三档（foreground / muted-foreground / subtle-foreground），多出来的收进其中一档`,
    )
  }
  if (readings.stateTones.length > MAX_STATE_TONES) {
    push(
      '中',
      `一屏 ${readings.stateTones.length} 种状态色当文字（上限 ${MAX_STATE_TONES}）：${readings.stateTones
        .map((tone) => `${tone.name}×${tone.count}`)
        .join(' ｜ ')}`,
      '见读数「状态色」',
      '状态色当文字一屏最多两种（成功/注意/信息/危险里挑），其余用中性档加底色区分',
    )
  }
  if (readings.unclassifiedColors.length > 0) {
    push(
      '中',
      `一屏 ${readings.unclassifiedColors.length} 种文字色不属于任何 token：${readings.unclassifiedColors
        .map((item) => `${item.color}×${item.count}`)
        .join(' ｜ ')}`,
      '见读数「未归类文字色」',
      '把这些色值落成 token（状态色或中性档），组件里不写散色',
    )
  }

  if (readings.primaryButtons.length > MAX_PRIMARY_BUTTONS) {
    push(
      '中',
      `一屏 ${readings.primaryButtons.length} 个主操作按钮（不变量 ${MAX_PRIMARY_BUTTONS}）：${readings.primaryButtons
        .map((button) => `「${button.text}」`)
        .join('')}`,
      readings.primaryButtons[0]!.selector,
      '只留一个实心主色按钮，其余降到 outline 或 ghost',
    )
  }

  for (const stop of shot.focus) {
    if (stop.visible) continue
    if (stop.tag === '' || stop.tag === 'body' || stop.tag === 'html') continue
    push(
      '高',
      `Tab 第 ${stop.step} 站「${stop.text === '' ? stop.title : stop.text}」没有看得见的焦点环（outline ${stop.outline}，box-shadow ${stop.boxShadow}）`,
      stop.selector,
      '补 focus-visible:ring-2 ring-ring/30（shadcn 的按钮自带；手写的裸 button 没有）',
    )
  }

  // 并排栏：中线对齐即算过；中线没对齐才是问题，中线齐平但顶差大（>4px）只记 note
  for (const row of readings.rows) {
    if (row.centerSpread <= ALIGN_TOLERANCE_PX) {
      if (row.topSpread > ALIGN_TOP_NOTE_PX) {
        shot.notes.push(
          `并排栏「${row.label}」中线齐平、顶差 ${row.topSpread.toFixed(1)}px（高度差 ${row.heightSpread.toFixed(1)}px，按口径放过）`,
        )
      }
      continue
    }
    push(
      '低',
      `并排栏没对齐：${row.label} 中线差 ${row.centerSpread.toFixed(1)}px（顶差 ${row.topSpread.toFixed(1)}px，${row.items} 项）`,
      row.selector,
      '这一行改成 items-center，或者把子项高度统一',
    )
  }

  // 弹层用 Esc 关掉之后，焦点要回到打开它的那个按钮
  if (shot.focusReturn !== null && !shot.focusReturn.returned) {
    push('低', `Esc 关掉弹层后焦点没还给触发按钮：${shot.focusReturn.what}`, shot.focusReturn.selector, '关闭时把焦点还回打开它的那个按钮（记着触发元素，关闭后 focus() 回去）')
  }

  for (const list of readings.lists) {
    if (list.paddingLeft.length <= 1 && list.paddingRight.length <= 1) continue
    push(
      '低',
      `列表项左右 padding 不一致：左 ${list.paddingLeft.join('/')}px，右 ${list.paddingRight.join('/')}px（${list.items} 项）`,
      list.selector,
      '同一列的行用同一套 px-*（缩进交给父级或 padding，不要各写各的）',
    )
  }

  return problems
}

// ─── 报告 ──────────────────────────────────────────────────────────────

function renderShot(shot: ShotResult, problems: Problem[], showLabel: boolean): string {
  const readings = shot.readings
  const lines: string[] = []
  lines.push(`${showLabel ? `【${shot.label}】` : ''}截图 ${shot.file}`)
  lines.push('读数')
  lines.push(
    `  可见文本节点 ${readings.textNodes} ｜ 中性文字档 ${readings.neutralTiers.length} ｜ 状态色 ${readings.stateTones.length} ｜ 反色字（实底钮上）${readings.onActionTexts} ｜ 主按钮 ${readings.primaryButtons.length} 个（纯图标主色钮 ${readings.primaryIconButtons}，可点按钮 ${readings.buttons}）`,
  )
  lines.push(
    `  硬线 可见边框 ${readings.borderEdges} 条边（${readings.borderElements} 个元素）｜ 只画上下边的分隔线 ${readings.dividerCount} ｜ 最多 ${readings.bordered
      .slice(0, 3)
      .map((row) => `${row.selector}×${row.count}（${row.edges} 边）`)
      .join(' ｜ ') || '（没有）'}`,
  )
  for (const warn of warnsOf(readings)) lines.push(`  ${warn}`)
  lines.push(
    `  字重 ${readings.weights.map((item) => `${item.weight}×${item.count}`).join(' ') || '（无）'} ｜ 字号 ${readings.fontSizes
      .map((item) => `${item.size}px×${item.count}`)
      .join(' ') || '（无）'}`,
  )
  lines.push(
    `  文字颜色 中性 ${readings.neutralTiers.map((tier) => `${tier.name}×${tier.count}`).join(' ') || '（无）'}`,
  )
  lines.push(
    `           状态 ${readings.stateTones.map((tone) => `${tone.name}×${tone.count}`).join(' ') || '（无）'}${
      readings.unclassifiedColors.length === 0
        ? ''
        : ` ｜ 未归类 ${readings.unclassifiedColors.map((item) => `${item.color}×${item.count}`).join(' ')}`
    }`,
  )
  if (readings.primaryButtons.length > 0) {
    lines.push(`  主按钮 ${readings.primaryButtons.map((button) => `「${button.text}」`).join('')}`)
  }
  lines.push(
    `  对比度最低 ${
      readings.contrastLowest
        .map(
          (item) =>
            `${item.ratio.toFixed(2)}:1（${item.fontSize}px/${item.weight}，fg ${item.color} / bg ${item.background} / α ${item.alpha.toFixed(2)}）「${item.text}」`,
        )
        .join(' ｜ ') || '（都过线）'
    }（共 ${readings.contrastFailures.length} 处不足）`,
  )
  lines.push(
    `  暗色 对比度最低 ${
      shot.readingsDark.contrastLowest
        .map(
          (item) =>
            `${item.ratio.toFixed(2)}:1（${item.fontSize}px/${item.weight}，fg ${item.color} / bg ${item.background} / α ${item.alpha.toFixed(2)}）「${item.text}」`,
        )
        .join(' ｜ ') || '（都过线）'
    }（共 ${shot.readingsDark.contrastFailures.length} 处不足）`,
  )
  const clipped = readings.overflows.filter((row) => row.overflowX === 'hidden' || row.overflowX === 'clip')
  const scrollable = readings.overflows.filter((row) => row.overflowX === 'auto' || row.overflowX === 'scroll')
  const spill = readings.overflows.filter(
    (row) => !['hidden', 'clip', 'auto', 'scroll'].includes(row.overflowX),
  )
  const withTitle = readings.truncated.filter((item) => item.title !== '').length
  lines.push(
    `  溢出裁切 被裁 ${clipped.length} ｜ 溢出可见 ${spill.length} ｜ 可滚容器 ${scrollable.length} ｜ 省略号截断 ${readings.truncated.length}（有 title ${withTitle}，无 title ${readings.truncated.length - withTitle}）`,
  )
  if (clipped.length + spill.length > 0) {
    lines.push(
      `  溢出元素 ${[...clipped, ...spill]
        .slice(0, 6)
        .map((row) => `${row.selector}（${row.scrollWidth}>${row.clientWidth}，${row.overflowX}）`)
        .join(' ｜ ')}`,
    )
  }
  if (readings.truncated.length > 0) {
    lines.push(
      `  截断文本 ${readings.truncated
        .slice(0, 6)
        .map((item) => `「${item.text}」${item.title === '' ? '（无 title）' : '（有 title）'}`)
        .join(' ｜ ')}`,
    )
  }
  if (readings.rows.length > 0) {
    lines.push(
      `  并排栏 ${readings.rows
        .map(
          (row) =>
            `${row.label} top 差 ${row.topSpread.toFixed(1)}px / 中线差 ${row.centerSpread.toFixed(1)}px / 高度差 ${row.heightSpread.toFixed(1)}px（${row.items} 项）`,
        )
        .join(' ｜ ')}`,
    )
  }
  if (readings.lists.length > 0) {
    lines.push(
      `  列表项 ${readings.lists
        .map(
          (list) =>
            `${list.label} 左 ${list.paddingLeft.join('/')} 右 ${list.paddingRight.join('/')}（${list.items} 项）`,
        )
        .join(' ｜ ')}`,
    )
  }
  if (shot.focus.length > 0) {
    lines.push(
      `焦点 Tab ${shot.focus.length} 站：${shot.focus
        .map((stop) => `#${stop.step} ${stop.visible ? '有环' : '无环'} ${stop.tag}「${stop.text === '' ? stop.title : stop.text}」`)
        .join(' ｜ ')}`,
    )
  }
  for (const note of shot.notes) lines.push(`备注 ${note}`)
  lines.push('问题')
  if (problems.length === 0) lines.push('  （这一屏没有越线的问题）')
  for (const problem of problems) {
    lines.push(`  [${problem.severity}] ${problem.what}`)
    lines.push(`       位置 ${problem.selector}`)
    lines.push(`       建议 ${problem.fix}`)
  }
  return lines.join('\n')
}

function renderBoard(screens: ScreenResult[]): string {
  const flat = screens.flatMap((screen, screenIndex) =>
    screen.problems.map((problem, index) => ({ problem, screenIndex, index })),
  )
  flat.sort(
    (a, b) =>
      SEVERITY_RANK[a.problem.severity] - SEVERITY_RANK[b.problem.severity] ||
      a.screenIndex - b.screenIndex ||
      a.index - b.index,
  )
  if (flat.length === 0) return '问题榜（按严重度）\n  （没有越线的问题）'
  const lines = ['问题榜（按严重度）']
  flat.forEach(({ problem }, rank) => {
    lines.push(
      `${String(rank + 1).padStart(2, ' ')}. [${problem.severity}] ${problem.screen}${problem.shot === '' ? '' : ` · ${problem.shot}`}`,
    )
    lines.push(`    ${problem.what}`)
    lines.push(`    位置 ${problem.selector}`)
    lines.push(`    建议 ${problem.fix}`)
  })
  return lines.join('\n')
}

/**
 * 度量清单：硬线、对齐线、任意值、字号字重、列表行高、非 token 颜色，亮暗各一份。
 * 这些都是「方向」的读数（还没定成违规），过的标 WARN，不进问题榜。
 */
function renderMetricSheet(screens: ScreenResult[]): string {
  const lines = [
    '度量清单（亮 / 暗各一份；只报读数与 WARN，不进问题榜）',
    '  硬线按边计（四边框算四条）；左边缘只数块级行（p/h1–h6/li/section…）的文本起点，括号里是全量文本簇；',
    '  任意值是 Tailwind 方括号里的 px 字样；行高取 ul/ol/[role=list]/[role=tree] 里不含嵌套树的叶子行；',
    '  非 token 颜色是裸调色板类与字面量色值。',
  ]
  const one = (tag: '亮' | '暗', readings: CollectedReadings): string[] => {
    const content = [
      `   ${tag} 硬线 ${readings.borderEdges} 边 / ${readings.borderElements} 元素（分隔线 ${readings.dividerCount}）`,
      `左边缘 ${readings.leftEdges.length} 条（全量 ${readings.leftEdgesAll.length}）${readings.leftEdges.length > MAX_LEFT_EDGES ? ' WARN' : ''}`,
      `任意值 ${readings.arbitraryElements} 个元素${readings.arbitraryElements > 0 ? ' WARN' : ''}`,
      `字号 ${readings.fontSizes.length} 种 / 字重 ${readings.weights.length} 种${readings.fontSizes.length > MAX_FONT_SIZE_KINDS || readings.weights.some((item) => item.weight < MIN_FONT_WEIGHT) ? ' WARN' : ''}`,
      `行高 ${readings.listRowHeights.length === 0 ? '（没有列表）' : readings.listRowHeights.map((row) => `${row.min}/${row.median}/${row.max}`).join(' ')}${readings.listRowHeights.some((row) => row.min < ROW_HEIGHT_MIN_PX || row.max > ROW_HEIGHT_MAX_PX) ? ' WARN' : ''}`,
      `非 token 色 ${readings.tokenlessElements} 个元素${readings.tokenlessElements > 0 ? ' WARN' : ''}`,
    ].join(' ｜ ')
    const detail: string[] = []
    if (readings.leftEdges.length > 0) {
      detail.push(
        `对齐线 ${readings.leftEdges
          .slice(0, 6)
          .map((edge) => `${edge.x}×${edge.count}`)
          .join(' ')}`,
      )
    }
    if (readings.arbitraryValues.length > 0) detail.push(`任意值 ${readings.arbitraryValues.slice(0, 8).join(' ')}`)
    if (readings.tokenlessColors.length > 0) detail.push(`非 token 色 ${readings.tokenlessColors.slice(0, 8).join(' ')}`)
    if (readings.bordered.length > 0) {
      detail.push(
        `硬线最多 ${readings.bordered
          .slice(0, 2)
          .map((item) => `${item.selector}×${item.count}（${item.edges} 边）`)
          .join(' ｜ ')}`,
      )
    }
    return detail.length === 0 ? [content] : [content, `   ${tag} ${detail.join(' ｜ ')}`]
  }
  for (const screen of screens) {
    for (const shot of screen.shots) {
      lines.push(`${screen.title}${shot.label === '' ? '' : ` · ${shot.label}`}`)
      lines.push(...one('亮', shot.readings))
      lines.push(...one('暗', shot.readingsDark))
    }
  }
  return lines.join('\n')
}

function renderReport(screens: ScreenResult[], header: string[]): string {
  const lines: string[] = []
  lines.push('='.repeat(78))
  lines.push('Wem 桌面端界面审计（基线）')
  lines.push('='.repeat(78))
  lines.push(...header)
  lines.push('')
  lines.push(renderBoard(screens))
  lines.push('')
  lines.push(renderMetricSheet(screens))
  lines.push('')
  lines.push('='.repeat(78))
  const headings = ['一', '二', '三', '四', '五', '六', '七', '八']
  screens.forEach((screen, index) => {
    lines.push('')
    lines.push(`${headings[index] ?? String(index + 1)}、${screen.title}`)
    const multi = screen.shots.length > 1
    for (const shot of screen.shots) {
      lines.push(renderShot(shot, screen.problems.filter((problem) => problem.shot === shot.label), multi))
      lines.push('')
    }
  })
  return lines.join('\n')
}

// ─── 跑 ────────────────────────────────────────────────────────────────

const screens: ScreenResult[] = []

/** 屏在报告里的顺序就是登记的顺序，与执行的先后无关 */
function addScreen(id: string, title: string): ScreenResult {
  const screen: ScreenResult = { id, title, shots: [], problems: [] }
  screens.push(screen)
  return screen
}

const personalScreen = addScreen('personal-empty', '个人空间空态')
const chatScreen = addScreen('chat', '一段对话：工具卡、审批卡、系统提示')
const workbenchScreen = addScreen('workbench', '工作台：文件树 + 代码文件 + 右侧知识库面板')
const kbScreen = addScreen('knowledge', '知识库三态：工作台无库 / 有库树 / 初始化弹框')
const settingsScreen = addScreen('settings', '设置对话框（五个面板）')
const paletteScreen = addScreen('palette', '命令面板')

let viewportText = ''
let daemonBin = ''
const t0 = performance.now()

await withWem(async (w) => {
  const viewport = w.page.viewport()
  viewportText = viewport === null ? '未设置' : `${viewport.width}x${viewport.height}`
  daemonBin = process.env['WEM_DAEMON_BIN'] ?? 'wem-rs/target/debug/wem.exe（harness 默认）'
  // 这一趟要重载页面好几次（换文件夹、Monaco 首次载入），默认 30 秒在忙的时候不够
  w.page.setDefaultNavigationTimeout(NAVIGATION_TIMEOUT_MS)

  // ─── 0. 沙箱摆料 ───
  const space = path.join(w.dataDir, 'space')
  const workbench = w.workspaceDir
  await mkdir(space, { recursive: true })
  await mkdir(path.join(workbench, 'src'), { recursive: true })
  await writeFile(path.join(workbench, 'index.ts'), INDEX_TS, 'utf8')
  await writeFile(path.join(workbench, 'src', 'paths.ts'), PATHS_TS, 'utf8')
  await writeFile(path.join(workbench, 'README.md'), README_MD, 'utf8')

  const { workspace: globalBase } = await w.rpc<{ workspace: { id: string; root: string } }>('workspaces.init', {
    path: space,
  })
  await w.rpc('documents.create', { workspace: globalBase.id, title: '读书笔记' })
  await w.rpc('documents.create', { workspace: globalBase.id, title: '接口备忘', folder: '资料' }).catch(
    async () => await w.rpc('documents.create', { workspace: globalBase.id, title: '接口备忘' }),
  )

  await w.page.evaluate(seedFolders, { personalDir: space, dir: workbench })
  await w.page.evaluateOnNewDocument(installWsProbe)
  await w.page.evaluateOnNewDocument(installColorKit, COLOR_SOURCE)
  await reloadPage(w.page)

  // ─── 一、个人空间空态：一条会话都还没有，右侧边栏收着 ───
  const personalShot = await shoot(w, 'ui-audit-01-personal-empty', '', { rows: [SIDEBAR_HEADER] })
  personalShot.focus = await tabWalk(w, 8)
  personalScreen.shots.push(personalShot)
  console.log(`[ui-audit] 一、个人空间空态 ${personalShot.file}`)

  // ─── 三、工作台：文件树 + 打开一个代码文件 + 右侧知识库面板（这一屏先做：
  //   vite 第一次遇到 monaco 依赖会重新优化并整页重载，放在最前面，重来的代价最小） ───
  let codeFileOpened = false
  for (let attempt = 1; attempt <= 3 && !codeFileOpened; attempt++) {
    await ensureRailView(w, '工作台')
    await ensureRightSidebarOpen(w)
    await click(w, { selector: '[role="treeitem"]', textEquals: 'src' })
    await w.page.waitForFunction(
      () =>
        [...document.querySelectorAll<HTMLElement>('[role="treeitem"]')].some(
          (row) => (row.textContent ?? '').trim() === 'paths.ts',
        ),
      { timeout: WAIT_MS },
    )
    await click(w, { selector: '[role="treeitem"]', textEquals: 'index.ts' })
    codeFileOpened = await w.page
      .waitForFunction(() => document.querySelector('.monaco-editor .view-lines') !== null, { timeout: 60_000 })
      .then(() => true)
      .catch(() => false)
    if (!codeFileOpened) console.log(`[ui-audit] 代码预览第 ${attempt} 次没开成（多半是 vite 重载），重来`)
  }
  if (!codeFileOpened) throw new Error('代码文件三次都没打开：Monaco 没渲染出来')
  const workbenchShot = await shoot(w, 'ui-audit-03-workbench', '', {
    rows: [SIDEBAR_HEADER, TAB_STRIP],
    lists: [LIST_ROW],
  })
  // 10 站只走到「全部标签」；放宽到 16 站，标签条之后的面板控件也走进去；标签条另按严判据走一组
  const tabStops = await tabWalk(w, 16)
  const tabStripStops = await tabStripFocusWalk(w)
  workbenchShot.focus = [...tabStops, ...tabStripStops]
  workbenchShot.notes.push(
    `标签条焦点环（严格判据，影子非零长度且不透明）：${tabStripStops
      .map(
        (stop) =>
          `#${stop.step} ${stop.title === '' ? stop.text : stop.title} ${stop.visible ? '有环' : '没环'}${stop.visible ? '' : `（shadow ${stop.boxShadow.slice(0, 60)}）`}`,
      )
      .join(' ｜ ')}`,
  )
  workbenchScreen.shots.push(workbenchShot)
  console.log(`[ui-audit] 三、工作台 ${workbenchShot.file}`)

  // ─── 四之一：工作台无库（工作台文件夹里一个知识库都没有，左侧栏上半段给动作） ───
  const bannerShot = await shoot(w, 'ui-audit-04-kb-empty', '工作台无库', {
    rows: [SIDEBAR_HEADER, TAB_STRIP],
    lists: [LIST_ROW],
  })
  kbScreen.shots.push(bannerShot)
  console.log(`[ui-audit] 四之一、工作台无库 ${bannerShot.file}`)

  // ─── 四之三：初始化弹框 ───
  await click(w, { selector: 'button', textIncludes: '初始化知识库' })
  await w.page.waitForFunction((selector: string) => document.querySelector(selector) !== null, { timeout: WAIT_MS }, DIALOG)
  const initShot = await shoot(w, 'ui-audit-05-kb-init-dialog', '初始化弹框', { root: DIALOG })
  const initFocus = await w.page.evaluate(probeFocus, DIALOG)
  initShot.notes.push(
    `弹框打开时焦点在弹框内：${initFocus.insideContainer}（落在 ${initFocus.active.tag}「${initFocus.active.text}」）`,
  )
  initShot.focus = await tabWalk(w, 4)
  await w.page.keyboard.press('Escape')
  const initClosed = await w.page
    .waitForFunction((selector: string) => document.querySelector(selector) === null, { timeout: 5000 }, DIALOG)
    .then(() => true)
    .catch(() => false)
  const afterInitEsc = await w.page.evaluate(probeFocus, null)
  const initReturned =
    afterInitEsc.active.text.includes('初始化知识库') ||
    afterInitEsc.active.title.includes('初始化知识库') ||
    afterInitEsc.active.selector.includes('初始化知识库')
  initShot.notes.push(
    `Esc ${initClosed ? '关掉了弹框' : '没能关掉弹框'}；焦点落在 ${afterInitEsc.active.tag}「${afterInitEsc.active.text || afterInitEsc.active.title}」（${afterInitEsc.active.selector}）`,
  )
  initShot.focusReturn = {
    returned: initReturned,
    what: `焦点落在 ${afterInitEsc.active.tag}「${afterInitEsc.active.text || afterInitEsc.active.title}」，没回到「初始化知识库…」`,
    selector: 'button「初始化知识库…」（左侧工作台知识库区）',
  }
  if (!initClosed) throw new Error('初始化知识库弹框按 Esc 没关掉，后面走不下去')
  kbScreen.shots.push(initShot)
  console.log(`[ui-audit] 四之三、初始化弹框 ${initShot.file}`)

  // ─── 摆出「有库树」要的两样：一条会话（个人空间）+ 工作台里的 WemNotes 知识库 ───
  //  会话发过一句话才进 sessions.list（列表读的是 DB 索引行）：沙箱里没配模型，这一轮会以
  //  「配置里还没有可用模型」收尾，那句话正好就是装配自检挂在输入区上方的第一屏提示
  const { session_id: sessionId } = await w.rpc<{ session_id: string }>('sessions.create', { folder: space })
  await w.rpc('session.send', { session_id: sessionId, message: '帮我看一眼文件树' })
  await waitForSessionInList(w, sessionId)
  const kbPath = path.join(workbench, 'WemNotes')
  await mkdir(kbPath, { recursive: true })
  const { workspace: workbenchBase } = await w.rpc<{ workspace: { id: string; root: string } }>('workspaces.init', {
    path: kbPath,
  })
  await w.rpc('documents.create', { workspace: workbenchBase.id, title: '周会记录' })
  await w.rpc('documents.create', { workspace: workbenchBase.id, title: '归档的旧计划', folder: '归档' }).catch(
    async () => await w.rpc('documents.create', { workspace: workbenchBase.id, title: '归档的旧计划' }),
  )
  await reloadPage(w.page)

  // ─── 四之二：有库树（工作台知识库区：左侧栏上半段，逐库展开） ───
  //  工作台里的知识库挂在左侧 WorkspaceKnowledgeSection，不再走右侧栏的切换器；
  //  没折过的库默认展开，所以切到工作台后树自己就在那儿
  await ensureRailView(w, '工作台')
  await w.page.waitForFunction(() => document.body.innerText.includes('周会记录'), { timeout: WAIT_MS })
  const treeShot = await shoot(w, 'ui-audit-06-kb-tree', '有库树', { rows: [SIDEBAR_HEADER, TAB_STRIP], lists: [LIST_ROW] })
  treeShot.focus = await tabWalk(w, 8)
  kbScreen.shots.push(treeShot)
  console.log(`[ui-audit] 四之二、有库树 ${treeShot.file}`)

  // ─── 二、一段对话：工具卡、审批卡、系统提示 ───
  await click(w, { selector: railButton('知识库', '展开右侧边栏'), titleIncludes: '知识库' })
  await ensureRailView(w, '个人空间')
  await w.page.waitForFunction(
    () => {
      const header = document.querySelector('[data-sidebar="left"] > div > :first-child')
      return header?.nextElementSibling?.querySelector('ul li button') != null
    },
    { timeout: WAIT_MS },
  )
  const sessionRow = await w.page.evaluate(clickFirstSessionRow)
  if (!sessionRow.ok) throw new Error(`点不到会话行：${sessionRow.hint}`)
  await w.page.waitForFunction(() => document.querySelector('textarea') !== null, { timeout: WAIT_MS })
  for (const item of fakeChatEvents(sessionId)) {
    await w.page.evaluate(
      (method: string, params: unknown) => {
        const probeWindow = window as Window & { __wemAuditInject?: (method: string, params: unknown) => void }
        if (probeWindow.__wemAuditInject === undefined) throw new Error('页面里没有 WS 探针')
        probeWindow.__wemAuditInject(method, params)
      },
      item.method,
      item.params,
    )
  }
  await w.page.waitForFunction(
    () => document.body.innerText.includes('apply_patch') && document.body.innerText.includes('允许'),
    { timeout: WAIT_MS },
  )
  // 展开两张工具卡：折叠着看不到结果框与 diff 的着色，那两处的对比度也就审不到
  await click(w, { selector: '.chat-tool button', textIncludes: 'read_file' })
  await click(w, { selector: '.chat-tool button', textIncludes: 'apply_patch' })
  await w.page.waitForFunction(() => document.body.innerText.includes('@@ -6,7'), { timeout: WAIT_MS })
  const chatShot = await shoot(w, 'ui-audit-02-chat', '', {
    rows: [SIDEBAR_HEADER, COMPOSE_BAR, TAB_STRIP],
    lists: [LIST_ROW],
  })
  chatShot.focus = await tabWalk(w, 8)
  chatScreen.shots.push(chatShot)
  console.log(`[ui-audit] 二、对话 ${chatShot.file}`)

  // ─── 五、设置对话框（五个面板） ───
  await click(w, { selector: 'button', titleEquals: '设置' })
  await w.page.waitForFunction((selector: string) => document.querySelector(selector) !== null, { timeout: WAIT_MS }, DIALOG)
  const settingsOpened = await w.page.evaluate(probeFocus, DIALOG)
  const panels = [
    { label: '编辑器', shot: 'ui-audit-07-settings-editor' },
    { label: 'Agent', shot: 'ui-audit-08-settings-agent' },
    { label: 'MCP', shot: 'ui-audit-09-settings-mcp' },
    { label: '语音', shot: 'ui-audit-10-settings-audio' },
    { label: '外观', shot: 'ui-audit-11-settings-appearance' },
  ]
  for (const [index, panel] of panels.entries()) {
    if (index > 0) await click(w, { selector: `${DIALOG} nav button`, textEquals: panel.label })
    const shot = await shoot(w, panel.shot, panel.label, { root: DIALOG, lists: [SETTINGS_NAV] })
    if (index === 0) {
      shot.notes.push(
        `弹框打开时焦点在弹框内：${settingsOpened.insideContainer}（落在 ${settingsOpened.active.tag}「${settingsOpened.active.text}」）`,
      )
      shot.focus = await tabWalk(w, 5)
      const afterTabs = await w.page.evaluate(probeFocus, DIALOG)
      shot.notes.push(`Tab 5 次后焦点仍在弹框内：${afterTabs.insideContainer}`)
    }
    settingsScreen.shots.push(shot)
    console.log(`[ui-audit] 五、设置·${panel.label} ${shot.file}`)
  }
  await w.page.keyboard.press('Escape')
  const settingsClosed = await w.page
    .waitForFunction((selector: string) => document.querySelector(selector) === null, { timeout: 5000 }, DIALOG)
    .then(() => true)
    .catch(() => false)
  const afterSettingsEsc = await w.page.evaluate(probeFocus, null)
  const settingsReturned = afterSettingsEsc.active.title === '设置'
  settingsScreen.shots[0]?.notes.push(
    `Esc ${settingsClosed ? '关掉了弹框' : '没能关掉弹框'}；焦点落在 ${afterSettingsEsc.active.tag} title=${afterSettingsEsc.active.title || '（无）'}「${afterSettingsEsc.active.text}」——回到打开它的设置按钮：${afterSettingsEsc.active.title === '设置'}`,
  )
  if (settingsScreen.shots[0] !== undefined) {
    settingsScreen.shots[0].focusReturn = {
      returned: settingsReturned,
      what: `焦点落在 ${afterSettingsEsc.active.tag}「${afterSettingsEsc.active.text || afterSettingsEsc.active.title}」（title=${afterSettingsEsc.active.title || '无'}），没回到打开它的设置按钮`,
      selector: 'button title="设置"（左侧活动栏底部）',
    }
  }

  // ─── 六、命令面板 ───
  await w.page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
  })
  await w.page.keyboard.down('Control')
  await w.page.keyboard.press('KeyK')
  await w.page.keyboard.up('Control')
  await w.page.waitForFunction(
    (selector: string) => document.querySelector(`${selector} input`) !== null,
    { timeout: WAIT_MS },
    PALETTE,
  )
  const paletteOpened = await w.page.evaluate(probeFocus, PALETTE)
  const paletteShot = await shoot(w, 'ui-audit-12-palette', '', { root: `${PALETTE} > div`, lists: [PALETTE_ROW] })
  paletteShot.notes.push(
    `面板打开时焦点在面板内：${paletteOpened.insideContainer}（落在 ${paletteOpened.active.tag}「${paletteOpened.active.text}」）`,
  )
  paletteShot.focus = await tabWalk(w, 5)
  // 输入框自己 ring-0（搜索行是面板主角，环不贴着文字），焦点环画在它的 focus-within 容器上：按严判据另记一站
  paletteShot.focus.push({ step: 101, ...paletteOpened.active, visible: paletteOpened.active.ring })
  paletteShot.notes.push(
    `输入框焦点环（严格判据，环可落在 focus-within 容器上）：${paletteOpened.active.ring ? `有环，落在 ${paletteOpened.active.ringHost}` : '没环'}`,
  )
  const paletteAfterTabs = await w.page.evaluate(probeFocus, PALETTE)
  paletteShot.notes.push(`Tab 5 次后焦点仍在面板内：${paletteAfterTabs.insideContainer}`)
  await w.page.keyboard.press('Escape')
  const paletteClosed = await w.page
    .waitForFunction((selector: string) => document.querySelector(selector) === null, { timeout: 2000 }, PALETTE)
    .then(() => true)
    .catch(() => false)
  if (!paletteClosed) {
    paletteShot.notes.push('Esc 没关掉面板（焦点已经不在面板里，按键到不了面板的 Esc 处理），点遮罩关掉')
    await w.page.evaluate((selector: string) => {
      const backdrop = document.querySelector(selector)
      if (backdrop instanceof HTMLElement) backdrop.click()
    }, PALETTE)
  }
  const afterPaletteEsc = await w.page.evaluate(probeFocus, null)
  const paletteReturned = afterPaletteEsc.active.tag !== 'body' && afterPaletteEsc.active.tag !== ''
  paletteShot.notes.push(
    `关掉之后焦点落在 ${afterPaletteEsc.active.tag}「${afterPaletteEsc.active.text || afterPaletteEsc.active.title}」（${afterPaletteEsc.active.selector}）`,
  )
  paletteShot.focusReturn = {
    returned: paletteReturned,
    what: `焦点落在 ${afterPaletteEsc.active.tag}「${afterPaletteEsc.active.text.slice(0, 20)}」，面板关掉后焦点没人接`,
    selector: '命令面板（Ctrl+K）关闭后焦点应回到面板打开前的元素，而不是 body',
  }
  paletteScreen.shots.push(paletteShot)
  console.log(`[ui-audit] 六、命令面板 ${paletteShot.file}`)
})

for (const screen of screens) {
  screen.problems = screen.shots.flatMap((shot) => deriveProblems(screen.title, shot))
}

const report = renderReport(screens, [
  `时间     ${new Date().toLocaleString('zh-CN', { hour12: false })}`,
  `视口     ${viewportText}`,
  `daemon   ${daemonBin}`,
  `执行     node e2e/ui-audit.ts —— harness 纯浏览器模式（不启 Electron）：isElectron() 为 false，桌面端专属的按钮`,
  `         （打开文件夹…、+ 引用文件）不在画面里；布局不经 preload 持久化，右侧侧边栏每次加载默认收起`,
  `判据     正文对比度 ≥4.5:1；大字（≥24px，或 ≥19px 且 700 粗）≥3:1；`,
  `         一屏中性文字档 ≤3、状态色当文字 ≤2；一屏主操作 ≤1（只数带文字标签的实心按钮）；`,
  `         并排栏按中线对齐（顶差 ≤4px 记 note）；列表项左右 padding 一致`,
  `口径     文字颜色按中性文字层级算（foreground / muted / subtle），实底按钮上的反色字是 on-action 角色不算；`,
  `         状态色（success / warning / danger）当文字另计 ≤2；不属于任何 token 的文字色单独报；`,
  `         左边缘只取块级行的文本起点（p / h1–h6 / li / section…），按钮、链接、行内 code、时间戳等控件内部文本不算；`,
  `         列表行高只量叶子行（镶着嵌套树的 li 不算）；Esc 关掉弹层后焦点没还给触发按钮 = 违规（低）`,
  `硬线     每屏数可见边框的边数（四边框算四条；边框色 alpha 0 的「border-transparent」不算）与只画上下边的分隔线：`,
  `         「线条是最后手段」的度量，单列不进问题榜`,
  `度量     硬线 / 左边缘 / 任意值 / 字号字重 / 列表行高 / 非 token 颜色，过线标 WARN，单列在「度量清单」；`,
  `         上限：左边缘 ≤5 条、任意值 0 处、字号 ≤6 种、字重 ≥400、列表行高 28–44、非 token 颜色 0 处`,
  `主题     每屏量两遍，两遍都由脚本自己钉：先把 <html> 的 data-mode 设成 light 量亮色（截图也在亮色下拍），再设成 dark 量深色；`,
  `         环境（headless Chrome 的系统配色）是深色也不影响——不钉住会两遍量到同一套令牌`,
  `记级     对比度 <3:1 记高、3:1 到门槛之间记中；焦点环看不见记高；两个主操作 / 中性档或状态色超量 / 未归类颜色记中；`,
  `         溢出（含负边距造成的 overflow visible）、焦点没归还、省略号截断与对齐记低`,
  `不算违规 禁用控件的对比度（WCAG 对非活动控件豁免，单列在读数里）、可滚容器、同排里本来就高低不齐的行（按中线对齐）`,
  `排除     内嵌编辑器（Monaco / CodeMirror）子树、屏幕外的元素、看不见的元素（display:none / opacity:0）`,
])
await writeFile(REPORT_FILE, report, 'utf8')
console.log(report)
console.log(`\n[ui-audit] 报告写到 ${REPORT_FILE}；总用时 ${Math.round(performance.now() - t0)} ms`)
