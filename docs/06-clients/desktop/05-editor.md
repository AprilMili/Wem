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

代码与文件树的读写走 `fs.*` RPC（`wem-rs/crates/wem-protocol/src/wire/rpc.rs`、`wem-rs/crates/wem-daemon/src/api/methods/fs.rs`）；新建、改名/移动、删除和变更通知的线上形状见 `docs/02-protocol/02-api-reference.md` 的 `fs.*` 一节：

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
- **改动广播只覆盖经 RPC 的树操作**：`fs.changed { path, kind: 'created'|'renamed'|'deleted', old_path? }` 只报 `fs.create` / `fs.rename` / `fs.delete` 做的改动。daemon 不监听任意代码文件；唯一递归监视是知识库工作空间的（`wem-rs/crates/wem-daemon/src/knowledge/watch.rs`：`notify` 递归监听、防抖 300ms，整份重扫后发 `document.changed` / `document.deleted`）。外部工具（git、别的编辑器）直接改盘不会广播，文件树的刷新钮就是为它留的出口；编辑器内容也不会静默重读，冲突只在保存那一步暴露。

### 文件树

**显示**

文件树与文档树共用 `components/tree/` 的一套行与图标。行固定四区：`[12px 箭头列][16px 图标][名字 ……][悬停动作]`；文件行的箭头列留空，名字仍与文件夹行对齐；缩进每层 16px、不画缩进线，行高 28px。文件夹图标分开着与合上两态；文件按扩展名映射到 lucide 图标，单表在 `components/tree/fileIcon.ts`（`FileCode` 代码、`FileText` 文本与配置、`FileJson`、`FileImage`、`FileArchive`、`FileTerminal`，`.wemd` 用与标签一致的笔记图标，其余 `File`）。名字拆成词干与扩展名：词干 `truncate`、扩展名 `shrink-0`，长文件名不会把 `.md` 截掉。排序让文件夹在前，其余按自然序、忽略大小写（`file2` 在 `file10` 前），两树共用 `components/tree/treeOrder.ts`。三态是悬停 `bg-accent/50`、选中 `bg-accent text-accent-foreground`、键盘焦点走 ring（与 `PaneView` 同一写法，不用 outline）。打开中的代码文件行尾带弱标记，当前激活文件颜色重一点；树头「定位到当前文件」展开它的祖先并滚到可见。头部动作并进标题行：文件树是新建文件 / 新建文件夹 / 刷新 / 全部折叠 / 终端，末位接定位钮；文档树是新建文档 / 新建文件夹 / 刷新 / 全部折叠。文档树文件夹行保留悬停两钮（新建文档 / 删除）。

**操作**

文件树的新建、改名、删除、移动都走 `fs.*`：头部与右键菜单可新建文件 / 文件夹（目标文件夹先展开，在树里插入一行输入框，Enter 提交、Esc 取消、失焦提交；撞名或父目录缺失的错误红字写在行下一行并点名，不弹对话框）、重命名（F2，同样是行内输入框）、删除（进系统回收站，删前一句确认框写明「进回收站」）、复制路径 / 复制相对路径、用系统程序打开（有 preload 桥才出）。文件拖到文件夹行 = `fs.rename` 移入，目标行高亮 ring；同目录、拖到自己或自己的子孙都拒绝。文档树的右键菜单是新建文档 / 新建文件夹 / 重命名 / 删除 / 复制链接：文档删除走 `fs.delete` 进回收站，文件夹删除走 `folders.delete` 且只删空，新建文档与文件夹同样在行内输入；复制链接写 `wem://block/` 加文档根块 id 或文档 id。菜单项标快捷键，Esc 关闭并把焦点还给那一行。文档拖到文件夹换目录保留原有行为。

**键盘**

两树共用 `components/tree/useTreeKeyboard.ts` 与 `treeKeyboard.ts`：焦点始终落在某一行上（roving tabindex，树里只有一行进 Tab 序列）。↑↓ 在可见行间移动，Home / End 到首尾；→ 展开合着的文件夹，已展开则进第一个子项；← 折叠展开着的文件夹，已折叠或文件则回父级；Enter 切换文件夹或打开条目；F2 重命名；Delete 删除；直接输入字母做类型查找（从下一项起按前缀匹配、忽略大小写、绕回开头，停顿 1 秒清空）；行内输入框开着时整棵树的快捷键让位给它，Enter 提交、Esc 取消、失焦提交。

