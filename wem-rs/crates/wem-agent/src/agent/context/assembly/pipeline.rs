//! 组装管线 — 每个 Step 前处理有状态和异步的准备工作
//!
//! 顺序：⓪ Step 边界应用（后台压缩就绪结果）
//!      ① 采集环境、加载说明书、组装 System
//!      ② 纯组装有序 ContextEntry，并对完整输入做预算预判
//!      ③ 每圈组装完先记计量再问决策（decide）：机械折叠 / 摘要 / 收工 / 压不进
//!        四选一，按返回值执行；阈值、范围与装不装得下都在决策里，这里不写条件
//!      ④ 压缩效果记录（仍贴压缩线 = 压不动；压不进的那一步也记）
//!
//! MessageView 保存有效消息；pipeline 与内核的 request_composer 产出冻结的 ModelContext；
//! Provider 客户端只消费这份冻结产物。

use std::sync::Arc;

use crate::agent::runtime::{
    AssembleRequest, Assembled, AssemblyMode, CompactionReason, ContextOverflow, ContextReport,
    ModelContext, OverflowCause, PromptText, ReportInput, SystemSource, UsageSamples, UserContext,
};
use wem_agent_core::agent::context::{CompositionInput, compose};
use wem_agent_core::agent::tools::AgentToolSet;

use super::super::compaction::compact::{self, SummaryRequest};
use super::super::compaction::decide::{self, CompactStep, SummaryMode};
use super::super::manager::{ContextState, EnvironmentDelta};
use super::environment::collect_environment;

/// 首段的输入（预览与组装共用同一份形状）
struct HeadInput<'a> {
    working_dir: &'a std::path::Path,
    user_context: &'a UserContext,
    system_prompt_override: Option<&'a str>,
    /// 环境层开关：上下文管理器的配置（不随请求走）
    include_environment: bool,
    /// 子 agent 占用摘要（环境块的一行）
    roster: &'a str,
    /// 免打扰开关（环境块的一行）：与名册一样来自请求
    permission_bypass: bool,
}

/// 首段的两处差异，显式传，不藏在 if preview 里
enum HeadMode {
    /// 预览：只算 delta，不提交环境基线、不冻结指南（只读）
    Preview,
    /// 组装：提交环境基线并冻结指南。compacted = 本步刚压过，前缀允许重建，
    /// 指南先刷新成最新工具集
    Assemble { compacted: bool },
}

/// 首段的产物：环境段、这次现场变化要注入的那一条（如有）、这一步的工具表与
/// 拼好的 system。压缩循环只在组装侧继续，首段本身两边完全同一条路
struct Head {
    environment_section: String,
    runtime_update: Option<String>,
    tool_set: Arc<AgentToolSet>,
    system: String,
}

async fn build_head(
    cm: &mut ContextState,
    tools: &Arc<AgentToolSet>,
    input: HeadInput<'_>,
    mode: HeadMode,
) -> Head {
    let mut environment_section = String::new();
    let mut runtime_update: Option<String> = None;
    let (commit_environment, freeze_guide_tools, refresh_guide_first) = match mode {
        HeadMode::Preview => (false, false, false),
        HeadMode::Assemble { compacted } => (true, true, compacted),
    };
    if input.include_environment {
        let env = collect_environment(
            cm.probe(),
            input.working_dir,
            input.user_context,
            input.roster.to_string(),
            input.permission_bypass,
        )
        .await;
        let delta = if commit_environment {
            cm.observe_environment(&env)
        } else {
            cm.environment_delta_for_preview(&env)
        };
        match delta {
            EnvironmentDelta::First => {
                environment_section = format!(
                    "\n\n{}",
                    cm.prompt()
                        .text(PromptText::EnvironmentBlock { snapshot: &env })
                );
            }
            EnvironmentDelta::Changed(update) => {
                runtime_update = Some(update);
            }
            EnvironmentDelta::Unchanged => {}
        }
    }

    // system：静态模板（override 或默认结构）+ 文件夹说明书 + 初始环境段。
    // 工具表是循环算好随请求进来的这一步工具集，这里不认识注册表、不再解析
    let tool_set = Arc::clone(tools);
    if refresh_guide_first {
        cm.refresh_guide_tools(&tool_set);
    }
    let guide_tools = if freeze_guide_tools {
        cm.guide_tools(&tool_set)
    } else {
        cm.frozen_guide_tools()
            .cloned()
            .unwrap_or_else(|| tool_set.as_ref().clone())
    };
    let system = assemble_system(
        cm,
        &guide_tools,
        input.working_dir,
        input.system_prompt_override,
    )
    .await;
    Head {
        environment_section,
        runtime_update,
        tool_set,
        system,
    }
}

/// system 只在这里组装：首段与「压缩后刷新」共用同一条路
async fn assemble_system(
    cm: &mut ContextState,
    guide_tools: &AgentToolSet,
    working_dir: &std::path::Path,
    system_prompt_override: Option<&str>,
) -> String {
    // 说明书首个 step 加载一次（cm 内缓存），之后零 IO
    let folder_doc = cm.folder_doc(working_dir).await.to_string();
    super::system::assemble(
        guide_tools,
        working_dir,
        system_prompt_override,
        &folder_doc,
        cm.prompt().as_ref(),
    )
}

