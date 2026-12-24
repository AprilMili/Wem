# 桌面端实施

对应 `02-architecture.md`。这份讲怎么落：代码放哪、四个先定死的契约、每一步改哪些文件、怎么验收。

现状：`wem-desktop` 已经是 Electron 应用（`src/main`、`src/preload`、`src/renderer`，electron-vite + electron-builder），依赖里已有 CodeMirror 与 Monaco。所以这是**演进**，不是新建。

## 一、代码结构

```
wem-desktop/
  src/
    main/
      index.ts        应用入口：单实例锁、窗口、托盘、更新
      supervisor/     daemon 探活、起、盯、收
      ipc/            白名单通道与参数校验
      updater/        更新：替换前停 owned daemon
    preload/
      index.ts        只暴露 ipc 白名单方法，不泄露 ipcRenderer
    renderer/
      src/
        store/        单一状态源，只由事件流写入
        session/      会话列表、会话流、审批与提问、后台任务
        notes/        文档树、wemd 渲染（M1 只读）、编辑层（M2）
        files/        文件树、CodeMirror 预览、diff、深链 VSCode
        terminal/     xterm.js 终端视图与主题（会话在 api/terminal.ts，pty 在主进程 main/terminal.ts）
        settings/     服务商、模型、工具、MCP
        api/          RPC 客户端（连接、重连、订阅续传、错误翻译）
  e2e/                端到端场景
```

依赖方向固定：`renderer/api → 协议类型`，`renderer/* → store`，`main/*` 不认识 renderer 的任何代码。

## 二、四个先定死的契约

### 1. Supervisor API

界面只认这四个，其余都是内部实现：

```ts
type DaemonStatus =
  | { kind: 'connecting' }
  | { kind: 'ready'; version: string; owned: boolean; port: number }
  | { kind: 'version_mismatch'; runningProtocol: number | null; expectedProtocol: number }
  | { kind: 'starting' }
  | { kind: 'failed'; reason: string; logPath: string }
  | { kind: 'stopped' };

interface Supervisor {
  status(): DaemonStatus;
  ensureStarted(): Promise<DaemonStatus>;
  restart(): Promise<DaemonStatus>;
  stop(): Promise<void>;
}
```

规则：

- `ensureStarted` 先探活（读数据根下发现文件 → 握手拿 `protocol_version`），协议版本不符返回 `version_mismatch`（两个数字都带上；对方老到不报协议版本时 `runningProtocol` 为 null），**绝不另起一个**；构建哈希（`version`）只进 `ready` 给人看，两边不同不拒绝——桌面端每改一次代码重编它就变，拿它判兼容会让前端永远连不上；
- 期望的协议版本取生成物 `protocolConstants.ts` 的 `PROTOCOL_VERSION`，与 daemon 同源，不手写数字；
- 只有自己拉起的才 `owned: true`；`stop()` 只停 `owned` 的；
- 崩溃自动重启有上限（30 秒内 3 次），超限转 `failed` 并给出日志路径。

### 2. IPC 通道表

预加载只暴露这张表里的方法，每个方法在主进程侧做参数校验：

| 通道 | 方向 | 用途 |
|---|---|---|
| `daemon.status` | 请求 | 取当前 DaemonStatus |
| `daemon.ensure` | 请求 | 探活或启动 |
| `daemon.restart` | 请求 | 用户点重试 |
| `daemon.onStatus` | 推送 | 状态变化推给界面 |
| `window.toggleMaximize` | 请求 | 标题栏的最大化 / 还原按钮 |
| `window.minimize` | 请求 | 标题栏的最小化按钮 |
| `window.close` | 请求 | 标题栏的关闭按钮（走关窗事件：收进托盘，不是退出） |
| `window.state` | 请求 | 读窗口外观快照（最大化、全屏、macOS 红绿灯让位宽度） |
| `window.onState` | 推送 | 最大化 / 全屏变化推给界面（换按钮图标、全屏时藏标题栏） |
| `window.onTrayToggle` | 推送 | 托盘点击唤出 |
| `menu.popup` | 请求 | 弹汉堡菜单或标题栏右键的窗口菜单（主进程 `Menu.buildFromTemplate`） |
| `menu.onAction` | 推送 | 菜单里界面才能做的动作（新建对话、打开文件夹、设置）推给界面 |
| `dialog.openPath` | 请求 | 选文件/目录（返回路径，不返回内容） |
| `app.ensureDir` | 请求 | 确保目录存在（个人空间路径第一次用之前还没有，daemon 只开已存在的文件夹） |
| `layout.read` | 请求 | 读界面布局（窗格树与标签、右侧边栏、左右活动栏与侧边栏） |
| `layout.write` | 请求 | 写界面布局（原子落盘，去抖） |

