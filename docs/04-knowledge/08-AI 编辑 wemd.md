# AI 编辑 wemd

你在编辑器里开着「发布前检查」，对右边的 AI 说「把发布那节改成先打标签再打包」。AI 要做的有两件事：先读到这篇文档此刻的样子，再把改动写回去。同一时间你可能在另一段里打字；写完之后，你想一眼看出它动了哪几处，还想把整笔撤掉。

文档是一个 `.wemd` 包，里面的每个块有一个不变的 ID，反链、引用、撤销都认这个 ID。让 AI 拿一段整篇文字再交回一整篇，是行不通的：它读到的不是块，改一个标题就可能把整篇重排；它在原文里换掉一个词，服务端也没法知道是哪一个块变了。

这篇把这条路定下来：AI 读带块锚点的 Markdown，写「旧内容 → 新内容」的补丁；服务端把新内容按现有解析器切成块，按锚点和内容相似度对回原来的块，没变的块 ID 不变，变了的只改内容，新增的才生成新 ID；结果走现有的块操作和类型规则落盘。一条补丁是一个整笔，要么全落要么全不落。一次应用是一个批次，编辑器把它当外部改动对账，高亮变更的块，顶部给一条可撤销的批次提示。AI 怎么知道你在看哪篇、选中哪几块，走现有的用户上下文通道。

## 一、读写用的是两种文字，落到同一棵树

AI 碰文档只有三个工具：`document_read` 读，`document_apply_patch` 写，`document_create` 新建。它们都是普通的 `Tool`，内核的工具系统一行不改。

读到的是一棵树的文字形式：Markdown 加块锚点（第二节）。写回的是补丁：一条补丁分成若干段，每段给一段带锚点的旧 Markdown 和一段新的 Markdown（第三节）。服务端解析新内容成块，按锚点与内容相似度对回原块（第四节），再把这些结果落成现有的四个块操作：插入、更新、移动、删除。每个操作都过 `wem-knowledge/src/editing/ops.rs` 的校验与 `editing/rules.rs` 的规则，和拖拽、粘贴、人工手写走的是同一个门。所以规则只有一份，AI 写进来的树和手写的树不会长得不一样。

整篇 Markdown 只用于新建文档：`document_create` 收一段普通 Markdown，服务端解析成一棵新树，块 ID 全是新的。已经存在的文档不走整篇重写。

## 二、锚点：每块前面一行 HTML 注释

### 长什么样

每个块前面单独一行，只写它的块 ID：

`<!-- id:20261123120002-e4f5g6h -->`

这一行属于紧跟它的那个块。锚点行和别的行一样带所在容器的前缀：列表项里的块有缩进，引用块里的块有 `> `。列表和引用块没有自己的第一行，它们的锚点行就写在第一个子块的锚点行前面，两行从外到内排；提示块有自己的第一行（类型标记那行），锚点行单独在它前面。

另外两种写法没有选。块尾写 `^id`，渲染出来是可见文字，正文里也会撞上，而且凡是块尾是围栏或表格的行就放不进去。行尾写 `<!-- id:… -->`，代码块、表格、图片、分割线都没有干净的地方挂尾巴；模型重写一行的正文时，最先掉的就是行尾。

### 为什么是它

它把每种块类型一视同仁：标题、段落、列表项、代码块、表格、图片、嵌入、分割线、提示块，前面都是一行，没有哪一种要单独的规则。

渲染时它不可见，正文里没有它，也不改变现有 Markdown 的意义。把锚点行去掉，剩下的就是现有的导出格式（`wem-knowledge/src/transform/text.rs` 的 `TextForm::Markdown` 那一套），所以解析只用两步：扫掉锚点行，剩下的交给 `wem-knowledge/src/transform/markdown.rs` 的解析器，再按先序把 ID 贴回块。

对模型来说，它是最省心的规矩：保留这一行就是保留这一块，改内容也留着它，删整块就连行一起删，新写一块就不写锚点行。这比让模型维护一个「块 ID 对应哪一段」的映射可靠得多。

### 一段真实的样例

一篇「发布前检查」。前四行是 `document_read` 加的头，不在文档里；其余是正文的锚点形式：

