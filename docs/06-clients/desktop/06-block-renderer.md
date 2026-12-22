# 块渲染器

同一段内容在两处画：对话里助手回的表格、代码、公式由 ReactMarkdown 画，笔记里同样的东西由块组件画，两边长得不一样；助手回复本身就是一串块，却存不成笔记。这篇定一个所有地方共用的块渲染器，分两层：下面一层只管把块数据画出来，上面一层管编辑。

## 一、分层

```
BlockView        纯渲染：块数据 + 主题 → DOM。无状态、无副作用、不读 store
     ↑
BlockActionLayer 悬浮动作与右键菜单的壳：淡背景、圆角、按钮、菜单只有这一份，动作由调用方给
     ↑
EditableLayer    选区/拖拽/键盘/命令，包在外面，通过 context 注入
```

```mermaid
flowchart TB
    chat["对话：已结束的助手消息<br/>chatBlocks.tsx 的 blocks 模式"] --> parse["markdownToBlocks<br/>Markdown → 协议块树 BlockNodeView[]"]
    parse --> tree
    editor["笔记编辑器<br/>BlockTreeRenderer"] -->|EditableLayerProvider 注入回调| tree
    tree["BlockTreeView / BlockView<br/>components/block"] --> views["各块类型的实现<br/>views/"]
    actions["BlockActionLayer<br/>悬浮淡背景、右上角按钮、右键菜单"] -->|包着每一块| tree
    chat -->|decorate：复制 Markdown| actions
    editor -->|actions：复制、剪切、转换、删除| actions
    views -->|features.editing| cm["可编辑实现：CodeMirror 代码块、可编辑表格<br/>editor/blocks"]
    views -->|否则| st["静态实现：pre + highlight.js、纯 table、KaTeX"]
    shared["共用：块类型、行内解析、代码高亮、表格源码、公式、图片地址、稳定 id"]
    tree -.-> shared
```

两条调用路径汇到同一个渲染器：对话把助手回复解析成块树交给它；编辑器把文档的块树交给它，同时用 EditableLayer 告诉它改内容时叫谁。

三条硬规则：

1. **渲染层不认识编辑器**。`components/block` 里不 `useEditorSession`、不订阅编辑状态，除主题外不读 store。块数据自带画出来要的一切（正文、属性、子块），编辑层的回调只从 EditableLayer 的上下文来。没有编辑层却要可编辑，渲染器抛错，不悄悄退化成只读。
2. **交互层不改视觉**。EditableLayer 只加属性与事件（选区、拖拽、快捷键、命令），不决定块长什么样；悬浮时的淡背景、角上的按钮、右键菜单是 BlockActionLayer 的事，全仓只有这一份，两边各传各的动作。块长什么样由渲染器和 `editor.css` 决定。
3. **能力由调用方声明**。`<BlockView block features={{ editing, streaming }} />`，渲染器内部按能力选实现。分支是能力驱动，不是「AI 那套 / 编辑器那套」。

规则三的落点：

| 块类型 | `editing: true` | 否则 |
|---|---|---|
| code_block | 编辑器的 CodeBlock（CodeMirror 6，`editor/blocks/CodeBlock.tsx`） | `<pre>` + highlight.js（`views/CodeBlockView.tsx`、`codeHighlight.ts`） |
| table | 编辑器的 TableBlock（每格一个 textarea，`editor/blocks/TableBlock.tsx`） | 纯 `<table>`（`views/TableView.tsx`） |
| paragraph / heading / list / list_item / blockquote | 现在只有静态实现；编辑器里仍走 `useTextBlock` 那套，搬过来是下一步 | `views/` 里的静态实现 |
| math_block | 同一实现：KaTeX，不可点 | `views/MathView.tsx` |
| thematic_break / image / callout / 未知类型 | 同一实现 | `views/` |

## 二、共用清单

同一个事实只留一份，谁都用这些：