不在这张表里的一律拒绝。**没有任何“任意 fs / 任意 spawn”通道**——文件读写与命令执行都走 daemon 的 RPC。

布局与窗口尺寸走主进程的本地配置文件，不放 `localStorage`：主进程要能把两者一起读写，且重启后要能在窗口创建前就用上。

### 3. 贡献点类型

六类，每类同一套形状：声明槽 → 注册项 → 优先级 → 撤销句柄。

```ts
interface Registration { dispose(): void }

// 1) 命令：进命令面板与快捷键
contributes.commands: Array<{ id: string; title: string; keybinding?: string }>

// 2) 面板：作为一个标签，落点由用户拖放决定（右侧最多两个标签区）
contributes.panels: Array<{ slot: 'right' | 'left' | 'bottom'; id: string; title: string; priority?: number }>

// 3) 会话流行内卡片：按消息/工具匹配
contributes.cards: Array<{ match: { kind: 'tool'; name: string } | { kind: 'message'; role: string }; id: string; priority?: number }>

// 4) 状态栏项
contributes.statusBar: Array<{ id: string; alignment: 'left' | 'right'; priority?: number }>

// 5) 文件预览器：按扩展名
contributes.previews: Array<{ extensions: string[]; id: string }>

// 6) 工具：注册进 daemon 的工具池，agent 可调用
contributes.tools: Array<{ name: string; description: string; inputSchema: unknown }>
```

规则（从 DSH 学来的三条）：

- **槽必须先声明**才能注册，未声明的槽直接报错；
- **同优先级冲突报错**并指出占用者，不同优先级是遮蔽关系（低者先渲染、高者覆盖）；
- **注册即 guard**：每个 `register` 返回 `Registration`，插件卸载时逆序 `dispose`，且等使用者先释放。

### 4. 插件 manifest

```jsonc
{
  "id": "vendor.name",
  "name": "显示名",
  "version": "1.2.0",
  "engines": { "wem": ">=0.5 <1.0" },
  "activation": ["onCommand:vendor.name.doThing", "onView:sidebar"],
  "contributes": { /* 见上一节 */ },
  "permissions": ["ui", "read:session", "tool:register", "net"]
}
```

- `engines` 不满足则拒绝安装（不做运行期降级）；
- `activation` 为空表示随界面一起启动；其余惰性激活；
- `permissions` 安装时逐项同意，写进配置；运行时越权调用报错并留痕。

## 三、主进程

**supervisor**：一个可单测的类，构造参数是「发现文件路径」「sidecar 可执行文件路径」「期望版本」三样，因此测试里可以塞假 sidecar（一个占位进程：立刻退出 / 常驻 / 崩溃）。

状态迁移：`stopped → connecting → (ready | version_mismatch | failed)`；`ready → crashed → starting → ready`（上限内）。

**单实例**：`app.requestSingleInstanceLock()`，抢不到就 `app.quit()`，并在 `second-instance` 事件里把已有窗口唤到前台。

**托盘**：菜单只有四项——显示窗口、打开日志目录、重启 daemon（仅 owned）、退出。

