# 文件编辑器

agent 把 `src/config.rs` 改坏了一行，或者你要在它动过的文件上顺手改个配置：桌面端把文件打开、改掉、存回去，并且和 agent 改同一个文件时不互相覆盖。依赖整个工作区的能力（全局搜索、多文件重构、符号跳转、调试、扩展）仍然交给 VSCode。

## 一、文件标签与编辑器

普通代码文件用 **Monaco**（`wem-desktop/src/renderer/src/components/files/monaco.ts` 接线，`components/files/FileEditor.tsx` 是标签内容）；笔记里的代码块仍用 **CodeMirror 6**（`components/editor/blocks/CodeBlock.tsx`、`components/editor/blocks/codeblock/cm6-theme.ts`、`components/editor/blocks/codeblock/cm6-languages.ts`）。一边一套，各管一处：

| 用在哪 | 实现 | 语言与主题 |
|---|---|---|
| 代码文件标签（`.wemd` 之外的全部文本文件） | Monaco，`Editor` / `DiffEditor` | `languageForPath` 按扩展名匹配 Monaco 自带语言，认不出用 `plaintext`；主题 `wem-light` / `wem-dark` 从应用令牌取色 |
| 笔记里的代码块 | CodeMirror 6 | `components/editor/blocks/codeblock/cm6-languages.ts` 的 15 种语言加纯文本；主题 `wemCmTheme` |

Monaco 的接线都在 `components/files/monaco.ts`：

- **本地打包**：`@monaco-editor/react` 的 loader 换成 `monaco-editor` 的 ESM（`loader.config({ monaco })`），不走 CDN。
- **worker**：`editor`、`json`、`css`、`html`、`typescript` 五个 worker 用 Vite 的 `?worker&inline` 内联成 Blob，`MonacoEnvironment.getWorker` 按语言 label 分发。生产窗口从 `file://` 加载，`new Worker('file://…')` 会被 Chromium 拒，Blob 不受这条限制。
- **主题**：`wem-light` / `wem-dark` 模块加载时先定义；`applyMonacoTheme` 在应用主题切换后按当下令牌重新取色并 `setTheme`。令牌是 oklch，用一个 1×1 canvas 读回成 `#rrggbb`，不自己算色彩空间；token 配色沿用 Monaco 自带的 vs / vs-dark。
- **语言**：`languageForPath` 拿扩展名去对 `monaco.languages.getLanguages()` 的 extensions，都不认就是 `plaintext`，没有高亮也开。

`FileEditor` 里编辑器选项：`readOnly` 随锁定状态、minimap 关、`automaticLayout`、字号 13、`renderWhitespace: 'selection'`、`tabSize: 2`；挂载时把 `Ctrl/Cmd+S` 绑到保存，`onDidChangeCursorPosition` 更新底栏的行列。底栏显示路径、行列、`UTF-8`、未保存圆点与保存按钮。

**草稿住在 store**：`stores/fileEditorStore.ts` 按文件路径存一份编辑会话（`baseVersion`、`saved`、`draft`、`saving`、`conflict`、`error`），切标签卸载组件不丢。标签上有未保存圆点；关一个文件标签时若有未保存改动先 `window.confirm` 问一句（`components/shell/PaneView.tsx` 的 `requestClose`），关掉后 `forget` 那份会话。

**只读的情形**（`components/files/fileEditPolicy.ts` 与 `FileEditor`）：

- 二进制（`is_binary`）、被截断（`truncated`，daemon 只给了前一段，存回去会把文件截断）、超过 256 KB 或 4000 行的文件；
- 文件在已打开文件夹之外：读失败的出口给「在工作台打开这个文件夹」与「只读查看」，后者按文件自己的父目录当 `folder` 读、整篇锁定只读（`viewingReadOnly`），可以「恢复」；
- 还没打开文件夹时也走这个出口，显示「还没有打开文件夹」，不猜根目录。

**打开哪个标签由扩展名定**（`components/files/openPathTab.ts`、`api/fileKind.ts`）：`.wemd` 在打开着的知识库里对上文档就开知识库里的笔记标签（`WemEditor`，标签记文档 id 和它属于哪个知识库的根路径，句柄按根从 `workspaceStore` 找）；哪个知识库都对不上就是不在知识库里的单文件，开单文件笔记标签（`WemEditor` 的文件模式：`documents.open_file` 按路径打开、`documents.save_file` 整棵树存回原文件，带版本号，撞 `-32002` 走同一套冲突处理）；其余文本文件一律开代码标签；二进制按扩展名在打开前拦下，不开标签，只给一句说明。

## 二、文件读写协议

代码文件的文件树与内容全部走三条 `fs.*` RPC（`wem-rs/crates/wem-protocol/src/wire/rpc.rs`、`wem-rs/crates/wem-daemon/src/api/methods/fs.rs`）：