```
文档 20261123090000-x7y8z9w「发布前检查」
路径 周会/发布前检查.wemd
版本 6bd0a1f2c34d9e7b1a5c…
范围 整篇

<!-- id:20261123120001-a1b2c3d -->
# 发布前检查

<!-- id:20261123120002-e4f5g6h -->
先跑一遍测试，再打标签。

<!-- id:20261123120003-7h8j9k0 -->
> [!TIP]
> 注意
>
> <!-- id:20261123120004-l1m2n3p -->
> 测试依赖本地的数据库。
>
> <!-- id:20261123120005-q4r5s6t -->
> ```rust
> cargo test --workspace
> ```

<!-- id:20261123120006-u7v8w9x -->
## 发布

<!-- id:20261123120007-c4d5e6f -->
<!-- id:20261123120008-f7g8h9i -->
1. 打包
  <!-- id:20261123120009-j0k1l2m -->
  <!-- id:20261123120010-n3p4q5r -->
  1. 检查版本号
<!-- id:20261123120011-s6t7u8v -->
2. 写更新说明

<!-- id:20261123120012-v9w0x1y -->
| 环境 | 命令 |
| --- | --- |
| 本地 | cargo test |

<!-- id:20261123120013-b3k4l5m -->
![架构图](wem://asset/9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)

<!-- id:20261123120014-c6d7e8f -->
[测试那段](wem://block/20261123120004-l1m2n3p)
```

列表的锚点行连成两行：第一行是列表块，第二行是它的第一项。引用块没有自己的行，它的锚点行写在第一个子块前面，也是一样的两行。没有锚点行的块是新块。

### 格式规则

- 锚点里的 ID 和块 ID 同一种写法：十四位时间加一个连字符，再跟七个 `[0-9a-z]`（`wem-knowledge/src/wemd/id.rs` 的 `new_id`）。
- 一行去掉行首的缩进和所在引用层的 `> ` 前缀之后，正好等于 `<!-- id:<ID> -->`，才算锚点行。围栏代码块和 `$$` 公式块里面的行不看，代码里正好有同样一行不会被当成锚点。
- 锚点行属于它后面最近的块。一行上同时开始几个块（列表和它的第一项），锚点行也跟着是连续几行，从外到内一一对应；行数和这一行的块层数对不上，这一段拒掉，说明这个位置的锚点行多了或少了。
- 正文里真的有一行长得和锚点一模一样时，导出把它写成 `\<!-- id:… -->`，解析时去掉这个反斜杠。这是格式里唯一的转义。
- 它是遍历器的第三种文字形式：同一次遍历、同一套容器规则，和给导出用的 Markdown、给检索用的纯文本并列。导出、复制粘贴、搜索看到的文字一个字不变。

## 三、补丁：几段旧内容换成新内容

一条补丁是一个对象，带一个版本号和若干段：

| 键 | 必有 | 是什么 |
|---|---|---|
| `base_version` | 是 | AI 读文档时拿到的版本号 |
| `segments` | 是，至少一段 | 这条补丁要做的改动 |

段有两种，一个段要么是文本段，要么是移动段。

| 段的形状 | 键 | 意思 |
|---|---|---|
| 文本段 | `old` | 带锚点的旧 Markdown；空串表示这一段不加旧内容，是插入 |
| 文本段 | `new` | 新的 Markdown；空串表示删掉 `old` 里的块 |
| 文本段 | `block_id` | 可省。`old` 为空时必须给：新块插在哪个块后面；`old` 不为空时不给 |
| 移动段 | `move` | 要移动的块 ID |
| 移动段 | `to` | 同 `blocks.move` 的 `Position`：`parent`、`after`、`before`，可省，省略的字段含义一样（不给 `parent` 是文档根，不给 `after` 和 `before` 排到最后） |

### 几条规矩

`old` 必须逐字取自 `document_read` 读到的文字，锚点行也在内。段里的每个块都要有锚点行，没有就拒这一段：没有锚点就无从知道它原来是哪一块。

`old` 的顶层块必须是文档里同一个父块下面连续的一段兄弟。它们的子块跟着块走，不用另外列。不是同一个父块、或者中间夹着没列出来的兄弟，拒这一段。

`new` 里保留锚点行的块就是原来的那一块：正文、类型、属性可以变，ID 不变。不写锚点行就是新块，服务端给它新 ID。`old` 里有而 `new` 里没有锚点行的块，是删掉。

`new` 里的锚点只能来自这一段的 `old`。同一个锚点在一段里出现两次、锚点指向别段或者文档里不存在的块，都拒这一段。这样每个段只动自己旧内容里的块，段和段互不重叠，也互不影响。

举一段：把「先跑一遍测试，再打标签。」改成「先跑一遍测试，再打 `v1.2.0` 标签。」，一段就是 `old` 为「锚点行加原句」，`new` 为「同一个锚点行加新句」。原句直接抄，锚点行不动，块 ID 不变。

### 移动

移动用显式的移动段：`move` 说块 ID，`to` 说放到哪里，和 `blocks.move` 同一个 `Position`。块连着子树挪走，ID 不变。

不走「删了再插」：那样块拿到新 ID，指向它的反链、嵌入和引用都会断。块 ID 不变是这个产品的底线，挪一块就得让 ID 跟着块走。文本段里保留块的出现顺序变了，也算移动，ID 一样不变。

### 版本号