**外部改动**

收到 `fs.changed` 后，包含 `path` 或 `old_path` 的树刷新（与树根同目录或在其内）；文档树同时监听 `document.changed` / `document.deleted`。树先画缓存里的旧列表再换新；WS 重连后根与已展开目录一起刷新。daemon 没有文件监听，git、外部编辑器等不经 RPC 的改动不会广播，靠树头部的刷新钮发现；文档树的折叠状态按知识库根持久化在 `documentFolderFold.ts`，`folders.create` / `fs.create` 之后的新文件夹默认展开。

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

`fs.write` 之外失败（路径越界、权限、IO）不叫冲突：原因挂在 `session.error`，编辑器顶部一条红字「保存失败：…」。`fs.changed` 只广播经 RPC 的树操作，编辑器正文不静默重读；外部工具改盘仍只在保存时撞上冲突。

与 wemd 共编草案（`04-content-types-and-capabilities.md` 第四节的 `EditBatch`）的关系：类型不复用，它是知识库的块级操作，代码文件是整文件。草案里那三条规则——agent 的改动直接落地但留痕、人正在编辑时 agent 的操作降级为建议、成批可撤回——都还没做，仍在设计里。

## 四、已落地与待办

**已落地**

- 文件标签：Monaco 编辑器（`FileEditor`）、按文件路径存草稿的 `fileEditorStore`、`Ctrl/Cmd+S` 保存、标签与底栏的未保存标记、关标签先问。
- 协议：`fs.list`（500 条一页）、`fs.read`（带 `version`、截断与二进制标记）、`fs.write`（按版本写，`expected_version = null` 只许新建）；原子写且 `write_file` 共用。
- 冲突：保存回 `conflict` 时显示横幅；Monaco `DiffEditor` 对比；保留我的 / 用它的；成功写回后 `baseVersion` 更新。
- 只读边界：二进制、被截断、超过 256 KB 或 4000 行、打开文件夹之外的文件只读；`.wemd` 能在知识库对上就进知识库里的笔记编辑器，对不上进单文件笔记编辑器（整棵树存回原文件）。
- 单文件 `.wemd`：大纲照常；搜索面板显示「这篇文档不在知识库里：搜索只搜知识库里的文档」，文档树照常列着全局知识库——知识库就是文件夹，想把它放进去，把文件移进知识库文件夹即可（daemon 监听着根目录，自动索引）。单文件里不能插图片（资源只存得进知识库里的文档包）。
- 查看器：图片（`ImageViewer`）与 PDF（`PdfViewer`），字节走 daemon 的 `GET /file?path=`（见下）。

**待办（还没做）**

- **磁盘监听**：任意代码文件的 `fs.watch` / 按路径防抖的外部改动转发，落地后补「干净时外部改动静默重读、脏时直接进冲突横幅」；现在靠刷新钮发现外部改动。
- **编辑手感**：搜索替换面板、minimap（现在关着）、保存时的换行 / BOM 策略。Monaco 自带多光标与列选择，没有另做配置。
- **LSP**：补全、悬停、跳转定义（Monaco 的语言 worker 只做语法，没有接语言服务器）；语义高亮、inlay hints 也没有。
- **与 agent 共编**：agent 改动留痕标出哪几处、人正在编辑时降级为建议、成批撤回。
- **单文件里的图片与嵌入块**：取不到包里的资源（资源按知识库句柄取），要等按路径取资源的接口，或者先把文件移进知识库文件夹；外部工具改盘要能重读还得等磁盘监听。

## 五、图片与 PDF

### 能开哪些

- **图片**：`png`、`jpg`/`jpeg`、`gif`、`webp`、`svg`、`bmp`、`avif`、`ico`（Chromium 直接能解的，`api/fileKind.ts` 的 `IMAGE_EXTENSIONS`）。SVG 走 `<img>`，内嵌的脚本不执行。
- **PDF**：整本（`pdfjs-dist` 画）。
- **打不开**：其余图片格式（`tif`/`tiff`、`heic`、`psd`、`icns`、`ai`）留在二进制名单里，文件树置灰、点了只给一句「二进制文件，暂不支持预览」（`FileTree` 的文案）；内容坏了或解不了的图片进了查看器给「浏览器不支持此格式，用系统程序打开」（preload 桥没有打开系统程序的通道，不画假按钮）。音视频、压缩包、Office 不在本期。

