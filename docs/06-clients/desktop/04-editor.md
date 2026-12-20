# 文件编辑器

agent 刚把 `src/config.rs` 改坏了一行，你要改回去。现在只有两条路：在只读预览里看着，跳去 VSCode 改；或者让 agent 再改一次。两条路都把人从桌面端踢出去。这篇定第三条：在桌面端把文件打开、改掉、存回去，并且和 agent 改同一个文件时不互相覆盖。

《桌面端架构》里「就地小改、大改跳 VSCode」的边界到此作废。新的边界是：**单个文件的编辑做到 VSCode 水平；工作区级的能力（全局搜索、重构、调试、扩展）不进桌面端**，那一半仍然交给 VSCode。

## 一、编辑器底座选型

**结论：留在 CodeMirror 6，不换 Monaco。** 第一、二期要的每一项（多光标、括号匹配、折叠、搜索替换、LSP）CodeMirror 6 都有官方扩展或可写的小客户端。Monaco 的优势（与 VSCode 完全一致的手感、成熟的 LSP 客户端）要用一个量级的包体、一套 worker 配置和第二个编辑器栈去换，不值。

先看现状。桌面端已有一份只读的 CodeMirror 6：`components/file-viewer/CodePreview.tsx` 挂 `EditorView`，主题在 `components/editor/blocks/codeblock/cm6-theme.ts`，十五种语言在 `cm6-languages.ts`，笔记里的代码块用的也是它。要可写，改的是状态扩展：去掉 `EditorState.readOnly.of(true)` 与 `EditorView.editable.of(false)`，接上 `updateListener`。Monaco 在 `package.json` 里（`monaco-editor` 0.55.1 与 `@monaco-editor/react`），但源码里没有任何地方 import 它。

对比（体积是本机 node_modules 的实测，打包后一栏是估算）：

| 维度 | CodeMirror 6 | Monaco 0.55 |
|---|---|---|
| 包体 | 在用的包磁盘约 3.2 MB；打包后估 0.4–0.5 MB | 磁盘 71 MB，`min/vs` 全量 15 MB，`esm/vs/editor` 核心 7 MB；打包后估 2.5–3.5 MB，另有 worker |
| 多光标 | 原生（Alt+点选，`EditorSelection` 多区间） | 原生 |
| 列选择 | `rectangularSelection`（Alt 拖拽）；键盘列选要自绑键位 | 原生（Shift+Alt） |
| 括号匹配、折叠 | `bracketMatching`、`codeFolding`、`foldGutter`，都在 `@codemirror/language`，各一行 | 原生 |
| 搜索替换 | `@codemirror/search`：正则、大小写、全词、全部替换；面板朴素，无替换预览 | 原生，带替换预览、保留大小写 |
| minimap | 社区包 `@replit/codemirror-minimap` | 原生 |
| LSP | 无官方客户端；社区包 `codemirror-languageserver` 成熟度未核；自写薄客户端，补全、悬停、诊断、跳转定义各约百行 | `monaco-languageclient` 成熟，语义高亮、inlay hints 现成 |
| 大文件 | 视口渲染，几 MB 流畅 | 几 MB 以上卡顿，有「大文件模式」 |
| 接入成本 | 已接好，命令式 API 与现有标签容器一致 | Vite 里配 worker、Electron CSP 里放行；`@monaco-editor/react` 默认从 CDN 取 Monaco，离线桌面必须自己打包 |

理由落在三处：

1. **一个编辑器栈。** 笔记代码块、只读预览、可写编辑器共用一套主题、语言包与快捷键。引入 Monaco 就是第二套，两边的行为差异迟早变成「同一个文件在两处长得不一样」。
2. **包体与启动。** 渲染层主包现在约 4.2 MB（`npm run build` 的输出）。Monaco 会让它翻倍，启动时还要起 worker。
3. **第一、二期的功能单子它都有。** 差的两项是 minimap 与现成的 LSP 客户端：前者是社区包，后者是有限的自写工作。

什么时候该换成 Monaco：第二期做 LSP 时，自写客户端两周内做不出补全、悬停、跳转定义三项，或者语义高亮、inlay hints 成了硬需求，就按上表重新评一次。换的代价限定在编辑器组件，协议与冲突处理不受影响。

## 二、文件读写协议

**结论：版本用内容指纹，写带版本，不符拒绝；agent 侧已经有同一套机制，`fs.write` 复用它。**