`base_version` 是必给字段，但它不是整篇的闸门。服务端不因为它和当前版本对不上就整条拒绝，原因在第五节：你改 A 块、AI 改 B 块，两个改动不该互相挡住。

它有两个用处。一是结果和通知里写明这次改动基于哪一版，撤销批次和界面提示要它。二是冲突说明里能区分「你读之后文档变过，但这一段没变」和「这一段本身被人改过」。

## 四、对块：先核对旧内容，再配新块

补丁落成块操作之前分两步。

### 第一步：核对每一段的旧内容

对每一段文本段：

1. 把 `old` 解析成带 ID 的块森林。
2. 每个顶层块按 ID 在文档里找。找不到，这一段冲突：块已经不在了。
3. 找到了就把它现在的整棵子树按锚点形式渲染出来，和 `old` 里那一段文字逐字比。不一样，这一段冲突：旧内容已经变了。报错时往里找第一处不同的块，点名块的 ID。
4. 顶层块要是同一个父块下面连续的一段兄弟。

所有段先一起核对。哪一段过不了就整条拒绝，其他段也不做（第五节）。都过了才进第二步。

### 第二步：把新内容配到旧块上

对每一段，把 `old` 的块和 `new` 的块配成对：

1. 带锚点的块按锚点和旧块配，认的是同一个 ID。
2. 没锚点的块是兜底：把这一段还没配上的旧块与没锚点的新块按出现顺序一对一配。同类型、而且新旧两段正文的公共前缀加公共后缀不短于旧正文的一半，就算「这一块改了」，保留 ID；配不上就当新块，旧块那边没人配就是删。

这个「一半」是产品口径：公共首尾不到旧正文的一半，读起来不像改了一段，更像另写了一段；这时宁可生成新 ID，也不把旧块的 ID 贴到一段不相干的新文字上。锚点永远优先，相似度只在模型忘了写锚点行时兜底。

配上之后，每对旧块和新块有三种结果：值完全一样，保留，不出操作；自己身上（类型、正文、引用、属性）有变，更新；父块或位置变了，移动。新块没配上就是插入，连着它的新子块一起插，新块和新子块都拿新 ID。旧块没配上就是删，子树一起删。

### 哪些字段跟着新文字走

有些块类型导成 Markdown 是有损的：展示块导成围栏代码，音视频和网页嵌入导成 HTML 标签，图标不在表里的提示块不带类型标记、读回来只是引用块，认不出的类型按叶子原样保留，自定义属性写不出来。为了不让一次无关的读取把块改坏：

- 配上对的旧块，如果旧类型是这些有损类型，类型保持不变，只认正文的改动。
- 属性里 Markdown 写不出来的（`custom-*`、图片说明之外的键）保持原值；写得出来的（标题级别、列表是否有序、列表项是否勾选、代码语言、展示块渲染器）按新文字改。
- 值完全一样的块不出操作，有损类型就更不会被重写。

新块没有这个问题：它就是照新文字解析出来的样子。

### 生成操作

配完以后，每个段得到一份操作计划：先删没配上的旧块，再改更新的块，再插新块，最后把位置变了的块挪到位。操作按顺序调 `editing::ops` 的 `delete`、`update`、`insert_many`、`move_node`，每一步都过 `wemd::validate` 与 `rules::check`。新块进过的位置按目标树算：父块和它前面的兄弟和现在不一样就挪。

整个计划在一棵工作副本树上做。任何一步被拒，整条补丁放弃，文件一个字节不变。

### 哪些情况 ID 保住，哪些保不住

保住：没改的块、改内容改类型改属性的块、移动的块、段内重排的块、只改了不到一半且没写锚点的块。

保不住：删掉再新写的一段（本来就是新块）、没写锚点而且改动超过一半的块。保不住 ID 就说明那一块在数据上是另一块，反链会指到删掉的那一块上，这是数据如实反映事实，不替它圆。

## 五、冲突：整条原子，逐段点名

一条补丁要么全部生效，要么一个块都不动。任何一段的旧内容对不上，整条拒绝，错误里逐段写清楚第几段、哪一块、为什么：

- 第 2 段：块 `…` 的旧内容已经变了。
- 第 3 段：块 `…` 已经不在了。
- 第 1 段：锚点 `…` 不在这一段的旧内容里。
- 第 4 段：旧内容里的块不是一个父块下相邻的兄弟。

为什么不是「其他段照常」：只落一半的补丁比不落更糟。AI 以为整段话都改了，实际上只改了前半；它手里那份旧内容已经和磁盘对不上，下一次重试还是拿着原来的 `old`，永远对不上，只能整篇重读。一次说清哪几段冲突，AI 重读之后整条重发，是唯一自洽的恢复路径。文件层面也一致：半落的补丁要留下一个介于两版之间的文档，谁也不知道该把它算成哪一版。