**窗口与标题栏**：Windows / Linux `frame: false`，macOS `titleBarStyle: 'hiddenInset'` + `trafficLightPosition`（红绿灯按 36px 的标题栏对齐，让位宽度随 `window.state` 交给界面）。标题栏由界面自绘（`components/shell/TitleBar.tsx`），整条是拖拽区。Windows / Linux 不设应用菜单（`Menu.setApplicationMenu(null)`），File/Edit/View 的入口收进标题栏上的汉堡菜单：重载、开发者工具、全屏的快捷键由主进程在 `before-input-event` 里接，新建对话与设置经 `menu.onAction` 推给界面；标题栏右键由主进程的 `system-context-menu` 弹窗口菜单。macOS 照常设应用菜单（Cmd+Q / Cmd+H / Cmd+W 挂在上面），条目与汉堡同源（`main/menuTemplate.ts`）。

**窗口区**：界面只有一条布局文档（`layout.read/write` 那份 JSON）：`{ pane, right, sidebar, rightSidebarWidth }`。`pane` 是窗格树（节点表 + 根 + 焦点窗格 + 一张全局唯一的标签表，叶子 ≤ 4、`sizes` 和为 1 且每项 ≥ 0.12、一个标签只在一个窗格里），`right` 是右侧边栏的开合与选中，`sidebar` 是左侧边栏的视图、折叠与宽度（视图 = 活动栏选中的功能区：个人空间的对话，或工作台的文件 / 对话），`rightSidebarWidth` 是右侧边栏的宽度。两条活动栏是固定 48px 的图标列，宽度是视觉定死的、不进布局；旧布局里多出来的活动栏宽度键读时忽略。**一条会话一个标签**（id `chat:<会话 id>`，空白对话 `chat:new:…` 建成会话后只填 `sessionId` 与标题、id 不动），所以窗口区能同时开多个会话标签。规则全在 `layout/windowModel.ts` 的纯函数里（拆、并、关、挪、改比例、读取时校验），`windowStore` 只负责把变更落到文档上。没有上下文这回事，标签只有一套；「工作台选的是哪个文件夹、打开过哪些、个人空间路径在哪」由 `stores/folderStore.ts` 管（存 localStorage），换文件夹只影响工作台视图列什么。旧形态（按上下文分套的 `contexts`、分割树、left/right、main/secondary）读到就整份回默认，不迁移。

标签表里 `kind` 有 `chat` / `assistant` / `note` / `code` / `terminal` 五种；`terminalId` 是渲染端终端会话的 id（`api/terminal.ts`）。**终端标签不持久化**：本机进程不跨重载与重启，`serializeLayout` 落盘前按关标签滤掉终端标签，`deserializeLayout` 读到也忽略，`terminalId` 不进布局文档。

**对话状态按会话分片**：`agentStore`（文件夹对话）与 `assistantStore`（全局助手）都是 `chats: Record<分片键, ChatShard>`，分片键是开这条对话的标签 id，每块分片自带 ctx / 模型 / 思考档位 / 成员 / 任务 / 未读（`stores/chat/shard.ts` 的纯函数：`applyShardEvent` 按事件自带的 `session_id` 写进装着那条会话的分片，同一条会话开在两个标签里就两块都写，别的分片原样不动；`patchShard` 换一块不碰其余）。订阅按标签来：标签挂上 `attach`（同一条会话被几个标签挂着有计数，0→1 才 `session.subscribe`，1→0 才退订），卸下 `detach`；断线重连按每块分片重订（续传上就等补发，没续传上按快照重建）；`chatControls`（`stores/chat/controls.ts`）的动作第一个参数都是分片键。

**列表的 stale-while-revalidate（`api/listCache.ts`）**：会话列表、文件树目录（根与展开过的子目录）、知识库文档树上一次的结果存 localStorage（带写入时刻，TTL 5 分钟；`DirectoryListing` 的 `size_bytes` 是 bigint，编解码时转成带标记的字符串对象再还原）。启动或换文件夹时先用缓存立刻画出来；超过 TTL 的淡着显示（`opacity-60` + 提示「缓存，正在刷新」），后台请求回来静默替换并写回缓存。连上 WS 之前发出的请求会被「WS 未连接」拒掉，所以 `wsClient.onOpen`（每次连接打开都通知，含第一次）补拉列表 / 重订会话 / 重开知识库工作空间；`onReconnect` 管断线后的重连。骨架屏只在 150ms 还没数据时才淡入（`hooks/useDelayed.ts`），快的时候什么都不画、不闪。文件树展开过的目录与每个文件夹的滚动位置记在模块级的表里（刷新、切视图回来还在）。