/// 一步的组装（Step 与 Preview 两个模式）与随之而来的报告。报告从账本与计量拼：
/// 占用与 usage() 同一个出口，分段按组装产物走一遍
pub(crate) async fn assemble(
    cm: &mut ContextState,
    req: AssembleRequest,
    mode: AssemblyMode,
) -> Result<Assembled, String> {
    let AssembleRequest {
        step,
        working_dir,
        model,
        system_prompt_override,
        context_budget_tokens,
        user_context,
        roster_summary,
        tools,
        permission_bypass,
    } = req;

    let include_environment = cm.config().include_environment;
    let head_input = || HeadInput {
        working_dir: &working_dir,
        user_context: &user_context,
        system_prompt_override: system_prompt_override.as_deref(),
        include_environment,
        roster: &roster_summary,
        permission_bypass,
    };
    let system_source = || {
        if system_prompt_override.is_some() {
            SystemSource::Override
        } else {
            SystemSource::Default
        }
    };

    // Preview 不调模型：接口只在 Step 的同步压缩里用，由模式带着进来
    let AssemblyMode::Step { api } = mode else {
        // 预览只读：不消费待应用的压缩结果、不提交环境基线、不冻结指南、不走压缩
        // 循环。组合产物一并交回：session.context_view 的条目正文从它来
        let head = build_head(cm, &tools, head_input(), HeadMode::Preview).await;
        let context = compose_current(
            cm,
            head.runtime_update.as_deref(),
            &head.system,
            &head.environment_section,
            &head.tool_set,
            context_budget_tokens,
        );
        let usage = cm.preview_usage(&context, context_budget_tokens);
        let report = report_of(cm, None, &usage, &context, system_source(), Vec::new());
        return Ok(Assembled {
            context: Some(context),
            report,
        });
    };

    // 额度每步随请求进来：记下本步的，压缩判据与计量读的是这一份。
    // 上下文额度变了压缩线与热区跟着变
    cm.observe_budget(context_budget_tokens);
    // 模型切换后，旧摘要基于的是另一套运行配置，不能进入本 Step。
    // 必须在消费 pending 之前比较，否则刚切换后的第一个 Step 会误应用旧结果。
    cm.observe_model(&model);

    // ── ⓪ step 边界应用：后台压缩的就绪结果 ──────────────────────
    // 摘要完成于任意时刻，但落 boundary + 折叠必须等配对完整的安全边界
    // （step 开始处：工具结果全就位后）——这就是「无感替换」的应用点。
    // 过期结果（快照后发生过其他折叠）由 apply_compact 在写消息记录之前拦下，只记日志
    let mut compacted = false;
    if let Some(fold) = cm.take_pending_compact() {
        compacted = cm.apply_compact(fold, CompactionReason::OverLine).await?;
    }

    // ── ①② 环境层 + 注入区 + system：与预览同一条首段 ───────────

    let head = build_head(cm, &tools, head_input(), HeadMode::Assemble { compacted }).await;
    let environment_section = head.environment_section;
    let runtime_update = head.runtime_update;
    let tool_set = head.tool_set;
    let mut system = head.system;
    // 摘要请求现算现用：复用「当前」system + 工具定义的前缀（缓存按前缀
    // 比对）——同步压缩成功会重建前缀，冻结在循环前的请求命不中新前缀，
    // 同一段历史就要全价重算
    let summary_request = |system: &str, keep_tail_messages: usize| SummaryRequest {
        system: system.to_string(),
        tools: tool_set.defs().to_vec(),
        keep_tail_messages,
    };
    // ── ③ 压缩：过线就压，压不进就停手 ──────────────────────────
    // 两件事各收一处：占了多少只有 ContextUsage::used 一个出口（每圈重新组装后
    // 从那里读回来），要不要压只有 decide 一个判据（压缩线、热区、窗口一半、
    // 范围与手段都在 compaction 里）。这里只按返回值执行，不再自己写条件——
    // 包括「装不装得下」：越过预算只有 decide 一处画，装不下时它只给 Blocking
    // （当场压一次）或 Unfit（压不成），两种都不会走到发送那一步
    let mut attempted = decide::Attempted::default();
    let (composition, failure) = loop {
        let composition = compose_current(
            cm,
            runtime_update.as_deref(),
            &system,
            &environment_section,
            &tool_set,
            cm.context_budget_tokens(),
        );
        // 先记再读：读回来的占用描述的就是刚组装好的这份视图
        let used = cm.reestimate(&composition);
        let budget = cm.context_budget_tokens();
        let step = decide::decide(decide::View {
            used,
            budget,
            config: cm.config(),
            messages: cm.messages(),
            attempted,
            summary_gate: cm.summary_gate(),
            prompt: cm.prompt().as_ref(),
        });
        match step {
            CompactStep::Stop(reason) => {
                reason.trace(used, budget);
                break (composition, None);
            }
            // 机械摘要够小就固化它：写一条压缩消息 + 边界，视图随之折叠
            CompactStep::Mechanical(fold) => {
                tracing::info!(
                    folded_bytes = fold.folded_bytes,
                    replaced = fold.replaced,
                    after_tokens = fold.after_tokens,
                    "机械压缩：丢弃工具输出与推理，保留对话正文"
                );
                // 本步期间视图不会被别人折叠：后台结果只经 pending 在 ⓪ 落地
                if !cm
                    .apply_compact(fold.into_fold(), CompactionReason::OverLine)
                    .await?
                {
                    tracing::warn!("机械压缩结果已过期，本次组装放弃压缩");
                    break (composition, None);
                }
                compacted = true;
                attempted.folded = true;
                continue;
            }
            // 装得下窗口：挂后台摘要，本步照发，结果下一个 step 边界接上
            CompactStep::Summary {
                keep_tail_messages,
                mode: SummaryMode::Background,
            } => {
                cm.request_summary(summary_request(&system, keep_tail_messages));
                break (composition, None);
            }
            CompactStep::Summary {
                keep_tail_messages,
                mode: SummaryMode::Blocking,
            } => {
                let request = summary_request(&system, keep_tail_messages);
                // 组装本来就持有管理器的锁：快照、摘要、提交在同一段里，不存在过期。
                // 也不在这里推代际——落账时 apply_compact 自己推，提前推会把压不动
                // 计数清零，连续超窗的会话就永远撞不到 compact_max_retries
                let fold = match compact::summarize(
                    cm.messages(),
                    &request,
                    api.as_ref(),
                    cm.prompt().as_ref(),
                )
                .await
                {
                    Ok(fold) => fold,
                    Err(error) => {
                        // Blocking 这一档只在不装得下时来，所以摘要没做成就是
                        // 「这一步压不成」：不发送，把失败原因带出去
                        tracing::warn!(used, budget, %error, "上下文装不下且摘要失败：不发送请求");
                        break (
                            composition,
                            Some(overflow_message(
                                cm,
                                used,
                                budget,
                                OverflowCause::SummaryFailed { error },
                            )),
                        );
                    }
                };
                // 同上：这一次提交落不了地，就没有第二次压的机会（再压只是把刚写好
                // 的摘要又折一遍），照样算压不成
                match cm.apply_compact(fold, CompactionReason::OverLine).await {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::warn!("同步压缩的快照过期，本次组装放弃压缩");
                        break (
                            composition,
                            Some(overflow_message(
                                cm,
                                used,
                                budget,
                                OverflowCause::SummaryFailed {
                                    error: "摘要落地前视图变了".to_string(),
                                },
                            )),
                        );
                    }
                    Err(error) => {
                        tracing::warn!(%error, "上下文压缩落账失败，本次组装放弃压缩");
                        break (
                            composition,
                            Some(overflow_message(
                                cm,
                                used,
                                budget,
                                OverflowCause::SummaryFailed { error },
                            )),
                        );
                    }
                }
                compacted = true;
                // 一次组装至多同步压一次：再压只会把刚写好的摘要又折一遍
                attempted.summarized = true;
                // 压缩换掉了历史：前缀允许重建——指南换成最新工具集，与当前声明面一致
                cm.refresh_guide_tools(&tool_set);
                // 与首段走同一个组装入口（system 只组装一处）
                system = assemble_system(
                    cm,
                    &tool_set,
                    &working_dir,
                    system_prompt_override.as_deref(),
                )
                .await;
            }
            CompactStep::Unfit(cause) => {
                tracing::warn!(
                    used,
                    budget,
                    ?cause,
                    "上下文装不下、这一步又压不成：不发送请求"
                );
                break (composition, Some(overflow_message(cm, used, budget, cause)));
            }
        }
    };

    // ── ④ 压缩效果记账 ─────────────────────────────────────────
    // 本次应用过压缩才记录：仍贴压缩线 = 压不动（+1 累计），达上限时 cm 内部
    // 置警告标记（loop 组装完这一段后取走并广播）。这一步最终发不出去也要记：
    // 「压完仍超线」正是压不动的定义，不记的话无用的摘要会一次一次地花钱
    if compacted {
        cm.record_compact_effect();
        // 压缩换掉了历史：前缀里那份环境基线描述的是压缩前那份对话，
        // 下次组装重建它（压缩是用户认可的「可以动前缀」时机）
        cm.mark_environment_stale();
    }
    // 报告的警告：压不动（达上限后每份报告都带着，循环只在第一次出现时广播）与
    // 本步被 schema 预算推迟的可选来源。字句归文案组件
    let mut warnings = Vec::new();
    if cm.compact_stalled() {
        warnings.push(cm.prompt().text(PromptText::CompactStalled));
    }
    let deferred_sources = tool_set.deferred_source_ids();
    if !deferred_sources.is_empty() {
        warnings.push(cm.prompt().text(PromptText::SourcesDeferred {
            sources: deferred_sources,
        }));
    }
    let report = report_of(
        cm,
        Some(step),
        &cm.snapshot(),
        &composition,
        system_source(),
        warnings,
    );
    // 装不下压不成：这一步不发送，失败文案已按已用 / 上限 / 原因备好
    match failure {
        Some(message) => Err(message),
        None => Ok(Assembled {
            context: Some(composition),
            report,
        }),
    }
}