并发也按段算。工作空间的写入本来就排成一队，核对旧内容和落盘在同一把写锁里，中间不会插进别人的改动。于是：

- 人改了 A 块，AI 的补丁只碰 B 块：AI 的段逐字对上 B，照常落盘，人的 A 块不动。`base_version` 对不上也不拒。
- 人和 AI 都改同一块：人的那一份先存，AI 的段对不上，整条被拒，人写进去的内容留着。AI 重读之后再改。
- 两个 AI 补丁碰不同的块：先后落，各自成功；碰同一块，后到的被拒。

## 六、补丁逻辑只有一份，三个入口

### 端口形状

工具侧的端口定义在 `wem-agent` 的文档工具里，只三个方法。实现由 daemon 用 `wem-knowledge` 写，装配时放进执行资源包，工具经 `ToolContext.capabilities` 取回。

```rust
/// 文档工具对文档能力的要求。工具侧定义；daemon 用 wem-knowledge 实现。
/// 没有实现时三个工具都回「此环境没有文档服务」。
pub trait DocumentEditing: Send + Sync {
    fn read(&self, request: ReadRequest) -> Result<DocumentReading, DocumentError>;
    fn apply(&self, request: ApplyRequest) -> Result<ApplyOutcome, DocumentError>;
    fn find(&self, query: FindQuery) -> Result<Vec<DocumentCandidate>, DocumentError>;
}

pub struct ReadRequest {
    pub session_id: String,        // 解析 current 用：读 daemon 按会话留的文档事实
    pub doc: DocumentRef,          // Current | Id(String) | Query(String)
    pub block_id: Option<String>,  // 只读这一块连子树；不给读整篇
}

pub struct ApplyRequest {
    pub session_id: String,
    pub origin: Origin,            // Agent | Client
    pub target: ApplyTarget,       // 给已有文档打补丁，或者新建一篇
}

pub enum ApplyTarget {
    Patch { doc: DocumentRef, patch: DocumentPatch },
    Create { workspace: Option<String>, folder: String, title: String, markdown: String },
}

pub struct FindQuery {
    pub query: String,             // 标题或路径的一部分
}

pub struct DocumentReading {
    pub doc_id: String,
    pub title: String,
    pub workspace: String,         // 知识库句柄
    pub path: String,              // 工作空间里的相对路径
    pub version: String,
    pub markdown: String,          // 带锚点的 Markdown
}

pub struct ApplyOutcome {
    pub doc_id: String,
    pub version: String,           // 应用后的版本
    pub batch: BatchId,
    pub origin: Origin,
    pub changes: Vec<BlockChange>,
}

pub struct BlockChange {
    pub block_id: String,
    pub kind: ChangeKind,          // Inserted | Updated | Moved | Deleted
}

pub enum DocumentError {
    NoCurrentDocument,             // daemon 没给这个会话留文档
    UnknownDocument(String),
    AmbiguousDocument(Vec<DocumentCandidate>),
    PatchRejected(Vec<SegmentConflict>), // 整条没动，逐段点名
    Invalid(String),               // 树不合规或者规则不答应，整条拒绝
    Internal(String),              // 读包、存盘、索引
}
```

`ApplyOutcome` 里的 `changes` 一条记录一个动作；同一块既改了内容又挪了位置，就出现两条。`changes` 只列真的动了的块，没变的块不在里面。`origin` 说这次是谁做的：`Agent` 是文档工具，`Client` 是界面发起的请求（含撤销）。

### 住在哪里

补丁的数据形状两端各有一份：接口层 `wem-protocol/src/wire/knowledge/documents.rs` 的 `documents.apply_patch` 形状，和工具侧 `wem-agent` 的文档工具参数形状。两边不互相引用，daemon 负责投影。解析、对块、生成操作只有一份，住在文档服务层：

- `wem-knowledge/src/transform/`：锚点形式怎么渲染、怎么剥锚点行把 ID 贴回块（和 `to_markdown`、`from_markdown` 共用同一个解析器）。
- `wem-knowledge/src/editing/patch.rs`：解析补丁、核对旧内容、配块、生成操作计划。它只认识 `DocTree`、`editing::ops` 和 `transform`。
- `wem-knowledge/src/workspace/documents.rs` 的 `Workspace::apply_patch`：打开文档、在工作副本上执行计划、过 `validate` 与 `check`、存盘、重建这一篇的索引。和 `edit` 走同一条四步路。
- `wem-daemon/src/knowledge/use_cases.rs` 的 `Knowledge::apply_patch`：按句柄拿到工作空间，调 `Workspace::apply_patch`，记下批次，发一条带来源与批次的 `KnowledgeEvent::Changed`。
- 两个接口：`documents.apply_patch` 和 `documents.revert_batch` 调同一个用例；agent 的 `document_apply_patch` 经 `DocumentEditing::apply` 调的也是这个用例。三个入口，一份逻辑。