agent 改文件时已经有一道守卫。`wem-agent/src/agent/tools/shared/file_tracker.rs` 的 `FileReadTracker` 按（agent、归一化路径）记下该 agent 最后一次读或写时的内容指纹，指纹由 `content_hash` 对整段字节算出；`shared/edit_guard.rs` 的 `verify_before_edit` 在 `write_file` 前比对当前指纹，不一致就拒绝并要求先 `read_file`。这道守卫解决的就是「agent 改了、人或别的工具也改了，不能静默覆盖」。桌面端的保存只要站到同一条线上：编辑器记住它读到的指纹，保存时交回，daemon 用同一个函数比对。

为什么不选另外两种版本号：mtime 粒度粗，`touch` 与 `git checkout` 会误报，编辑器原样回写也会刷新它；daemon 自己维护的修订号看不见绕过 daemon 的改动（git、格式化工具、VSCode）。内容指纹只认内容：原样回写不报，绕过 daemon 的改动躲不掉。代价是每次读写多算一遍哈希，源码文件的量级可以忽略。

RPC 形状（命名沿用 `wem-protocol/src/wire/rpc.rs` 的 `fs.*`）：

```
fs.read   { folder, path }
          → FileContent & { version }        // version：内容指纹，字符串，客户端不解释
fs.write  { folder, path, content, expected_version }
          → { version }                      // 成功后的新指纹
          // expected_version 为 null = 只许新建：文件已存在回 -32002
          // 不符：-32002 VERSION_CONFLICT，data 里带 current_version
fs.watch  { folder } / fs.unwatch { folder } // 订阅归连接，与会话订阅同一做法
通知 fs.changed { folder, path, kind: 'changed' | 'deleted' }   // 按路径防抖 300ms
fs.rename { folder, from, to }               // 第二期
fs.delete { folder, path }                   // 第二期
```

几条细节：

- **错误码复用 `VERSION_CONFLICT`**（`wem-protocol/src/wire/jsonrpc.rs`，-32002）。客户端 `api/knowledge.ts` 的 `isStale` 直接认得，「在你读过之后被别人改过了」这句文案对文件同样成立。
- **`content_hash` 要先换成稳定算法再进协议。** 它现在用 `DefaultHasher`，Rust 升级可能换算法，持久化的旧指纹会全部变成「被改过」。指纹一旦出现在线上的 `version` 字段，就必须跨版本稳定：带固定种子的 xxh3 或截断的 sha-256，落地前二选一。
- **原子写**：同目录临时文件加 rename，与 `main/config.ts` 的写法一样，中途崩了不留半截。Windows 上目标被别的进程占着时 rename 会失败，退避重试三次再报错。`write_file` 工具现在直接 `tokio::fs::write`，改走同一个写函数。
- **只收 UTF-8 文本**：`FileContent.encoding` 为 `binary` 的文件只读；超过读取上限的文件只读，因为内容只拿到了前一段，存回去会把文件截断。
- **权限**：路径先过 `resolve_within` 与 `authorize`，与 `fs.read` 同一道门（`wem-agent/src/agent/sessions/session/files.rs`）。待定的一条：人是保存自己的文件，agent 的 ask/deny 规则要不要套在人身上；本篇按「deny 仍然拒，ask 对人放行」写，落地前确认。
- **监听**：daemon 已经在每个打开的工作空间上挂了递归监视（`wem-daemon/src/knowledge/watch.rs`，`notify` 8），但它丢掉事件内容，只做防抖重扫。`fs.watch` 在同一个 watcher 上接第二个出口，按路径转发；知识库那条不动。大仓库的事件风暴见第五节。

## 三、与 agent 的冲突处理

**结论：两边各记各的，磁盘是唯一裁判；冲突不自动合并，给人三个按钮。**

两份记忆：agent 的指纹在 daemon 的 `FileReadTracker`，人的在编辑器的 `base_version`（读到的那个 `version`）。谁写磁盘，谁必须拿自己记的指纹去换；daemon 算当前指纹，对不上就是 -32002。于是两件事自动成立：

- 人存了盘，agent 下一次 `write_file` 被守卫拒绝，要求先重读。这是现有行为，不改。
- agent 写了盘，编辑器收到 `fs.changed`，按下面的状态机处理。

```mermaid
stateDiagram-v2
    [*] --> clean: fs.read，base = version
    clean --> dirty: 用户修改
    clean --> clean: fs.changed 且 version ≠ base，静默重读
    dirty --> conflict: fs.changed，或保存回 -32002
    dirty --> clean: fs.write 成功，base = 新 version
    conflict --> clean: 用它的（重读）
    conflict --> clean: 保留我的（以 current_version 再写一次）
```