/// 账本与计量拼成报告：占用从快照取（与 usage() 同一个出口），历史与摘要覆盖
/// 从账本取，分段按组装产物走一遍
fn report_of(
    cm: &ContextState,
    step: Option<u64>,
    usage: &UsageSamples,
    context: &ModelContext,
    system_source: SystemSource,
    warnings: Vec<String>,
) -> ContextReport {
    ContextReport::describe(ReportInput {
        step,
        usage,
        context,
        system_source,
        history: cm.history(),
        summary_covered: cm.summary_covered(),
        warnings,
    })
}

/// 装不下的失败文案：数由管线给（刚量过的那一份），措辞归文案组件
fn overflow_message(
    cm: &ContextState,
    used_tokens: u32,
    budget_tokens: u32,
    cause: OverflowCause,
) -> String {
    cm.prompt().text(PromptText::ContextOverflow {
        overflow: &ContextOverflow {
            used_tokens,
            budget_tokens,
            cause,
        },
    })
}

/// 图片路径 → 磁盘字节数：每请求图片总量闸用它计总字节。读不到按 0，
/// provider 物化时遇到同样情况会降级成文字占位
pub(crate) fn image_file_bytes(path: &str) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn compose_current(
    cm: &ContextState,
    runtime_update: Option<&str>,
    system: &str,
    runtime: &str,
    tool_set: &AgentToolSet,
    context_budget_tokens: u32,
) -> ModelContext {
    compose(
        CompositionInput {
            messages: cm.messages().to_vec(),
            system: system.to_string(),
            runtime: runtime.to_string(),
            runtime_updates: runtime_update.map(str::to_string).into_iter().collect(),
            tool_set: tool_set.clone(),
            context_budget_tokens,
            image_bytes: image_file_bytes,
        },
        cm.prompt().as_ref(),
    )
}