```
fs.list   { folder, path, offset?, limit? }
          → DirectoryListingView { entries[], has_more }
          // 一层目录一页，最多 500 条；顺序按名字稳定（大小写归一后按原名破平），翻页不重不漏
          // 条目：path（绝对路径）、is_directory、size_bytes（目录为 null）、modified_at（RFC3339，读不到为 null）

fs.read   { folder, path }
          → FileContentView { path, version, size_bytes, is_binary, content, truncated, returned_bytes }
          // version：完整文件字节的 blake3 十六进制串；截断时也按整份字节算
          // is_binary：content 为空串、returned_bytes 为 0；截断时 content 是前一段，truncated 为 true

fs.write  { folder, path, content, expected_version }
          → FileWriteOutcome { version?, conflict? }
          // 成功：version = 新内容的指纹
          // expected_version 为 null：只许新建；磁盘上已有文件即回 conflict
          // expected_version 与磁盘当前版本不符：回 conflict { current_version, content }（磁盘现状）
          // 写成与冲突都走正常返回；错误码只留给越界、权限与 IO 失败
```

几条现状：

- **版本是内容指纹**：`content_version`（`wem-rs/crates/wem-agent/src/agent/tools/shared/file_facts.rs`）返回 blake3 全摘要的十六进制串；`fs.read` 边读边算，截断的文件版本也对应完整字节，不会因为截断而变。`fs.write` 用同一个函数算磁盘当前版本再比对。
- **冲突不是错误码**：-32002（`VERSION_CONFLICT`）留给知识库的版本冲突（`AppError::VersionConflict`，`api/knowledge.ts` 的 `isStale` 认它）。文件编辑器只看 `FileWriteOutcome.conflict` 是否非空；`api/fs.ts` 把 daemon 省略的可选字段补成显式 `null`。
- **读取上限**：`fs.read` 一次最多 256 KB、4000 行（`READ_MAX_BYTES = 256 * 1024`、`READ_MAX_LINES = 4000`）；`fs.list` 一页最多 500 条（`LIST_MAX_ENTRIES = 500`）。二进制嗅探看开头 8 KB 有没有 NUL，或 UTF-8 解码有没有真非法字节；二进制只给标记，不给正文。
- **路径与权限**：三条方法都先 `resolve_within`（词法判 `..` 与越界 → `canonicalize` → 符号链接展开后再判一次）再 `authorize`，走 `read_file` / `write_file` 工具那同一个权限引擎、同一套规则。没有审批窗口：`Ask` 与 `Deny` 一样按拒绝处理（`wem-rs/crates/wem-agent/src/agent/sessions/session/files.rs` 的 `authorize`）。写一个还不存在的文件时只展开父目录，父目录必须真实存在且在根内。
- **原子写**：`write_atomic`（`wem-rs/crates/wem-agent/src/agent/storage/atomic_write.rs`）在同目录用 `tempfile` 建临时文件、写完 `sync_all` 再 `persist` 成目标；失败时临时文件随 drop 删掉，不留半截。`write_file`、`apply_patch`、`fs.write` 和状态文件的写穿都走它。目标被占用导致 rename 失败的退避重试没做，直接按 IO 错误报。
- **只收 UTF-8 文本**：`fs.write` 的 `content` 是字符串，按 UTF-8 字节落盘；二进制在 `fs.read` 那一步就不给正文。daemon 不做换行与 BOM 归一化，读到的字符原样写回。
- **没有文件监听**：协议里没有 `fs.watch` / `fs.unwatch` / `fs.changed`，也没有 `fs.rename` / `fs.delete`。daemon 当前唯一的递归监视是知识库工作空间的（`wem-rs/crates/wem-daemon/src/knowledge/watch.rs`：`notify` 递归监听，防抖 300ms，整份重扫后发 `document.changed` / `document.deleted`），它不理解任意代码文件。因此编辑器不会知道别人改了磁盘上的文件，冲突只在保存那一步暴露；文件树上也没有重命名 / 删除。

## 三、与 agent 的冲突处理

**两边各记各的，磁盘是唯一裁判；冲突不自动合并，给人三个出口。**

- **agent 侧**：读 / 写的事实贴在工具结果块上（`file.seen` 标签，版本是 blake3 全摘要 `content_version`，与 `fs.read` 的 `version` 同一个函数）。`write_file` / `apply_patch` 前的守卫（`wem-rs/crates/wem-agent/src/agent/tools/shared/edit_guard.rs`）查有效上下文：没读过、读后被外部改过、要改的行没读过，一律拒绝并说明该读什么。判据的细节在 `docs/03-agent-core/05-agent-tools/04-编辑信任.md` 第八节。
- **人这一侧**：编辑器读到文件时记下 `baseVersion`（就是 `fs.read` 的 `version`），保存时作为 `expected_version` 交回。成功后 `baseVersion` 换成新 version；不符就收到 `conflict`（磁盘当前版本与正文）。
- **人存了盘，agent 下一次 `write_file`**：内容变了，agent 读时记的版本对不上，守卫拒绝。这是现有行为。
- **agent 写了盘，编辑器**：没有文件监听，编辑器不会自动知道；下一次保存带着旧的 `baseVersion` 会撞上冲突（没有改动时保存按钮是禁用的，不会悄悄覆盖）。

冲突时编辑器顶部一条横幅（不弹窗），三个出口：