### 四条线怎么验收

- **内核零改动。** 文档工具是普通的 `Tool`，由产品层注册进 `ToolRegistry`，不进 `wem-agent-core` 的循环、注册表或工具 trait。出生名单里的允许名单与拒绝名单照常按名字收窄，写 `document_read` 就能在子 agent 那边把它拔掉；把这三个工具从注册里拿掉，别的工具和 agent 照常。用户上下文也照旧只有 `ide_context` 字符串（第八节），内核的 `UserContext`、`EnvironmentSnapshot` 和文案组件都不加文档字段。没有文档服务时（能力包里的文档端口是 `None`），工具仍然可调，结果是一句「此环境没有文档服务」。
- **依赖方向不反过来。** 工具只认识 `DocumentEditing` 这个端口和补丁的数据形状；`wem-agent` 不引用 `wem-knowledge`。daemon 的实现在 `wem-daemon/src/knowledge/documents.rs`，装配时经 `SessionDeps` 放进 `ToolCapabilities`（`wem-agent/src/agent/tools/tool_capabilities.rs`），随会话的执行资源包（`wem-agent-core/src/agent/runtime/resources.rs` 的 `ExecutionResources`）交给工具。拿走 `wem-knowledge` 的文档能力，工具报「此环境没有文档服务」，知识库的其他测试和界面照常。
- **补丁是数据，不是文案。** 补丁、结果、`changes` 都是 JSON 数据形状，不依赖某一家的报文；将来剥出来挂成 MCP 工具或者资源，不用重写逻辑。现在不做 MCP 暴露。
- **编辑器不认识 AI。** 编辑器只认「带来源与批次的外部改动」：高亮变更块、顶部挂批次条、按批次撤销，这一套不认工具、不认补丁。反方向的信息（人在看哪篇、选中哪几块）走 `ide_context`，也不进补丁。

## 七、给模型的三件工具

### document_read

读一篇文档，或者它里面一个块连子树。参数是 `doc` 和可省的 `block_id`。`doc` 三种写法：`current` 是用户此刻正在看的那篇；文档 ID；标题或路径的一段文字，交给 `find` 解析，唯一命中才读，多篇命中就把候选列回来让模型选。输出是四行头（文档 ID、标题、路径、版本、读的是整篇还是哪一块）加锚点 Markdown。

模型看到的说明：

> Read a Wem document as anchored markdown. Every block starts with an anchor line like `<!-- id:20261123120002-e4f5g6h -->`; the anchor is the block's identity, not content.
>
> **When to use**: before editing a document with `document_apply_patch`, or to answer questions about a document.
>
> **Arguments**: `doc` is `"current"` for the document the user is looking at, a document id from an earlier read or create, or a title/path query that matches exactly one document. `block_id` (optional) reads only that block and its children.
>
> **Output**: document id, title, path, version and the anchored markdown. Keep the anchor lines verbatim when you write a patch: a block keeps its id only if its anchor line is kept.

### document_apply_patch

给一篇已有文档打一条补丁。参数是 `doc` 和 `patch`（第三节的数据形状）。输出有两种。成功：几段已应用，改了哪些块（按插入、改内容、移动、删除分组列出块 ID），新的版本号和批次 ID。被拒：整条没写，逐段列出原因，并告诉模型先重读再整条重发。

模型看到的说明：

> Apply one patch to an existing Wem document. The patch is `{"base_version": "...", "segments": [...]}`. Each segment is a text segment or a move segment.
>
> **Rules**:
> - Read first with `document_read`. Put that version in `base_version`.
> - Text segment `{"old": "...", "new": "...", "block_id": "..."}`: `old` is anchored markdown copied verbatim from what you read, anchor lines included. `new` is the replacement markdown.
> - Keep the anchor line of every block you keep or change. A block written without an anchor line becomes a new block with a new id. Do not invent, duplicate, or edit anchors; an anchor in `new` must come from `old` of the same segment.
> - Delete: put the anchored blocks in `old` and leave `new` empty. Insert: leave `old` empty, set `block_id` to the block to insert after, and write the new markdown with no anchors in `new`.
> - Move segment `{"move": "<block id>", "to": {"parent": "...", "after": "...", "before": "..."}}`: moves one block with its children; ids stay the same. Omitted fields mean the same as in `blocks.move`.
> - The patch is atomic. If any segment's `old` no longer matches, nothing is written; the error names each failed segment. Re-read the document and resend the whole patch.
>
> **Output**: how many segments applied and which blocks changed, or the rejected segments.

### document_create