### 怎么取字节

`GET /file?path=<绝对路径>`（`wem-rs/crates/wem-daemon/src/api/file.rs`，形状与来源闸门写在 `docs/02-protocol/02-api-reference.md`）。渲染端只有 `api/fileUrl.ts` 的 `fileUrl(path)` 一处拼地址；路径策略与权限门和 `fs.read` 同一条：绝对路径、`canonicalize` 展开符号链接、拒绝目录、`read_file` 权限门（Ask 与 Deny 一致拒绝，没有审批窗口）。`ETag: "<mtime>-<len>"` + `Cache-Control: no-cache`，带 `If-None-Match` 回 304；不做 Range（pdfjs 整文件取回来再解析）。

打包版、开发版与浏览器自测台走同一条路：Electron 生产页从 `file://` 加载，fetch 回环地址；纯浏览器模式没有 preload 报端口，`daemonHttpBase()` 退回页面同源，由 vite 的 `/file` 代理（`electron.vite.config.ts`）转到 daemon。聊天与笔记里按路径引用的本地图片块（`components/block/imageSource.ts`）也用这个地址，不再拼 `file://`（那是打包版能显示、开发版与自测台显示不出来的老写法）。

### 分派与加载

`openPathTab` 对图片与 PDF 照旧开**文件标签**（`kind: 'code'` + `filePath`，不改标签模型）；`TabContent` 按 `fileKind(filePath)` 分派：文本进 `FileEditor`（Monaco），图片进 `ImageViewer`，PDF 进 `PdfViewer`。两个查看器用 `React.lazy` 按需加载（不进主包），加载中走骨架屏。

### 图片查看器（`components/files/ImageViewer.tsx`）

- 一个 `<img decoding="async">`，字节从 `/file` 取；尺寸取 `naturalWidth × naturalHeight`，文件大小从 `fs.list` 那一条的 `size_bytes` 取（字节通道只有正文，没有读得到的长度头）。
- 工具条：适应窗口 / 原始大小（100%）/ 缩小 / 放大 / 旋转 90°，图标钮（`IconButton`）；Ctrl（macOS 上 Cmd）+ 滚轮连续缩放，倍率 0.1–16（再小只剩几个像素，再大一个像素铺成 16×16 方块也没有细节）。
- 放大到超出画面后拖拽平移（指针捕获）；透明像素底下垫极淡棋盘格（`--muted`，不写死灰）；暗色主题下工具条走令牌。

### PDF 查看器（`components/files/PdfViewer.tsx`）

- **库**：`pdfjs-dist` 6.5.438（Mozilla，Apache-2.0），直接用 `getDocument` 自己画，不套 `@react-pdf/renderer` 那一层。
- **为什么不用 Electron 自带的 PDF 阅读器**：spike 过两次——`<iframe>` 指向 `/file?path=…pdf`，Electron 42 里带不带 `plugins: true` 都渲染成空白（PDF 扩展页的 `sandboxed_renderer.bundle.js` 执行失败，frame 已创建但页面起不来）；浏览器模式（headless Edge，与 `e2e/ui-audit.ts` 同参数）能画。桌面端是主战场，只能自己用 pdfjs 画，顺带浏览器模式与 Electron 共用一套交互。
- **渲染**：单页渲染——当前页画到 canvas（按 `devicePixelRatio` 放大画布，CSS 尺寸维持布局），页面框白底（由 canvas 画白）加阴影（`shadow-md`），工具条用令牌；翻页、缩放、旋转后重绘；`page.render` / `TextLayer.cancel()` 在换页与卸载时取消。
- **导航与缩放**：上一页 / 下一页 / 页码输入（回车或失焦提交、越界夹到 1..总页数）/ 总页数；适合宽度 / 适合页 / 缩小 / 放大 / 原始大小（100% = 72 dpi 铺到 96 CSS px/in）/ 旋转 90° / 缩略图侧栏；缩放 25%–400%，Ctrl（macOS 上 Cmd）+ 滚轮同上。
- **文本层**：pdfjs 的 `TextLayer` 叠在 canvas 上，可选中复制；样式在 `PdfViewer.css`（按页面框的 `--scale-factor` 排版，选区底色走 `--selection`）。
- **缩略图侧栏**：每页一个按钮，滚进视野才 `getPage` + 渲染（IntersectionObserver）；默认展开，工具条第一个钮开合。
- **CJK 与随包资源**：CMap（169 个 `.bcmap`）、标准字体、wasm 由 Vite 的 `?url` 打进产物，按文件名映射成 `BinaryDataFactory` 交回 worker（`useWorkerFetch: false`，worker 不按 URL 前缀取）；CJK 的预定义 CMap（如 `UniGB-UCS2-H`）与未嵌入的标准字体靠它。ICC 色彩管理（`qcms`）没接——pdfjs 在 worker 里按 `wasmUrl` 前缀同步取它，这里只有带指纹的单文件 URL，缺它只少 ICC 色彩空间（罕见），不影响文字与普通图片。
- **worker**：`pdfjs-dist/build/pdf.worker.min.mjs?worker&inline` 打成 Blob（同 `monaco.ts` 的写法）：生产页从 `file://` 加载，`new Worker('file://…')` 会被 Chromium 拒。整个标签页共用一只 worker，文档 `destroy()` 不终止它。
- **加密 PDF**：`PasswordException` 只给一句「受密码保护，暂不支持」，不做密码框。