- **块类型**：协议的 `BlockNodeView`（`wem-protocol/src/wire/knowledge/tree.rs` → 生成的 `api/generated/BlockNodeView.ts`）。渲染器只认它，不另造一套。
- **Markdown → 块树**：`components/block/markdownToBlocks.ts`，只给对话区用。mdast（CommonMark + GFM + `$$` 公式 + `==高亮==`），只做 mdast → BlockNodeView 的搬运：文本块的正文写回行内 Markdown，表格整张写回 GFM 源码，引用的段落都在子块里（后端不许引用块自己带正文），一段只有一张图时成图片块。解析的副产物留给对话用：每块在原文里的源码（复制）和它所属的顶层块（块级选中归到顶层块）。编辑器的粘贴不走这里：剪贴板的文字发给内核切成块（`blocks.from_markdown`），复制也把块发给内核写成 Markdown（`blocks.to_markdown`），和导入导出共用内核那一份换算；对话里按原文偏移定的块 ID 编辑器不用，粘进文档的块都另发 ID。
- **行内**：`editor/core/inlineMarkdown.ts` 定义行内节点与 HTML 写法，编辑器的 contentEditable 和只读块树都用它，行内样式因此是同一套；链接在编辑器里是带属性的 span，在只读处是 `a`。mdast 的行内节点到行内节点的搬运在 `components/block/inlineNodes.ts`，解析块树时顺手按正文记下每段的行内节点，渲染时同一串文字不再解析一遍。`==高亮==` 的语法用 mdast 生态里现成的 `micromark-extension-mark`，mdast 一侧的进出在 `components/block/markExtension.ts`，渲染成和编辑器同一个 `<mark>`。
- **代码高亮**：静态实现用 `codeHighlight.ts`（highlight.js 常用语言集）；可编辑的代码块在 CodeMirror 里用自己的高亮（`codeblock/cm6-theme.ts`）。
- **表格源码**：`editor/core/tableMarkdown.ts`。拆格子、读对齐、认分隔行只有这一份；粘贴、表格块、只读表格都从它取。
- **公式**：`editor/core/InlineParser.ts` 的 `renderDisplayMath`、`renderMathInElement`，编辑器的公式块和只读的 MathView 共用。
- **图片地址**：`components/block/imageSource.ts` 的 `resolveImageSource(ref, base)`。笔记的 base 是文档包（ref 是资源 ID，向 daemon 取），对话的 base 是工作台文件夹（相对路径按它展开，跑出文件夹的不画）；渲染组件只有一个，画不出来的写明原因。
- **悬浮动作与右键菜单**：`components/block/BlockActionLayer.tsx`。包在一块外面：指针在这块上时淡背景（嵌套只亮最里层）、带图标的动作浮在右上角、右键列出全部动作。动作由调用方给；拖拽、字符级选区、折叠不在这里。它还接块级选中的鼠标事件（`onSelectStart` / `onSelectExtend` / `selected`），只有对话里的只读块给这几个 prop。
- **稳定 id**：`markdownToBlocks.ts`。顶层块的 ID 是它在原文里的偏移（`b<偏移>`），嵌套的用父块 ID 加序号。同一段文字解析多少次都是同一批 ID；流式只在末尾追加，前面的偏移不动，所以只有尾块在变（二期接流式时只给尾块换 key）。

## 三、现在接在哪

- **对话**：`chatBlocks.tsx` 多了一种 `blocks` 模式。`ChatView.tsx` 里流式中的那条还走 ReactMarkdown，落定的（`active` 为假）换成块树渲染：先 `markdownToBlocks`，再 `BlockTreeView`，每块用 `decorate` 包一层 BlockActionLayer，动作只有「复制 Markdown」（解析时切下来的源码）。解析只在文字变了时做一次；折不折行、工作台文件夹从 store 读出来，通过 `BlockThemeProvider` 喂进去。
- **对话里的两种选区并存**（`chatBlocks.tsx` 的 `Blocks` + `agent/blockSelection.ts`），靠手势分：在文字上拖是浏览器自己的字符级选区（能选半个词、双击选词、Ctrl+C 复制文字，高亮和笔记里同一层）；按块左侧浮出的拖柄（落在消息列左边的 16px 内衬里）或 Shift+单击是块级选中，单位是顶层块——单击整块，按住拖动按块扩到指针所在的顶层块，Shift+单击从锚点扩到这块，Ctrl+A 全选，Escape 清掉，嵌套的块归它所属的顶层块。在文字上按下会清掉块级选中，让位给字符级。块级选中时 Ctrl+C 把选中块的源码用空行接起来复制，一块都没选复制整条回复。选中的块用 `.wem-block-selected`，和笔记里选中的块同一个色，比 hover 的淡底色深一档。编辑器不给这几个 prop，它没有拖柄，选区照旧是字符级的。
- **编辑器**：`BlockTreeRenderer` 用 `EditableLayerProvider` 把 readonly、placeholder、onContentChange、onAction 注入下去；`BlockContainer` 的路由把代码块和表格交给 `BlockView`（`features.editing`），内容区本身就是 BlockActionLayer（动作是复制、剪切、复制块 ID、复制为副本、转换为…、删除，原来的 BlockContextMenu 删掉了，hover 的 CSS 也删了）。左侧 gutter 的加号、折叠、拖柄留在 BlockContainer，那是选区与拖拽的事。其余块仍走原来的组件，是下一步。
- **样式**：`editor.css` 里 `.wem-blocks` 与 `.wem-editor-root` 共用同一组排版变量和行内样式；列表标记、表格格子、代码底色这几样在编辑器里靠 `.wem-block-container` 的结构选择器画，只读树输出的是语义标签，用同一组变量对齐。只读树的列表是真正的 `<ul>/<ol>/<li>`，标记由浏览器画（Tailwind 的 preflight 把 list-style 清掉了，`.wem-blocks` 下要回来：圆点各层级统一、数字跟 `<ol start>` 走、颜色和笔记里的标记一样）。列表项的块就是 `li` 本身（`BlockActionLayer as="li"`），标记画在它的盒子外面，块级选中的底色铺在 li 上碰不到标记；缩进放在列表块那一层的左边距上而不是 ul 的 padding 上（padding 会落在底色里，margin 不会），每级 1.65em，嵌套的列表块再缩一级。列表块和列表项的拖柄往左再让一个缩进，不压标记那一栏。外壳默认 `user-select: none`、内容区逐个标回 `text`，那份清单在 `index.css`。

