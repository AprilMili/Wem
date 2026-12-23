# 内容类型与能力包

这份定三件事：**AI 看得到你在看什么**（焦点上下文）、**它这一刻能做什么**（能力包）、**新格式怎么插进来**（内容类型 provider）。

三件事共同的要求只有一条：**加一种格式、加一种能力，不改协议、不改内核**。

## 一、为什么需要这三样

用户开着《设计稿》在跟 agent 说话，说「把这段改短点」。它得知道「这段」是哪段——这是焦点上下文。

同一句话，如果用户当前开着的是 `src/main.rs`，它该拿到的工具完全不同——这是能力包。

用户以后还要读 PDF、读 PPT，那些内容既要在界面上渲染，也要能被 AI 读——这是内容类型 provider。

## 二、焦点上下文

客户端知道自己眼前是什么，daemon 不知道。所以它随每一轮输入一起送进去。

```
FocusContext {
  scope:   { workspace, library? }        // 这一轮属于哪个工作区/库
  targets: FocusTarget[]                  // 当前打开的若干目标，按激活顺序
  active:  FocusTarget?                   // 此刻在前台的那个
  selection: {
    kind: 'none' | 'range' | 'items'
    ref?: ContentRef                      // 位置（不透明）
    itemIds?: string[]                    // 块/幻灯片这类离散项
    preview?: string                      // 选中内容的前若干字，供提示词用
  }
  cursor?: ContentRef
  recent:  ContentRef[]                   // 最近改过的位置，供「我刚才改的那处」这类指代
}

FocusTarget {
  kind: 'document' | 'code' | 'terminal' | 'web'    // 只是个粗分类，用于挑能力包
  locator: string                                    // 不透明：daemon 不解释内部结构
  contentKind?: string                               // 内容类型（见第五节），如 "wemd" / "pdf"
  title: string
}

ContentRef {
  locator: string
  range?: { from: string, to?: string }   // 块 id、页码、幻灯片号，语义由 contentKind 定
}
```

三条不变量：

1. **上下文是指针，不是拷贝**。`preview` 只是给提示词的一小段，正文一律由工具读。否则长文档会直接把窗口塞满。
2. **daemon 不许解释 `locator` 与 `range`**。它只会把它们原样传回 provider。这条守住，加格式才不用改协议。
3. **客户端可以缺省**。TUI 没有文档时整段为空，daemon 不能假设它存在。

界面侧要求：焦点上下文**必须可见可摘**——输入框上方常驻一行「设计稿.md · 第 3 节 · 选中 2 块」，点一下能摘掉或换别的。它看到什么永远不是黑箱。

## 三、能力包

能力包 = **预设** + **当下**：

```
CapabilityBundle =
    HarnessConfig      // harness 配置（预设）：这个 agent 能用哪些工具、什么权限、哪个模型
  + FocusContext       // 当下：正在看什么，据此补工具、注入环境事实
  → 出生工具名单（允许 / 拒绝）+ 环境注入
```

```mermaid
flowchart LR
    focus["焦点上下文<br/>（客户端每轮送来）"] --> assemble["装配"]
    harness["harness 配置<br/>（用户配置的预设）"] --> assemble
    assemble --> surface["工具名单<br/>模型这一步看得到什么"]
    assemble --> env["环境事实<br/>注入进 system"]
    assemble --> perm["权限门<br/>规则不变，边界可能收窄"]
```

**核心不变量：焦点只能补，不能越。**

- 焦点能补上「这篇文档的编辑工具」；
- 焦点加不出 harness 配置里被禁的工具；
- 权限规则永远来自 harness 配置与用户设置，焦点只可能让它更窄（比如限定「只能动这一篇」），不可能更宽。

这条不成立，整个权限体系就是摆设。

## 四、共编

人和 AI 改同一篇，三件事：看得见、撤得掉、不打架。

```
EditBatch {
  batch_id: string
  document: string              // locator
  ops: BlockOp[]                // 已有协议：插入/修改/移动/删除
  summary: string               // 一句话说明这批干了什么
  status: 'proposed' | 'accepted' | 'rejected' | 'reverted'
  by: 'agent' | 'user'
}
```