// ─── 测试 ─────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use crate::agent::context::manager::{ContextManagerDeps, ContextState};
    use crate::agent::runtime::{
        Assembled, AssemblyMode, ContextEntry, ContextManagerConfig, ContextManagerInit,
        DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS, UserContext,
    };
    use async_trait::async_trait;
    use wem_agent_core::agent::context::MessageFold;
    use wem_agent_core::model::vocabulary::ModelMessage;
    use wem_agent_core::model::vocabulary::{ContentBlock, Role};

    use super::*;
    use crate::agent::message::AgentMessage;
    use crate::agent::message::MessageKind;
    use wem_agent_core::agent::runtime::RecorderBoundary;
    use wem_agent_core::agent::runtime::recorder::InMemoryRecorder;
    use wem_agent_core::model::{GenerationStream, ModelApi, ModelApiError, ToolDef};

    /// 压缩线与热区都由窗口推导（默认阈值 0.85）：100k → 线 85k、热区 15k、
    /// 摘要目标 50k。写死在这里是有意的：阈值只在 compaction 内可见，管线这边
    /// 只能从行为上验证（越过多少会压、压完落在哪）
    const BUDGET: u32 = 100_000;
    const COMPACT_LINE: u32 = 85_000;
    const SUMMARY_TARGET: u32 = 50_000;

    /// 摘要用的 provider 替身：返回固定正文，记下被调用几次。
    /// 同步压缩每多转一圈就多一次模型调用，次数就是「循环了几圈」的证据
    struct MockProtocol {
        calls: AtomicUsize,
        summary: String,
        /// 摘要调用直接失败（网络、超时那类）
        fail: bool,
    }

    /// 记下「摘要请求到底收到了哪些消息」的替身：本 bug 的直接判据是**摘要压的是
    /// 哪一段**，只断言 used 看不出它是压正文还是压上一版摘要
    #[derive(Default)]
    struct RecordingProvider {
        seen: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ModelApi for RecordingProvider {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[ModelMessage],
            _tools: &[ToolDef],
        ) -> Result<GenerationStream, ModelApiError> {
            unreachable!("组装测试不走流式生成")
        }

        async fn complete_generation(
            &self,
            _system: &str,
            messages: &[ModelMessage],
            _tools: &[ToolDef],
        ) -> Result<String, ModelApiError> {
            self.seen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("{messages:?}"));
            Ok("[摘要]".to_string())
        }
    }

    #[async_trait]
    impl ModelApi for MockProtocol {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[ModelMessage],
            _tools: &[ToolDef],
        ) -> Result<GenerationStream, ModelApiError> {
            // 组装测试不产生模型流：这条路径只在真跑 loop 时用到
            unreachable!("组装测试不走流式生成")
        }

        async fn complete_generation(
            &self,
            _system: &str,
            _messages: &[ModelMessage],
            _tools: &[ToolDef],
        ) -> Result<String, ModelApiError> {
            let calls = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail {
                return Err(ModelApiError::StreamParse("摘要这一步失败了".into()));
            }
            // 上限只是刹车：没有闸门时循环会一直压下去，让它尽快失败，而不是跑几分钟
            if calls > 5 {
                return Err(ModelApiError::StreamParse(
                    "摘要调用次数超出预期：压缩循环没有停".into(),
                ));
            }
            Ok(self.summary.clone())
        }
    }

    /// 非 ASCII 按 1 字 1 token 估算：中文串的字符数就是它的 token 数
    fn cjk(units: usize) -> String {
        "字".repeat(units)
    }

    /// 只有推理草稿的消息：机械压缩丢掉推理（prose 只取正文），
    /// 所以它属于「折得下去」的内容
    fn reasoning(units: usize) -> AgentMessage {
        AgentMessage::assistant_blocks(vec![ContentBlock::Thinking {
            text: cjk(units),
            signature: None,
        }])
    }

    /// 一条带工具调用的 assistant 消息（机械压缩连同它的结果一起折掉）
    fn tool_call(id: &str) -> AgentMessage {
        AgentMessage::assistant_blocks(vec![ContentBlock::ToolUse {
            id: id.into(),
            name: "read_file".into(),
            input: serde_json::json!({ "path": "a.rs" }),
        }])
    }

    /// 工具输出：机械压缩的主要弃物
    fn tool_result(id: &str, units: usize) -> AgentMessage {
        AgentMessage::tool_results(vec![ContentBlock::ToolResult {
            tool_use_id: id.into(),
            content: vec![ContentBlock::Text { text: cjk(units) }],
            is_error: false,
            artifact: None,
            task_id: None,
            tags: Vec::new(),
        }])
    }

    fn policy() -> ContextManagerConfig {
        ContextManagerConfig {
            // 环境采集要跑 git、读文件：这里只关心压缩循环
            include_environment: false,
            ..Default::default()
        }
    }

    /// 测试依赖：文案 / 探针 / 默认配置快照 / 上下文管理器的配置
    fn test_deps() -> ContextManagerDeps {
        ContextManagerDeps {
            prompt: Arc::new(crate::agent::prompt::DefaultPrompt),
            probe: Arc::new(crate::tests::TestProbe),
            catalog: crate::agent::catalog::snapshot::handle(Default::default()),
            config: ContextManagerConfig::default(),
        }
    }

    /// 计账：落了几次 Compact 就是被调用压缩几次的证据。
    /// 记录器经出生时的共享句柄交给状态，与生产路径同一条路
    fn counted_state() -> (ContextState, Arc<InMemoryRecorder>) {
        let compacts = Arc::new(InMemoryRecorder::default());
        let cm = state_with_deps(policy(), test_deps(), compacts.clone());
        (cm, compacts)
    }

    fn count(compacts: &Arc<InMemoryRecorder>) -> usize {
        compacts
            .boundaries()
            .iter()
            .filter(|boundary| matches!(boundary, RecorderBoundary::Compact { .. }))
            .count()
    }

    fn state_with(config: ContextManagerConfig) -> ContextState {
        state_with_deps(config, test_deps(), Arc::new(InMemoryRecorder::default()))
    }

    /// 出生输入直接落成状态（测试不走 Arc：没有并发，也没人写回后台结果）
    fn state_with_deps(
        config: ContextManagerConfig,
        deps: ContextManagerDeps,
        recorder: Arc<dyn wem_agent_core::agent::runtime::RunRecorder>,
    ) -> ContextState {
        let ContextManagerDeps {
            prompt,
            probe,
            catalog: _,
            config: _,
        } = deps;
        let mut cm = ContextState::new(
            ContextManagerInit {
                initial_context: Vec::new(),
                scope_cancel: tokio_util::sync::CancellationToken::new(),
            },
            prompt,
            probe,
            recorder,
            config,
        );
        // 测试不走组装请求种输入：直接记本步的输入（与生产路径的 observe 一致）
        cm.observe_budget(BUDGET);
        cm.observe_model("model-a");
        cm
    }

    /// 组装一个 Step，返回是否留下了后台摘要请求——循环把剩下的余量交给
    /// 下一步，而不是继续在本步里蛮干。落账次数由计数 persist 事后读
    async fn assemble_step(cm: &mut ContextState, api: Arc<dyn ModelApi>) -> bool {
        try_assemble_step(cm, api).await.expect("组装应成功");
        cm.take_summary_request().is_some()
    }

    /// 不考摘要内容的用例给这个替身：接口是组装的必填项，但这些用例不关心它
    /// 被调了几次
    fn stub_api() -> Arc<dyn ModelApi> {
        Arc::new(RecordingProvider::default())
    }

    /// 同 assemble_step，但把「装不下、这一步不发送」那条失败原样交回
    async fn try_assemble_step(
        cm: &mut ContextState,
        api: Arc<dyn ModelApi>,
    ) -> Result<Assembled, String> {
        // 空目录即可：文件夹说明书读不到就当没有。目录活到本函数末尾，组装全在
        // 这期间跑完
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        let working_dir_path = working_dir.path().to_path_buf();
        tokio::time::timeout(
            Duration::from_secs(20),
            assemble(
                cm,
                AssembleRequest {
                    step: 1,
                    working_dir: working_dir_path,
                    // 步骤之间模型不变：写死成 state_with_deps 观察过的那个名字，
                    // 否则每一步都算「模型切换」，压缩状态被整组作废
                    model: "model-a".to_string(),
                    system_prompt_override: None,
                    context_budget_tokens: cm.context_budget_tokens(),
                    tools: Arc::new(AgentToolSet::empty()),
                    user_context: UserContext::default(),
                    roster_summary: String::new(),
                    permission_bypass: false,
                },
                AssemblyMode::Step { api },
            ),
        )
        .await
        .expect("组装必须收敛：压缩循环没有进展就得停，否则这一步永远不会返回")
    }

    /// 不变式：同一步的机械压缩至多是「折一次」，而且折到窗口一半以下就收工。
    ///
    /// 折叠一落账，占用立刻跟着新视图走（apply_compact 里重估）。所以这一折
    /// 压够了就该停：再折一次只会把刚写好的摘要又折一遍，每一步重建一次前缀，
    /// 缓存永远暖不回来；再多挂一次摘要也是白付一次模型调用
    #[tokio::test]
    async fn mechanical_fold_below_half_the_window_stops_without_a_summary() {
        let (mut cm, compacts) = counted_state();
        // 80k 推理草稿（折得掉）+ 16k 正文尾部（落在热区里，保留）
        let mut messages: Vec<AgentMessage> = (0..4).map(|_| reasoning(20_000)).collect();
        messages.push(AgentMessage::user(cjk(8_000)));
        messages.push(AgentMessage::assistant(cjk(8_000)));
        cm.set_messages(messages);
        // 前提：占用越过压缩线、又没到窗口上限
        assert!(cm.snapshot().used > COMPACT_LINE);
        assert!(cm.snapshot().used <= cm.context_budget_tokens());

        let summary_requested = assemble_step(&mut cm, stub_api()).await;

        assert_eq!(count(&compacts), 1, "同一步只该折叠一次");
        assert!(
            cm.snapshot().used < SUMMARY_TARGET,
            "推理草稿被丢光后占用该落到窗口一半以下，实际 {}",
            cm.snapshot().used
        );
        assert!(!summary_requested, "已经压够了，不该再挂摘要请求");
    }

    /// 不变式：正文占大头时不给机械折叠，直接把正文交给摘要。
    ///
    /// 折完仍高于窗口一半就得再摘要，而那时视图里的正文已被折成摘要文本——
    /// 摘要能压的只剩那条摘要，占用钉在七成不动。所以「折不够落到一半以下」
    /// 就不折，原样交摘要
    #[tokio::test]
    async fn prose_heavy_fold_hands_the_range_to_the_summary() {
        let (mut cm, compacts) = counted_state();
        // 上一版压缩摘要（正文 57k）+ 新跑的一轮工具（输出 20k，折得掉）
        // + 最近一段正文（10k，落在热区里，保留）
        let digest = AgentMessage::compact(cjk(57_000));
        let messages = vec![
            digest,
            tool_call("t1"),
            tool_result("t1", 20_000),
            AgentMessage::user(cjk(10_000)),
        ];
        cm.set_messages(messages);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let summary_requested = assemble_step(&mut cm, stub_api()).await;

        assert_eq!(
            count(&compacts),
            0,
            "折完仍在一半以上：不折，直接把正文交摘要"
        );
        assert!(
            cm.snapshot().used > SUMMARY_TARGET,
            "前提：折完仍在窗口一半以上，占用 {}",
            cm.snapshot().used
        );
        assert!(
            summary_requested,
            "压完仍高于窗口一半：这一段正文该交给摘要，不能停在七成"
        );
    }

    /// 判据：85% 触发 → 压完 ≤ 55%。
    ///
    /// 而且摘要必须压的是**那段正文**，不是上一版摘要——假 provider 记下它收到的
    /// 消息，里面要有那段正文的标记串（只断言 used 看不出压错了对象）
    #[tokio::test]
    async fn prose_heavy_history_lands_below_the_summary_target_after_summary() {
        const PROSE_MARK: &str = "要进摘要的正文标记";
        let (mut cm, compacts) = counted_state();
        // 80k 正文（该进摘要）+ 13k 正文尾部（热区内保留）
        cm.set_messages(vec![
            AgentMessage::user(format!("{PROSE_MARK}{}", cjk(80_000))),
            AgentMessage::user(cjk(13_000)),
        ]);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let summary_requested = assemble_step(&mut cm, stub_api()).await;
        assert_eq!(count(&compacts), 0, "全是正文：机械折叠无从下手");
        assert!(summary_requested, "这一段正文该交给摘要");

        // assemble_step 已经把请求取走进布尔返回值；这里按同一口径重建一份
        //（keep_tail=1 由同文件 the_range_decided_on_the_pre_fold_view... 钉住）
        let request = SummaryRequest::bare(1);
        let api = Arc::new(RecordingProvider::default());
        let fold = tokio::time::timeout(
            Duration::from_secs(20),
            compact::summarize(
                &cm.messages().to_vec(),
                &request,
                api.as_ref(),
                cm.prompt().as_ref(),
            ),
        )
        .await
        .expect("摘要不超时")
        .expect("摘要成功");

        let seen = api
            .seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .join("\n");
        assert!(
            seen.contains(PROSE_MARK),
            "摘要压的必须是那段正文，不是上一版摘要：{seen}"
        );

        assert!(
            cm.apply_compact(fold, CompactionReason::OverLine)
                .await
                .expect("落账")
        );
        assert!(
            cm.snapshot().used <= BUDGET * 55 / 100,
            "压完该落到 55% 以下，实际 {}",
            cm.snapshot().used
        );
    }

    /// 决定的范围必须是折叠前那一份视图上的范围。
    ///
    /// 折叠会把正文换成摘要文本；在折叠后的视图上重算边界，得到的只剩「上一版
    /// 摘要」那一条——摘要压摘要，占用一动不动。所以决定要在折之前就定住
    #[test]
    fn the_range_decided_on_the_pre_fold_view_is_the_one_that_gets_summarized() {
        use crate::agent::context::compaction::decide::{
            self, Attempted, CompactStep, SummaryGate, View,
        };
        let prompt = crate::agent::prompt::DefaultPrompt;
        let messages = vec![
            AgentMessage::user(cjk(60_000)),
            AgentMessage::user(cjk(13_000)),
        ];
        let step = decide::decide(View {
            used: 90_000,
            budget: BUDGET,
            config: &policy(),
            messages: &messages,
            attempted: Attempted::default(),
            summary_gate: SummaryGate::Allowed,
            prompt: &prompt,
        });
        match step {
            CompactStep::Summary {
                keep_tail_messages, ..
            } => assert_eq!(
                keep_tail_messages, 1,
                "范围=热区之前那一条正文（折叠前算的那一份）"
            ),
            CompactStep::Mechanical(_) => panic!("正文折不动，不该给机械折叠"),
            CompactStep::Stop(reason) => panic!("越过压缩线不该收工: {reason:?}"),
            CompactStep::Unfit(cause) => panic!("装得下窗口，不该判压不进: {cause:?}"),
        }
    }

    /// 同一步至多同步压一次：摘要比原文还长（二次生成有可能这样）时不发第二次
    /// 模型调用，也不再发出这份超窗的上下文——硬限之下宁可这一步失败
    #[tokio::test]
    async fn a_summary_that_does_not_shrink_fails_instead_of_sending() {
        let (mut cm, compacts) = counted_state();
        // 120k 正文（机械压缩只丢工具输出与推理，正文丢不掉，只能交模型摘要）
        // + 16k 正文尾部（热区）
        let mut messages: Vec<AgentMessage> = (0..5)
            .map(|i| AgentMessage::user(format!("{}{i}", cjk(24_000))))
            .collect();
        messages.push(AgentMessage::user(cjk(8_000)));
        messages.push(AgentMessage::assistant(cjk(8_000)));
        cm.set_messages(messages);
        assert!(
            cm.snapshot().used > cm.context_budget_tokens(),
            "前提：窗口装不下"
        );
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            // 摘要比原文还长：压完体积反而变大
            summary: cjk(200_000),
            fail: false,
        });

        let error = try_assemble_step(&mut cm, api.clone())
            .await
            .err()
            .expect("压不进硬限：这一步不许发送");

        assert_eq!(api.calls.load(Ordering::SeqCst), 1, "同一步不再压第二次");
        assert_eq!(count(&compacts), 1, "同步压缩只落一次账");
        assert!(error.contains("已用"), "失败文案带已用: {error}");
        assert!(error.contains("上限"), "失败文案带上限: {error}");
        assert!(
            error.contains("压过之后仍超上限"),
            "失败文案带原因: {error}"
        );
        assert!(
            cm.take_summary_request().is_none(),
            "发送都放弃了，不该再挂后台摘要请求"
        );
    }

    /// 硬限之下装得下就发得出：同步摘要把占用压回预算内，本步照发
    #[tokio::test]
    async fn a_blocking_summary_brings_an_over_the_budget_step_back_under_the_cap() {
        let (mut cm, compacts) = counted_state();
        // 140k 正文（该进摘要）+ 10k 尾部（热区内保留）
        cm.set_messages(vec![
            AgentMessage::user(cjk(140_000)),
            AgentMessage::user(cjk(10_000)),
        ]);
        assert!(
            cm.snapshot().used > cm.context_budget_tokens(),
            "前提：窗口装不下"
        );
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            summary: "摘要".into(),
            fail: false,
        });

        let summary_requested = assemble_step(&mut cm, api.clone()).await;

        assert_eq!(api.calls.load(Ordering::SeqCst), 1, "同步压了一次");
        assert_eq!(count(&compacts), 1, "落了一次压缩账");
        assert!(
            cm.snapshot().used <= cm.context_budget_tokens(),
            "压完装得下：占用 {} 上限 {}",
            cm.snapshot().used,
            cm.context_budget_tokens()
        );
        assert!(!summary_requested, "已经落到线下，不必再挂后台摘要");
    }

    /// 装不下又压不成（摘要调用失败）：不发送，失败文案点明已用 / 上限 / 原因
    #[tokio::test]
    async fn a_summary_failure_over_the_budget_fails_the_step() {
        let (mut cm, _) = counted_state();
        cm.set_messages(vec![
            AgentMessage::user(cjk(140_000)),
            AgentMessage::user(cjk(10_000)),
        ]);
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            summary: String::new(),
            fail: true,
        });

        let error = try_assemble_step(&mut cm, api.clone())
            .await
            .err()
            .expect("摘要失败且装不下：这一步不许发送");

        assert_eq!(api.calls.load(Ordering::SeqCst), 1, "只试了一次");
        let used = cm.snapshot().used;
        let budget = cm.context_budget_tokens();
        assert!(
            error.contains(&format!("已用 {used} / 上限 {budget}")),
            "文案带已用与上限（{used} / {budget}）: {error}"
        );
        assert!(
            error.contains("这一步的摘要没做成"),
            "文案带失败原因: {error}"
        );
        assert!(error.contains("/compact"), "文案给下一步: {error}");
    }

    /// 越过压缩线但装得下：挂后台摘要，本步不同步等——有模型接口也不在这一步调
    #[tokio::test]
    async fn a_step_within_the_budget_hangs_a_background_summary() {
        let (mut cm, _) = counted_state();
        // 80k 正文 + 8k 尾部：过压缩线（85k 之外还有余量）但装在 100k 里
        cm.set_messages(vec![
            AgentMessage::user(cjk(80_000)),
            AgentMessage::user(cjk(8_000)),
        ]);
        let used = cm.snapshot().used;
        assert!(
            used > COMPACT_LINE && used <= BUDGET,
            "前提：越过压缩线、装得下"
        );
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            summary: "摘要".into(),
            fail: false,
        });

        assert!(assemble_step(&mut cm, api.clone()).await);
        assert_eq!(api.calls.load(Ordering::SeqCst), 0, "装得下不同步等");
    }

    /// 自动压缩停了（压不动达上限）只停「花钱」：装得下照发
    #[tokio::test]
    async fn a_stalled_compaction_still_sends_while_the_context_fits() {
        let (mut cm, compacts) = counted_state();
        cm.set_messages(prose_total(90_000));
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");
        assert!(
            cm.snapshot().used <= cm.context_budget_tokens(),
            "前提：装得下"
        );
        // 连续两次「压完仍超线」→ 压不动达上限
        cm.record_compact_effect();
        cm.record_compact_effect();
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Exhausted);

        let assembled = try_assemble_step(&mut cm, stub_api())
            .await
            .expect("装得下照发");

        assert!(
            !cm.take_summary_request().is_some(),
            "达上限后不再挂自动摘要"
        );
        assert_eq!(count(&compacts), 0);
        let report = assembled.report;
        assert_eq!(report.step, Some(1), "报告对得上这一步");
        assert_eq!(report.budget_tokens, BUDGET);
        assert_eq!(
            report.used.total,
            cm.snapshot().used,
            "报告的占用与 usage() 同一个出口"
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("压缩收益不足")),
            "压不动的警告进报告: {:?}",
            report.warnings
        );
    }

    /// 自动压缩停了又装不下：不再花钱压，但也不许发——按失败收场，文案点明原因
    #[tokio::test]
    async fn a_stalled_compaction_over_the_budget_fails_without_calling_the_model() {
        let (mut cm, _) = counted_state();
        cm.set_messages(prose_total(130_000));
        assert!(
            cm.snapshot().used > cm.context_budget_tokens(),
            "前提：窗口装不下"
        );
        cm.record_compact_effect();
        cm.record_compact_effect();
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Exhausted);
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            summary: "摘要".into(),
            fail: false,
        });

        let error = try_assemble_step(&mut cm, api.clone())
            .await
            .err()
            .expect("达上限又装不下：这一步不许发送");

        assert_eq!(
            api.calls.load(Ordering::SeqCst),
            0,
            "达上限：不再为摘要花钱"
        );
        assert!(
            error.contains("自动压缩已经停了"),
            "文案点明是停手不是失败: {error}"
        );
        assert!(error.contains("已用"), "{error}");
    }

    /// 后台摘要在途时超了硬限：不等它，当场同步压一次（在途那份落地时被代际丢弃）
    #[tokio::test]
    async fn a_summary_in_flight_does_not_block_a_blocking_compaction_over_the_budget() {
        let (mut cm, compacts) = counted_state();
        cm.set_messages(vec![
            AgentMessage::user(cjk(140_000)),
            AgentMessage::user(cjk(10_000)),
        ]);
        let job = cm.mark_compact_started();
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Busy);
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            summary: "摘要".into(),
            fail: false,
        });

        let summary_requested = assemble_step(&mut cm, api.clone()).await;

        assert_eq!(api.calls.load(Ordering::SeqCst), 1, "硬限之下当场压一次");
        assert_eq!(count(&compacts), 1);
        assert!(!summary_requested);
        assert!(
            !cm.mark_compact_done(job, MessageFold::new("old".into(), 0, 0)),
            "在途那份按折叠前视图拍的快照已作废，结果不得落地"
        );
    }

    /// 后台摘要在途但装得下：不在本步等它，也不再花一次模型调用
    #[tokio::test]
    async fn a_summary_in_flight_within_the_budget_sends_without_compacting() {
        let (mut cm, compacts) = counted_state();
        cm.set_messages(vec![
            AgentMessage::user(cjk(80_000)),
            AgentMessage::user(cjk(8_000)),
        ]);
        cm.mark_compact_started();
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Busy);
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            summary: "摘要".into(),
            fail: false,
        });

        let summary_requested = assemble_step(&mut cm, api.clone()).await;

        assert_eq!(api.calls.load(Ordering::SeqCst), 0, "装得下：等后台那一份");
        assert_eq!(count(&compacts), 0);
        assert!(!summary_requested, "在途已经占着闸门，不重复挂");
    }

    /// 硬限与「没有可压的范围」：单条消息本身就装不下时不发送，装得下时照发
    #[tokio::test]
    async fn a_single_huge_message_fails_over_the_budget_and_sends_within_it() {
        let (mut cm, _) = counted_state();
        // 一条 130k 的消息：热区之外没有别的东西可压，它自己也压不动
        cm.set_messages(vec![AgentMessage::user(cjk(130_000))]);
        let error = try_assemble_step(&mut cm, stub_api())
            .await
            .err()
            .expect("单条超窗：不许发送");
        assert!(error.contains("没有可压的范围"), "{error}");

        // 同一条消息缩到装得下：越过压缩线但没得压，照发
        cm.set_messages(vec![AgentMessage::user(cjk(90_000))]);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");
        assert!(
            cm.snapshot().used <= cm.context_budget_tokens(),
            "前提：装得下"
        );
        let summary_requested = assemble_step(&mut cm, stub_api()).await;
        assert!(!summary_requested, "没得压也不挂摘要");
    }

    /// 压不进硬限也不许拆开工具调用与它的结果：边界落在工具结果上时整轮一起进范围
    #[test]
    fn an_over_the_budget_range_keeps_tool_pairs_together() {
        use crate::agent::context::compaction::decide::{
            self, Attempted, CompactStep, SummaryGate, View,
        };
        use wem_agent_core::agent::context::select_compact_split;
        let prompt = crate::agent::prompt::DefaultPrompt;
        let messages = vec![
            AgentMessage::user(cjk(60_000)),
            tool_call("a"),
            tool_result("a", 30_000),
            AgentMessage::user(cjk(10_000)),
        ];
        let step = decide::decide(View {
            used: 101_000,
            budget: BUDGET,
            config: &policy(),
            messages: &messages,
            // 机械折叠这一圈已经试过，看的是摘要那一步的边界
            attempted: Attempted {
                folded: true,
                summarized: false,
            },
            summary_gate: SummaryGate::Allowed,
            prompt: &prompt,
        });
        let keep_tail_messages = match step {
            CompactStep::Summary {
                keep_tail_messages,
                mode: decide::SummaryMode::Blocking,
            } => keep_tail_messages,
            CompactStep::Summary { mode, .. } => {
                panic!("超硬限必须同步压: {mode:?}")
            }
            CompactStep::Stop(reason) => panic!("装不下不该收工: {reason:?}"),
            CompactStep::Mechanical(_) => panic!("本圈已折过机械折叠"),
            CompactStep::Unfit(cause) => panic!("还有可压范围: {cause:?}"),
        };
        let (range, tail) = select_compact_split(&messages, keep_tail_messages).expect("有范围");
        assert!(
            range.iter().any(|m| m.role() == Role::Assistant)
                && range.iter().any(|m| m.has_tool_result()),
            "调用与结果同进范围"
        );
        assert!(
            tail.iter().all(|m| !m.has_tool_result()),
            "尾部不以孤儿工具结果开头"
        );
    }

    /// 正文-only 的历史凑到指定 token 数：多条消息，每条最多 1000
    fn prose_total(units: u32) -> Vec<AgentMessage> {
        let mut messages = Vec::new();
        let mut left = units as usize;
        while left > 0 {
            let take = left.min(1_000) as usize;
            messages.push(AgentMessage::user(cjk(take)));
            left -= take;
        }
        messages
    }

    /// 判据的边界：压缩线是「严格越过」才压。刚好落在线上不动——线本身给热区
    /// 留了余量，没有再压的理由；多一个 token 就把热区之前交给摘要
    #[tokio::test]
    async fn the_compact_line_is_exclusive_one_token_over_goes_to_the_summary() {
        let (mut cm, compacts) = counted_state();
        // 固定头（system 等）也计入占用：先用空历史量出它的开销，正文才能精确
        // 落在线上（不能拿一条短 ASCII 消息量——它估算不足 1 token，会差一个）
        cm.set_messages(Vec::new());
        assemble_step(&mut cm, stub_api()).await;
        let fixed = cm.snapshot().used;

        cm.set_messages(prose_total(COMPACT_LINE - fixed));
        let summary = assemble_step(&mut cm, stub_api()).await;
        assert_eq!(cm.snapshot().used, COMPACT_LINE, "前提：刚好落在线上");
        assert_eq!((count(&compacts), summary), (0, false), "刚好到线：不压");

        cm.set_messages(prose_total(COMPACT_LINE - fixed + 1));
        let summary = assemble_step(&mut cm, stub_api()).await;
        assert_eq!(count(&compacts), 0, "全是正文：机械折叠无从下手");
        assert!(summary, "越线一个 token：这一段该交给摘要");
    }

    /// 机械折叠丢的是过程，上一版摘要属于正文：它要进新摘要，摘要链不能断
    #[tokio::test]
    async fn mechanical_fold_carries_the_previous_digest_into_the_new_one() {
        let (mut cm, compacts) = counted_state();
        let messages = vec![
            AgentMessage::compact("旧摘要：结论是 X。".repeat(2_000)),
            // 可丢的过程用推理草稿而不是工具输出：出口会先截断过长的工具结果，
            // 决策看到的就不是原始消息上的那个数了
            reasoning(50_000),
            AgentMessage::user(cjk(12_000)),
            AgentMessage::assistant(cjk(12_000)),
        ];
        cm.set_messages(messages);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let summary = assemble_step(&mut cm, stub_api()).await;

        assert_eq!(
            count(&compacts),
            1,
            "推理草稿折得掉：机械折叠一次（summary={summary} used={}）",
            cm.snapshot().used
        );
        assert!(!summary, "压完已低于窗口一半，不挂摘要");
        let folded = &cm.messages()[0];
        assert_eq!(folded.kind(), &MessageKind::Compact);
        // 测试取正文：这条摘要本来就带文本块
        let text = folded.text_content().unwrap_or_default();
        assert!(
            text.contains("旧摘要：结论是 X"),
            "上一版摘要要进新摘要: {text}"
        );
        assert!(!text.contains(&cjk(1_000)), "工具输出正文不进摘要");
        assert_eq!(cm.messages().len(), 3, "摘要 + 热区里的两条正文");
    }

    /// 预览存在的唯一理由：它等于下一步真要发的东西。同样输入下先 preview
    /// 再 assemble，两边的 system、工具声明序列与条目序列必须逐字段相等——
    /// 这条红了说明首段又分叉了
    #[tokio::test]
    async fn preview_matches_the_next_assemble() {
        let mut cm = state_with(policy());
        cm.set_messages(vec![
            AgentMessage::user("先看一眼"),
            AgentMessage::assistant("好的"),
        ]);
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        // 与循环同一条解析：全量名单、默认预算；预览与组装交同一份表
        let registry = crate::tests::probe_registry();
        let tools = Arc::new(AgentToolSet::resolve(
            &registry,
            None,
            &[],
            "test",
            "",
            DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
        ));
        let context_budget_tokens = cm.context_budget_tokens();

        let request = || AssembleRequest {
            step: 1,
            working_dir: working_dir.path().to_path_buf(),
            model: String::new(),
            system_prompt_override: None,
            context_budget_tokens,
            tools: tools.clone(),
            user_context: UserContext::default(),
            roster_summary: String::new(),
            permission_bypass: false,
        };
        let preview = assemble(&mut cm, request(), AssemblyMode::Preview)
            .await
            .expect("预览应成功")
            .context
            .expect("预览交回组合产物");
        let assembled = assemble(&mut cm, request(), AssemblyMode::Step { api: stub_api() })
            .await
            .expect("组装应成功")
            .context
            .expect("Step 交回要发的上下文");

        assert_eq!(preview.system, assembled.system, "system 必须逐字节相同");
        let preview_defs: Vec<&str> = preview
            .tool_set
            .defs()
            .iter()
            .map(|def| def.name.as_str())
            .collect();
        let assembled_defs: Vec<&str> = assembled
            .tool_set
            .defs()
            .iter()
            .map(|def| def.name.as_str())
            .collect();
        assert_eq!(preview_defs, assembled_defs, "工具声明序列必须相同");
        assert_eq!(
            format!("{:?}", preview.entries),
            format!("{:?}", assembled.entries),
            "条目序列必须相同"
        );
    }

    /// 预览的名册来自请求（会话刚建、还没组装过时，/context 报的必须就是下一步
    /// 真正会发的那份）；环境层开关来自上下文管理器的配置，热重载推一份新的，
    /// 预览跟着变
    #[tokio::test]
    async fn preview_reads_the_roster_from_the_request_and_the_environment_switch_from_the_config()
    {
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        let request = |roster: &str| AssembleRequest {
            step: 0,
            working_dir: working_dir.path().to_path_buf(),
            model: String::new(),
            system_prompt_override: None,
            tools: Arc::new(AgentToolSet::empty()),
            context_budget_tokens: BUDGET,
            user_context: UserContext::default(),
            roster_summary: roster.to_string(),
            permission_bypass: false,
        };
        // 环境层渲染出的那段正文（初始快照与变化更新都是 Runtime 条目）
        let environment = |context: &wem_agent_core::agent::runtime::ModelContext| -> String {
            context
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    ContextEntry::Runtime { content, .. } => Some(content.as_str()),
                    ContextEntry::Message(_) => None,
                })
                .collect()
        };

        // 配置开着环境层：请求带了名册，环境块里那一行跟着请求走
        let mut cm = state_with(ContextManagerConfig::default());
        let on = assemble(&mut cm, request("3/10"), AssemblyMode::Preview)
            .await
            .expect("预览应成功")
            .context
            .expect("预览交回组合产物");
        assert!(
            environment(&on).contains("sub agents: 3/10"),
            "名册按请求算: {}",
            environment(&on)
        );

        // 热重载把环境层关掉：预览不再产出环境项
        cm.reconfigure(ContextManagerConfig {
            include_environment: false,
            ..ContextManagerConfig::default()
        });
        let off = assemble(&mut cm, request("3/10"), AssemblyMode::Preview)
            .await
            .expect("预览应成功")
            .context
            .expect("预览交回组合产物");
        assert_eq!(environment(&off), "", "环境层开关按管理器的配置算");
    }
}