界面只有一条横幅，挂在编辑器顶部，不弹窗：

- **对比**：用 `@codemirror/merge`（官方包，新依赖）的统一视图并排显示磁盘版与我的版，改动块可逐个接受或拒绝。
- **保留我的**：以冲突时拿到的 `current_version` 为 `expected_version` 再写一次。这中间文件又变了，仍是 -32002，横幅不消失。
- **用它的**：放弃我的改动，重读。

`apply_patch` 的守卫比 `write_file` 松：内容变了只刷新指纹，由补丁的上下文匹配决定成败（`shared/edit_guard.rs` 的 `refresh_for_patch`）。这个不对称保留，补丁本身就不会盲覆盖。

与 wemd 共编草案（`03-content-types-and-capabilities.md` 第四节的 `EditBatch`）的关系：类型不复用，它是块级操作，代码文件是整文件。三条规则照搬：agent 的改动**直接落地但留痕**，编辑器标出 agent 改了哪几处；**人正在编辑时 agent 的操作降级为建议**，第三期做，靠 daemon 知道「这个文件在某个编辑器里是脏的」；**成批可撤回**，第三期做，一次工具调用就是一批，daemon 落盘前的快照就是撤回的数据。

## 四、分期

**第一期：打开、编辑、保存、冲突提示。** 不做 LSP，不做多光标高级功能。

- 编辑器：`CodePreview` 去掉只读扩展，加 `history`、`closeBrackets`、`bracketMatching`、`codeFolding`；标签上有未保存圆点；关标签有未保存改动时问一句；Ctrl+S 保存。
- 协议：`fs.read` 带 `version`，`fs.write`，`fs.watch`/`fs.unwatch`，通知 `fs.changed`；`content_hash` 换稳定算法；原子写并让 `write_file` 共用。
- 冲突：横幅三个按钮；干净时外部改动静默重读。

验收：

1. 编辑器干净时 agent 改文件，一秒内刷新，没有任何提示。
2. 编辑器有改动时 agent 改同一文件，编辑器内容不变，横幅出现；三个按钮各自落到状态机里的那一条。
3. 版本不符的保存回 -32002，磁盘不被写。
4. 人在编辑器里存盘后，agent 对同一文件的下一次 `write_file` 被守卫拒绝。
5. 二进制、超过读取上限、被截断的文件只读。
6. daemon 单测：不符拒写、null 只许新建、原子写不留临时文件、越界路径拒写。

**第二期：编辑手感与文件操作。** 搜索替换面板（`@codemirror/search`）、多光标与列选择键位、minimap（社区包，先试用）、LSP 三件（补全、悬停、跳转定义，客户端自写）、`fs.rename`/`fs.delete` 与文件树内重命名。验收：对一个 Rust 与一个 TypeScript 项目，补全与跳转定义两秒内响应；重命名后打开着的标签跟着改路径。

**第三期：与 agent 共编。** agent 写盘后，编辑器把这次改动按 diff 块标出，可整次撤回（用 daemon 落盘前的快照）；编辑器脏时向 daemon 登记，agent 对该文件的 `write_file` 降级为「先问用户」；对话里的工具卡与编辑器的改动块互相跳转。验收：agent 改完，用户能在编辑器里看到改了哪几处，一键撤回后文件与改前字节一致。

## 五、风险与待定

- **CodeMirror 6 没有 LSP 客户端。** 社区包 `codemirror-languageserver` 的维护状况未核；自写薄客户端的工作量是估的。第二期开头先做一个只含跳转定义的探针，再定自写还是换底座。
- **大仓库的监听风暴。** 递归监视一个带 `node_modules` 的仓库会产生大量事件。第一期只做按路径防抖，忽略规则（`.gitignore` 或设置项）放第二期。
- **指纹算法的稳定性**（第二节）。`DefaultHasher` 换掉之前，`version` 字段不能上线。
- **Windows 文件占用。** 编辑器写盘时 agent 正读写同一文件，rename 可能失败；退避重试后仍失败要给人可读的错，不原样抛「拒绝访问」。
- **换行与 BOM。** 内容按 UTF-8 文本收发；BOM 保留与否取决于编辑器是否保留首个零宽字符，换行符由内容决定，不做归一化。保存时要不要保留原文件的 CRLF，待定。
- **人的保要不要过 ask 规则**（第二节）。本篇按放行写，落地前确认。
- **Monaco 的两个依赖现在没人用。** 选型定了就删，将来换底座再加回。
- **第三期的快照日志**只增不减，要定保留窗口（按会话或按条数）。