**更新**：`electron-updater` 下载完成后，若 `owned` 则先 `supervisor.stop()` 再替换，替换完重启；若非 `owned`，提示「请先关闭终端里的 Wem」。

**退出**：从托盘退出时，`owned` 的 daemon 先发会话收尾通知，等后台任务落定（上限 30 秒），再停进程；非 `owned` 只断开。

## 四、渲染进程

**store**：一个，只由 `api` 的事件流写入。组件订阅切片，不各自发 RPC。

**session**：会话列表、会话流（复用现有 `stores/chat` 的归约）、审批与提问（就地卡片，不弹全屏遮罩）、后台任务抽屉。

**notes**：文档树来自 daemon 的 knowledge RPC；正文用现有自研渲染器渲染 wemd；M2 才接编辑层。

**files**：文件树来自 daemon 的目录能力与变更监听；预览用 CodeMirror 6（只读 + 小改）；diff 视图按文件列改动；「在 VSCode 打开」走深链。

**settings**：服务商、模型、工具与 MCP，全部读写 daemon 的配置 RPC，客户端不落地。

## 五、M1 验收清单

不是“界面能看”，而是四条可测的：

1. 双击图标 → 3 秒内出窗口；daemon 就绪，或明确显示“版本不符，请重启它”；
2. 已有 daemon（TUI 起的）→ 连上去；从托盘退出后**该 daemon 仍在运行**；
3. 发一句话 → 流式文本出现、工具卡片出现、会话落库；重启应用后完整恢复；
4. 关窗进托盘，后台任务继续跑；从托盘退出时，有任务未落定会给提示而不是静默杀。

这四条各配一条 e2e（放在 `e2e/`），第一条与第四条需要能控制 sidecar 的替身。

## 六、分步实施

**第 1 步：`src/main/supervisor` + 单测**
新建 `src/main/supervisor/{index,discovery,process}.ts`；`discovery` 读发现文件并握手，`process` 管子进程与重启上限。
验收：三个单测通过（假 sidecar：立刻退出、常驻、中途崩溃）。

**第 2 步：`src/preload` 白名单 + `src/main/ipc`**
把现有暴露面收成上表里的通道；主进程侧做参数校验。
验收：渲染进程里 `window.electron` 之外拿不到任何 Node 能力；表外通道调用被拒。

**第 3 步：接上会话**
`renderer/api` 指向 supervisor 给出的地址；会话流接到现有 `stores/chat`；审批与提问就地化。
验收：M1 清单第 3 条通过。

**第 4 步：托盘与退出**
验收：M1 清单第 2、4 条通过。

**第 5 步：笔记只读**
`renderer/notes`：文档树 + wemd 渲染 + 搜索跳转。
验收：打开一篇真实笔记，块结构、代码块、双链显示正确。

**第 6 步：代码文件**
`renderer/files`：文件树、CodeMirror 预览、diff、深链。

**第 7 步（M2）：笔记编辑层**
块级光标、输入、拖拽、撤销；保存走 knowledge RPC。这一块单独排期，风险最高。

**第 8 步（M3）：插件**
`plugin-api` 契约包、插件宿主进程、六类贡献点、审计分级、权限声明；第一版自带两个自写插件（例如 docx 预览器、笔记模板）。

## 七、待定与风险

**待定**：多窗口（第一版规定单窗口）；本地 pty 终端（M4）；插件是否允许互相依赖（第一版只允许依赖内核接口，插件之间通过内核事件总线通信，避免 DSH 那种循环依赖静默死锁）。

**风险**：
- **自研编辑器接编辑态**是最大不确定性，先拿几千块的真实长笔记测帧率，把卡的地方列出来再排期；
- **插件生态冷启动**：没有真实插件时贡献点机制只是开销，M3 必须自带两个插件；
- **大仓库**：文件树与搜索全靠 daemon 索引，索引未就绪时界面要显式提示“正在建立索引”。