新建一篇文档。参数是 `folder`、`title`、`markdown`，可省的 `workspace`（哪个知识库；不给就用用户当前文档所在的知识库，没有当前文档就在会话工作台里唯一的那个知识库；零个或多个时让模型点名）。`markdown` 是普通 Markdown，不许带锚点行，块 ID 全是新的。输出新文档的 ID、路径和版本，后面的读和改用它。

模型看到的说明：

> Create a new Wem document from plain markdown. Use this only for a new document; change existing documents with `document_apply_patch`.
>
> **Arguments**: `folder` (folder inside the knowledge base, `""` for the root), `title`, `markdown` (no anchor lines; all block ids are new), optional `workspace` (knowledge base handle; defaults to the knowledge base of the document the user is looking at).
>
> **Output**: the new document's id, path and version.

### 名单

三件工具进默认工具池，归一个内置来源，主 agent 的允许名单是全量，所以默认拿得到。出生名单按名字收窄或排除：子 agent 派发时点名别的工具，或者拒绝名单里写 `document_read`、`document_apply_patch`、`document_create`，它们下一步就不在这份工具清单里。工具清单按步解析，注册和拔掉都不用特判。

`document_move`（给文档改名、挪文件夹）一期不做：那是搬文档，不是改内容，`documents.rename` 已经给界面用；块的移动由补丁的移动段管。要做的时候它是一个薄壳，不是新机制。

## 八、用户上下文：AI 知道你在看哪篇、选中哪几块

当前打开的文档和选中的块走现有的 `ide_context`，和 VS Code 把当前文件与选区写进 `ide_context` 是同一类事实、同一条通道。内核一个字段都不加：`UserContext` 还是只有 `ide_context: Option<String>`，`EnvironmentSnapshot` 与文案组件也不变。内核不认识「文档」，它只把客户端给的上下文文本放进环境段。

桌面端往 `session.update_context` 里放两样：

- `ide_context` 文本里多一段 `<wem_document doc_id="…" title="…" version="…" selected="…" />`，由客户端自己拼，和 VSCode 渲染 `<wem_context source="ide">` 一样。模型看到的就是这一段；它跟着环境快照比，选区变了下一步会注入一条环境更新。
- 同一个请求里带一个可省的字段 `document`（`wem-protocol/src/wire/agent/context.rs` 的 `UserContextView` 加它），形状是 `{ "workspace": "<知识库句柄>", "doc_id": "…", "version": "…", "selected_block_ids": ["…", "…"] }`。daemon 接入 `session.update_context` 时把它按会话留下（只留最近一次），交给内核 `UserContext` 的只有 `ide_context` 字符串。

`version` 可省，是界面手里那一版的版本号。`workspace` 不能省：文档 ID 只在知识库里唯一，同一篇文档被复制进另一个知识库时 ID 一样，没有句柄就不知道人在哪一本里看它。

桌面端在编辑器里做三件事：打开或切到一篇文档、焦点进出编辑器、选区变化时，把当前活动标签那篇文档的句柄、ID、版本和选中的块 ID 重拼这两样，发给当前活动会话；300 毫秒节流，值没变不发；没有打开的编辑器标签时发 `document: null`，`ide_context` 里也不带 `<wem_document>`。选区从 `EditorSelection` 的选区算出块 ID。

`current` 的解析规则：

1. daemon 的文档实现按 `session_id` 读它给这个会话留下的结构化副本（`set_user_context` 时留下的那一份，工具层不碰）。没有，报「现在没有打开的文档，给一个文档 ID 或标题」。
2. 有，就用它的 `workspace` 和 `doc_id` 打开那篇文档。句柄不在了（知识库关了）报「用户打开的知识库已经关了」。
3. `document_apply_patch` 也接受 `current`，但工具说明里让模型用读到或建到的文档 ID；`current` 只给「刚看过就是这篇」的省事路径。
4. 用户此刻看的是不在知识库里的单文件 `.wemd` 时，文档工具一期不支持：报「这篇文档不在知识库里，文档工具只改知识库里的文档」（二期补上，见第十一节）。

## 九、编辑器：只认带来源与批次的改动

### 通知带两样新东西

`document.changed` 的参数（`wem-protocol/src/wire/knowledge/document_change.rs` 的 `DocumentChangeNotification`）加两个可省字段：

- `origin`：`"agent"` 或 `"client"`。带来源的改动一定是 Wem 内部的一次操作；扫描磁盘发现的外部改动不带。
- `batch`：这次改动所属的批次 ID，只有补丁应用（含撤销）才带。

来源和批次从 `KnowledgeEvent::Changed` 一路透传到广播，daemon 不再自己判断什么变了。界面的每个块操作照旧发一条，带 `origin: "client"`，不带 `batch`。

### 对账与高亮