## 六、风险与待定

- **Windows 文件占用**：目标被别的进程占着时 rename 会失败；`write_atomic` 目前没有退避重试，失败按 IO 错误直接报。要不要重试、重试几次未定。
- **大仓库的监听风暴**（`fs.watch` 落地前要定）：递归监视带 `node_modules` 的仓库事件量很大；忽略规则（`.gitignore` 或设置项）放哪未定。
- **CRLF / BOM**：读写都不做归一化；BOM 保留与否取决于编辑器是否保留首个零宽字符，换行按内容走。保存时要不要保留原文件的 CRLF，待定。
- **人的保存要不要过 ask 规则**：现状是 `fs.read` / `fs.write` 都按「Ask 与 Deny 一致拒绝」走，只读预览与保存都没有审批窗口。若要让人的保存过 ask，得在权限门单开口子。
- **LSP 选型**：还没有接语言服务器；接之前先做一次只含跳转定义的探针，再定自写还是引 `monaco-languageclient`。
- **第三期的快照日志**只增不减，要定保留窗口（按会话或按条数）。

## 七、右键菜单

**文件标签的面包屑**（`components/files/Breadcrumb.tsx`、`components/files/breadcrumbContextMenu.tsx`）：每一段（工作台名、文件夹、文件名）右键给「复制路径」；文件夹与文件名再给「复制相对路径」（相对工作台文件夹，工作台名那一段就是基准、没有相对路径）。「用系统程序打开」没有 preload 桥，不画。

**代码编辑器**（Monaco）右键菜单是 Monaco 自带的（剪切 / 复制 / 粘贴、命令面板入口等），不另做一套。

**笔记编辑器**（`components/editor/WemEditor.tsx` 与编辑器、对话里的只读块共用的 `components/block/BlockActionLayer.tsx`）：

- 块上右键（`WemEditor.tsx` 的 `blockActions`）：复制（`Ctrl+C`，写成 Markdown）/ 剪切 / 复制块 ID / 复制为副本 / 转换为… / 格式（子菜单）/ 删除（`Del`，`text-danger`）。
- 「格式」子菜单（`components/editor/core/inlineFormat.ts`）只在右键的那一块里有选中的文字时出现：加粗（`Ctrl+B`）/ 斜体（`Ctrl+I`）/ 下划线（`Ctrl+U`）/ 行内代码（`Ctrl+E`）/ 高亮（`Ctrl+Shift+H`）/ 行内公式（`Ctrl+M`）/ 清除格式（`Ctrl+\`）。动作全走 `InlineParser` 的 DOM 原语（不依赖焦点还在可编辑区），菜单项按下时不抢选区（`BlockActionLayer` 的菜单项在 mousedown 上 preventDefault）。
- 不画进菜单的：粘贴（块级粘贴是「贴成行内还是贴成新块」两套语义，`Ctrl+V` 已覆盖）；「转为链接」要先收一个地址，走选区上方的浮动工具条（`InlineToolbar` 的链接弹框）。