## 四、验收与实测

- **结构对照**：`markdownToBlocks.test.ts` 用二十段样例（标题各级、紧凑与松散列表、嵌套列表、任务列表、有序列表的起始数、带对齐和行内格式的表格、带语言和不带语言的代码、单段与多段引用、分割线、链接与自动链接、只有图的段落）各算一份结构轮廓，和 ReactMarkdown 画出来的 HTML 的轮廓逐项相等。标题层级、列表嵌套、表格行列、代码语言、文字内容都在轮廓里。
- **聊天区的 CodeMirror 数量为 0**：静态代码块是 `<pre>`，不建 EditorView；只有 `features.editing` 才会。
- **渲染器不读 store**：`components/block` 里 grep 不到 `useEditorSession|useWindowStore|useAgentStore`。
- **悬浮与菜单**：对话里落定的回复每块 hover 有淡背景、右上角「复制 Markdown」按钮、右键菜单；嵌套块只亮最里层。按钮落在块的盒子里面（右上角，带一层底色）：放到盒子外面，指针从正文挪过去的路上会先离开这块，hover 一掉按钮就没了。编辑器里 hover 与右键的行为和以前一样，走的是同一层。全仓只有一份 hover 背景（`.wem-block-hover`）和一份浮动按钮（`.wem-block-actions`）。
- **`==高亮==` 与图片**：`==高亮==` 解析成 mark 节点，渲染和编辑器的 `inlineMarkdownToHtml` 输出一样的 `<mark>`；外链、本地绝对路径、相对路径三种图片地址各有用例。
- **两种选区**：`blockSelection.test.ts` 盯住块级选区的算法（锚点到端点之间两头都算、倒着拖一样、复制时空行连接、没选给整条回复）；字符级选区是浏览器自己的，没动。鼠标手势本身没点过（不许启动 GUI）。
- **首帧**：5,019 字（8,679 字节，63 个顶层块，含表格、4 个代码块、公式）的助手回复，Node 里用 `performance.mark` 量，稳态（预热后 20 次平均，三个进程 54.5 / 55.8 / 53.9 ms）：

  | | 解析 | 渲染（SSR） | 合计 |
  |---|---|---|---|
  | BlockView | 16–17 ms | 39 ms | 55 ms |
  | ReactMarkdown（同进程对照） | — | 27 ms | 27 ms |

  解析里 12 ms 是 micromark 过一遍 8.7 KB，其余是把每段写回行内 Markdown；渲染里去掉四个代码块只剩 18 ms，四个代码块单独渲染 2.7 ms（highlight.js 0.9 ms）。SSR 不含 DOM 提交和 KaTeX 挂载，真正的界面数字要在应用里用同一组 mark 量一次。静态渲染比 ReactMarkdown 慢一倍、在 100 ms 预算之内；换来的是结构（块树本身就是 wemd 的块、能力分支、一套视觉），不是速度。流式要另算：5k 字全量重解析在 JS 里 15 ms 一次，二期必须走稳定前缀，不能每帧整段重解析。

## 五、已知的差距

- 编辑器自家的 `++下划线++` mdast 不认，只读树里按原样文字显示（和 `==高亮==` 同一个形状，要的话照 mark 的做法再加一个）。
- 对话里的本地图片走 `file://`：打包版的渲染页从 file:// 加载，能显示；开发版的渲染页是 http 源，Chromium 不许它加载本地资源，显示不出来。要两边都行，得由 daemon 按路径给字节——现在没有这个接口（只有文档包资源的 `/assets`，`fs.read` 对二进制只给标记不给内容）。
- 静态代码块的 token 配色跟着 highlight.js 的主题（github-dark），和 CodeMirror 那套浅色配色不同。等对话去掉 ReactMarkdown 后统一换主题，两条路径同时变。

## 六、下一步

- **二期，流式**：活动消息也走 BlockView，`features.streaming` 让尾块换 key，落定后整段再解析一次；去掉 ReactMarkdown、remark、rehype-highlight 三个依赖。
- **编辑器其余块搬到 BlockView**：文本块的可编辑实现从 `useTextBlock` 搬进渲染器的 editing 分支，斜杠菜单、选区这些通过 EditableLayer 注入；`BlockContainer` 只剩外壳。
- **三期，存成笔记**：现在的单块存法已经拿掉（用户不要）。要存整条回复，先给 `blocks.insert` 加批量，否则 60 个顶层块是 60 次往返。
- **本地图片的协议**：给 daemon 加一条按路径读字节的接口（复用 `fs.read` 的文件夹边界，或者一条 `/files` 路由），`imageSource.ts` 的 `localFileUrl` 换成它，开发版和打包版就都能显示。