编辑器收到通知，走的还是现有那一套：`createSyncScheduler` 合并同一批通知，`runRemoteSync` 等本地干净（没有待发步、没有打字防抖里的正文、没在拼输入法、标题草稿没改，`canAdoptRemote`），重新打开这一篇，版本不一样才 `adopt`；`adopt` 用 `reconcileTrees` 把新树和手里的旧树合起来，没变的块沿用旧对象。

带 `batch` 的改动，在 `adopt` 时多了两件事：

1. **高亮变更的块。** 拿 `before` 和 `next` 按 ID 比：新出现的是新增，值不一样的是改了，位置变了的是移动。这些块记进一个集合，块组件挂上一个变更标记（样式由编辑器主题给，不挡字、不抢焦点）。光标进到这一块、或者用户自己在这一块里动手，就撤掉它的高亮。
2. **顶部挂批次条。** 文案按来源取：`agent` 是「AI 改了 N 处 · 撤销」，`client` 是「另一个窗口改了 N 处 · 撤销」。N 是这次对账里变更的块数。条子一直挂到用户点了撤销、打开另一篇文档、或者在变更块里自己改了任一处。

AI 的改动就是一次外部改动，和另一个窗口保存没有区别：本地脏就等干净再采纳，拼字中不换树，标题草稿不被覆盖，采纳后本地撤销栈清空（和现在一样，因为手里的树换成了别处那一版）。

### 撤销按批次走同一个用例

撤销不是编辑器本地的时光倒流，是服务端把这一批次的改前块拿出来，拼成一份反向操作，走和补丁同一个应用入口。

补丁成功时，文档服务在内存里留一条批次记录：批次 ID、来源、这一版改前的版本号、改完的版本号、`changes`、以及每个被动过的块的改前子树和它原来的父块与相邻兄弟（被删的块靠这个知道插回哪里）。

批次记录只在内存，关掉知识库或重启 daemon 就丢。这是已知限制：之后的会话里再也不能撤上一次运行里的 AI 批次（文档本身不受影响，人照常可以自己改回去）。一期接受它，不做持久化：批次落盘就要定留多久、谁来清，不清就一直攒；而且它和编辑器自己的撤销栈不是一回事——它是跨端的外部改动批次，按记录里的改前块受同一套并发规则约束，不是本地时光倒流。真需要「关窗之后还能撤」，再单独定保留与清理。

点撤销，编辑器调 `documents.revert_batch`：按批次记录拼出反向计划——这次插入的块删掉，这次改过的块改回改前的字段，这次移动的块移回原位，这次删掉的块带着原来的 ID 和子树插回原处。反向计划过同一个 `apply` 入口：同样先核对当前内容还是这一批次的改后样子，同样走 `editing::ops` 与规则，同样存盘、重建索引、发通知。撤销本身也产生一个新批次（来源 `client`），再点一次撤销就是重做。

批次记录里没有的批次、或者人已经改过其中某一块（当前内容对不上改后样子），撤销被拒，逐块点名。文档不动。撤销不绕开并发规则，它和别的改动一样受「旧内容对不上就拒」约束。

### 接口表

两个新方法，都在 `documents.*` 里，叫法沿用现有文档接口：

| 方法 | 参数 | 返回 |
|---|---|---|
| `documents.apply_patch` | `workspace`，`doc_id`，`patch`，`origin`（可省，缺省 `client`） | 和别的 `documents.*` 改法一样的新树与版本号，另加 `batch`、`origin`、`changes` |
| `documents.revert_batch` | `workspace`，`doc_id`，`batch` | 同上；新的批次，来源 `client` |

这条补丁被拒时的错误文字原样带上逐段原因，错误码沿用 -32602（参数给错了）；批次的旧内容对不上不是版本错，不占 -32002。

## 十、测试清单

写进文档的永远成立的规则各配一条测试；单元测试跟实现文件住，场景测试放 crate 的 `tests/`。