规则：

- **成批**：一次任务里的所有改动是一个 batch，记账、可整批撤回；逐块接受/拒绝是在 batch 内部再细分；
- **默认直接落地但留痕**：`accepted` 直接生效，界面把这一批的块标出来（改了哪几块、谁改的），一次点击整批撤回；
- **冲突按块判**：落地前逐块比对版本（wemd 已有 version），只把冲突的块标出来让人处理，**不整批失败**；
- **人正在某块里打字时**，AI 对那块的操作降级为「建议」，不直接落。

## 五、内容类型：三个端口，各自定义在需要它的那一层

**不要一个接口装四件事。** `view`（人看）住桌面端、`extract`（AI 读）住 daemon，它们是两个进程、两个使用者；塞进同一个接口，实现方就得为用不到的那半付代价。

按依赖倒置切开：

**端口一：`ContentExtractor`——由 daemon 定义，插件实现**

```rust
// core 定义，装配时由组合对象注入（与 Provider / ToolSource 同一套做法）
pub trait ContentExtractor: Send + Sync {
    fn kinds(&self) -> &[&str];        // ["wemd"] / ["pdf"] / ["pptx"]
    fn extract(&self, locator: &str, range: Option<&str>)
        -> Result<ExtractedContent, ExtractError>;
}

pub struct ExtractedContent {
    pub text: String,
    pub structure: Structure,   // Blocks | Pages | Slides | Plain
    pub next: Option<String>,   // 分页续读：这一页之后从哪继续
}
```

**端口二：`ContentView`——由桌面端定义，插件注册**

```ts
registerContentView('pdf', PdfViewer)   // 与工具卡表同构：kind → 组件，未知走兜底卡片
```

**端口三：`FocusSource`——由 core 定义，客户端实现**

core 只需要「此刻焦点是什么」这个事实，谁提供都行（TUI、桌面端、将来的插件面板）。

```rust
pub trait FocusSource: Send + Sync {
    fn focus(&self) -> Option<FocusContext>;
}
```

**三者共享的只有两个词**：`contentKind`（`"wemd"` / `"pdf"` / `"pptx"`）与 `locator`/`range` 的约定。它们进协议，其余都不进。

模型侧永远只看到一个工具：

```
read_document(locator, range?) -> { text, structure, next? }
```

它不知道背后是 wemd 还是 PDF；daemon 按 `contentKind` 找到注册进来的 extractor。这就是「加 PPT 时模型、提示词、工具签名都不用改」的实现方式。

内置一种：`wemd`（编辑器 + `blocks.*`，extractor 也内置）。其余全是插件。

**只做一半也成立**：只让 AI 读 PDF（不给人看）→ 只实现 `ContentExtractor`；只给人看 PPT（AI 不需要读）→ 只注册 `ContentView`。

## 六、加一种格式要做什么

以 PDF 为例：

1. 桌面端注册一个 provider：`kinds: ['.pdf']`，`view` 返回预览组件（Chromium 自带或 pdf.js），`locate` 把「第 3 页」翻成 `range`；
2. daemon 侧注册同一 `kinds`：`extract` 用文本提取库出 `{ text, structure: 'pages', next }`；
3. 结束。协议、工具签名、提示词、界面布局都不动。

**唯一需要约定的是 `range` 的语义**：PDF 用页码，PPT 用幻灯片号，wemd 用块 id——由 `contentKind` 定，daemon 不解释。

## 七、待核（落地前必须先确认）

1. 现有 `HarnessConfig`（`wem-protocol/src/settings/`）有哪些字段，能不能承载工具白名单与权限模式；
2. `blocks.*` 的编辑操作有没有版本号与批次概念，还是每次 op 直接落库；
3. 每年一轮输入现在走哪个方法（`session.send`？），`FocusContext` 挂在哪一层参数上；
4. 桌面端已有的 `contentEditable` 编辑器是否已有「版本冲突」判定，能否复用为共编的冲突粒度；
5. 协议里是否已有 `read_document` 这类通用读取工具，还是只有 wemd 专用方法。