- **对比**：打开 Monaco 的 `DiffEditor`（只读），左边盘上现在的（`conflict.disk`），右边我的草稿（`session.draft`）；「返回编辑」回到编辑视图。
- **保留我的**：以 `conflict.current_version` 作 `expected_version` 再写一次。这中间磁盘又变了就仍是冲突，横幅不消失。
- **用它的**：丢掉我的草稿，重新 `fs.read`（读不到就用 `conflict.disk`），`baseVersion` 换成磁盘那一版。

状态机：

```mermaid
stateDiagram-v2
    [*] --> clean: fs.read，base = version
    clean --> dirty: 用户修改
    dirty --> clean: fs.write 成功，base = 新 version
    dirty --> conflict: 保存回 conflict
    conflict --> clean: 保留我的成功 / 用它的（重读）
    conflict --> conflict: 保留我的时磁盘又变了
```

`fs.write` 之外失败（路径越界、权限、IO）不叫冲突：原因挂在 `session.error`，编辑器顶部一条红字「保存失败：…」。外部改动主动推送 + 干净时静默重读要有 `fs.changed` 才成立，现在没有（见第四节）。

与 wemd 共编草案（`04-content-types-and-capabilities.md` 第四节的 `EditBatch`）的关系：类型不复用，它是知识库的块级操作，代码文件是整文件。草案里那三条规则——agent 的改动直接落地但留痕、人正在编辑时 agent 的操作降级为建议、成批可撤回——都还没做，仍在设计里。

## 四、已落地与待办

**已落地**

- 文件标签：Monaco 编辑器（`FileEditor`）、按文件路径存草稿的 `fileEditorStore`、`Ctrl/Cmd+S` 保存、标签与底栏的未保存标记、关标签先问。
- 协议：`fs.list`（500 条一页）、`fs.read`（带 `version`、截断与二进制标记）、`fs.write`（按版本写，`expected_version = null` 只许新建）；原子写且 `write_file` 共用。
- 冲突：保存回 `conflict` 时显示横幅；Monaco `DiffEditor` 对比；保留我的 / 用它的；成功写回后 `baseVersion` 更新。
- 只读边界：二进制、被截断、超过 256 KB 或 4000 行、打开文件夹之外的文件只读；`.wemd` 能在知识库对上就进知识库里的笔记编辑器，对不上进单文件笔记编辑器（整棵树存回原文件）。
- 单文件 `.wemd`：大纲照常；搜索面板和文档树面板显示「这篇文档不在知识库里」，文档树给「收录到知识库…」（`documents.collect`，也可以把文件从文件树拖到文档树的文件夹上）；收录成功后那个标签换成知识库里的文档标签。单文件里不能插图片（资源只存得进知识库里的文档包）。

**待办（还没做）**

- **文件变更推送**：`fs.watch { folder }` / `fs.unwatch { folder }`（订阅归连接）、通知 `fs.changed { folder, path, kind: 'changed' | 'deleted' }`（按路径防抖）。落地后补「干净时外部改动静默重读、脏时直接进冲突横幅」。daemon 侧可以复用已有的 `notify` 递归 watcher，但要加按路径转发与忽略规则。
- **文件操作**：`fs.rename { folder, from, to }`、`fs.delete { folder, path }`，以及文件树里的重命名 / 删除。
- **编辑手感**：搜索替换面板、minimap（现在关着）、保存时的换行 / BOM 策略。Monaco 自带多光标与列选择，没有另做配置。
- **LSP**：补全、悬停、跳转定义（Monaco 的语言 worker 只做语法，没有接语言服务器）；语义高亮、inlay hints 也没有。
- **与 agent 共编**：agent 改动留痕标出哪几处、人正在编辑时降级为建议、成批撤回。
- **文件树**：现在展开目录才 `fs.list`，没有变更推送。
- **单文件里的图片与嵌入块**：取不到包里的资源（资源按知识库句柄取），要等按路径取资源的接口，或者先把文件收录进知识库；`fs.changed` 落地后单文件也能跟着外部改动重读。

## 五、风险与待定

- **Windows 文件占用**：目标被别的进程占着时 rename 会失败；`write_atomic` 目前没有退避重试，失败按 IO 错误直接报。要不要重试、重试几次未定。
- **大仓库的监听风暴**（`fs.watch` 落地前要定）：递归监视带 `node_modules` 的仓库事件量很大；忽略规则（`.gitignore` 或设置项）放哪未定。
- **CRLF / BOM**：读写都不做归一化；BOM 保留与否取决于编辑器是否保留首个零宽字符，换行按内容走。保存时要不要保留原文件的 CRLF，待定。
- **人的保存要不要过 ask 规则**：现状是 `fs.read` / `fs.write` 都按「Ask 与 Deny 一致拒绝」走，只读预览与保存都没有审批窗口。若要让人的保存过 ask，得在权限门单开口子。
- **LSP 选型**：还没有接语言服务器；接之前先做一次只含跳转定义的探针，再定自写还是引 `monaco-languageclient`。
- **第三期的快照日志**只增不减，要定保留窗口（按会话或按条数）。