- **锚点往返**：每种块类型各一篇（标题、段落、列表与嵌套列表项、提示块、引用块、代码块、公式块、展示块、表格、分割线、图片、嵌入、文档引用），渲染成锚点 Markdown 再解析，块序列的结构、正文、可表达的属性与原树一致，所有 ID 回来；列表与第一项的连续锚点行、引用块与第一段的连续锚点行都对上。锚点行数比块层数多或少时，这一段报格式错。
- **锚点转义**：正文里真有一行长得像锚点，导出加反斜杠，解析后那一行回到正文里，没有多出一个块。
- **对块**：没变的块不出操作、ID 不变；改正文只产生一次更新、别的块不动；没锚点的新块拿到新 ID 且不与旧 ID 重复；删一块连子树都删，操作是删除；移动段挪块连子树、ID 不变；文本段内重排保留块产生移动、ID 不变；没锚点时不到一半的改动保留 ID、超过一半算新块。
- **有损类型**：展示块、音视频、网页嵌入在补丁里只改正文时类型和写不出来的属性保持原样；值没变的块不出更新。
- **原子性与逐段点名**：一条补丁三段，第二段旧内容对不上时整条被拒，文件逐字节不变，错误点名第二段和那一块；多段同时冲突逐段列出。
- **并发**：人改 A 块之后再应用只碰 B 块的补丁，成功且两处改动都在，`base_version` 不一致也不拒；人都改了同一块时 AI 的整条被拒，人写入的内容还在。
- **ID 稳定与反链**：AI 改内容、改类型、移动块之后，索引里指向这个块的引用和反链还在，块 ID 没变；删掉再插的一段拿到新 ID。
- **端口与装配**：能力包里没有文档实现时，三个工具都成功返回一条「此环境没有文档服务」的结果（不是崩、不是错误码）；从工具注册里拿掉这三件，别的工具照常工作；出生名单点名 `document_read` 之后下一步清单里没有它。
- **用户上下文**：`session.update_context` 的 `ide_context` 文本把 `<wem_document …>` 带进下一次组装的环境段，选区变化注入环境更新，内核的 `UserContext` 与 `EnvironmentSnapshot` 形状不变；daemon 按会话留的结构化副本存在时 `current` 解析成那一篇，缺失时报「现在没有打开的文档」，句柄关掉时报「知识库已经关了」；标题查询多篇命中时回候选、不猜。
- **编辑器**：带批次的 `document.changed` 到达，本地干净时对账并高亮变更块、顶部出现「AI 改了 N 处 · 撤销」；本地脏或正在拼输入法时不换树，干净后补上；点撤销调 `revert_batch`，文档回到改前，再撤一次回到改后；人先改过同一块时撤销被拒并说明，文档不动；扫描磁盘发现的外部改动不带批次，不弹条、不高亮。
- **接口**：`documents.apply_patch`、`documents.revert_batch` 的成功与每种拒绝都有一条从 WS 入口进的用例，和现有方法表的路由测试一起遍历。

## 十一、分期

### 一期：直接落，改了高亮，按批次撤

范围就是前面各节：锚点 Markdown 的渲染与解析、补丁与对块、原子拒绝与逐段点名、`Workspace::apply_patch`、批次记录与反向计划、`documents.apply_patch` 与 `documents.revert_batch`、`document.changed` 的来源与批次、编辑器的变更高亮与批次条与撤销、`ide_context` 里的文档文本与 daemon 按会话留的结构化副本、桌面端节流上报、`DocumentEditing` 端口与三件工具。

验收：让 AI 改一篇文档的第二段，同时人改第一段，两边都改得成；人和 AI 同时改同一段，AI 整条被拒并重读，人的内容不动；AI 移动一个被别处引用的块，反链还指着它；点顶部撤销，文档回到 AI 动手之前；没有文档服务的环境里调工具，得到「此环境没有文档服务」；把三件工具从工具池里拔掉，其他工具和界面照常。

### 二期：人在看时转成建议、单文件文档

桌面端检测这篇文档正被人开着、而且焦点在编辑器里时，补丁不直接落树：服务端照常核对旧内容、算出操作计划，把它存成这篇文档的待处理修订；编辑器把这些修订画成建议块，人可以逐条接受或拒绝，也可以整体接受或整体拒绝。接受时走同一个应用入口（受同一套「旧内容对不上就拒」约束），拒绝就丢掉。这一期只写方向，不在一期预做结构：一期不把工具结果做成两套，不提前留「建议」的数据形状，到二期再从操作计划这一层接。

同一期补单文件 `.wemd` 的文档工具：不在知识库里的文档走同一套补丁引擎，存取改经 `wem-knowledge/src/standalone.rs` 的 `open` 与 `save`（按路径打开、带版本存回原文件，不查索引），`current` 在用户看的是单文件时也解析成那一个文件。补丁逻辑不另写一份，单文件少的只是索引那一步。

### 不做

- MCP 暴露补丁或文档工具。数据形状是按数据设计的，将来要挂不用改逻辑，现在不做。
- `document_move`：文档改名、换文件夹留给界面。
- 全文搜索工具：`find` 只按标题和路径找文档，搜索留给已有的界面和检索接口。

回到开头那个场景。AI 先读，拿到的是带锚点的 Markdown；它把「发布」那一节改成新的文字，锚点行跟着段落走；服务端一段一段核对旧内容，对上的改，多出来的生成新 ID，对不上的整条不落并点名第几段。落盘后是一个批次，编辑器在本地干净时换成新树，把那几块标出来，顶上挂着「AI 改了 N 处 · 撤销」。你点撤销，服务端拿这一批的改前块拼出反向操作，从同一个入口撤回去；要是你先改过其中一块，撤销会说这一块对不上，文档不动。