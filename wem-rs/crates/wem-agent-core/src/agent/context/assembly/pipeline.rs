//! 组装管线 — 每个 Step 前处理有状态和异步的准备工作
//!
//! 顺序：⓪ Step 边界应用（后台压缩就绪结果）
//!      ① 采集环境、加载说明书、解析工具、组装 System
//!      ② 纯组装有序 ContextEntry，并对完整输入做预算预判
//!      ③ 每圈组装完先记计量再问决策（decide）：机械折叠 / 摘要 / 收工三选一，
//!        按返回值执行；阈值与范围都在决策里，这里不写条件
//!      ④ 压缩效果记录（仍贴压缩线 = 压不动）
//!
//! MessageView 保存有效消息；pipeline 与 composer 产出冻结的 ModelContext；
//! Provider 客户端只消费这份冻结产物。

use crate::agent::ledger::LedgerMessage;

use super::composer::{self, CompositionInput};
use super::environment::collect_environment;
use crate::agent::context::compaction::compact::SummaryRequest;
use crate::agent::context::compaction::decide::{self, CompactStep, SummaryMode};
use crate::agent::context::manager::ContextPreview;
use crate::agent::context::{
    AssembleRequest, ContextManager, EnvironmentDelta, ModelContext, PreviewRequest,
};

/// 首段的输入（预览与组装共用同一份形状）
struct HeadInput<'a> {
    working_dir: &'a std::path::Path,
    user_context: &'a crate::agent::context::UserContext,
    tool_names: &'a [String],
    agent_id: &'a str,
    system_prompt_override: Option<&'a str>,
}

/// 首段的两处差异，显式传，不藏在 if preview 里
enum HeadMode {
    /// 预览：只算 delta，不提交环境基线、不冻结指南（只读）
    Preview,
    /// 组装：提交环境基线并冻结指南。compacted = 本步刚压过，前缀允许重建，
    /// 指南先刷新成最新工具集
    Assemble { compacted: bool },
}

/// 首段的产物：环境段、注入消息、最新工具集与拼好的 system。
/// 压缩循环只在组装侧继续，首段本身两边完全同一条路
struct Head {
    environment_section: String,
    inject: Vec<LedgerMessage>,
    latest_tools: crate::agent::tools::AgentToolSet,
    system: String,
}

async fn build_head(
    cm: &mut ContextManager,
    tools: &std::sync::Arc<crate::agent::tools::ToolRegistry>,
    input: HeadInput<'_>,
    mode: HeadMode,
) -> Head {
    let mut environment_section = String::new();
    let mut inject: Vec<LedgerMessage> = Vec::new();
    let (commit_environment, freeze_guide_tools, refresh_guide_first) = match mode {
        HeadMode::Preview => (false, false, false),
        HeadMode::Assemble { compacted } => (true, true, compacted),
    };
    if cm.policy().include_environment {
        let env = collect_environment(
            cm.probe(),
            input.working_dir,
            input.user_context,
            cm.agent_roster(),
            cm.is_global_assistant(),
        )
        .await;
        let delta = if commit_environment {
            cm.observe_environment(&env)
        } else {
            cm.environment_delta_for_preview(&env)
        };
        match delta {
            EnvironmentDelta::First => {
                environment_section = format!("\n\n{}", cm.prompt().environment_block(&env));
            }
            EnvironmentDelta::Changed(update) => {
                inject.push(LedgerMessage::environment(update));
            }
            EnvironmentDelta::Unchanged => {}
        }
    }

    // system：静态模板（override 或默认结构）+ 文件夹说明书 + 初始环境段
    let latest_tools = crate::agent::tools::AgentToolSet::resolve(
        tools,
        input.tool_names,
        input.agent_id,
        cm.policy().tool_schema_budget_tokens,
    );
    if refresh_guide_first {
        cm.refresh_guide_tools(&latest_tools);
    }
    let guide_tools = if freeze_guide_tools {
        cm.guide_tools(&latest_tools)
    } else {
        cm.frozen_guide_tools()
            .cloned()
            .unwrap_or_else(|| latest_tools.clone())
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
        inject,
        latest_tools,
        system,
    }
}

/// system 只在这里组装：首段与「压缩后刷新」共用同一条路
async fn assemble_system(
    cm: &mut ContextManager,
    guide_tools: &crate::agent::tools::AgentToolSet,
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
        cm.is_global_assistant(),
        cm.prompt().as_ref(),
    )
}

pub(crate) async fn preview(
    cm: &mut ContextManager,
    req: PreviewRequest,
) -> Result<ContextPreview, String> {
    let PreviewRequest {
        user_context,
        working_dir,
        agent_id,
        system_prompt_override,
        tools,
        tool_names,
        context_budget_tokens,
    } = req;

    // 预览与组装共用同一首段；预览不提交环境基线、不冻结指南（只读）
    let head = build_head(
        cm,
        &tools,
        HeadInput {
            working_dir: &working_dir,
            user_context: &user_context,
            tool_names: &tool_names,
            agent_id: &agent_id,
            system_prompt_override: system_prompt_override.as_deref(),
        },
        HeadMode::Preview,
    )
    .await;
    let policy = cm.policy();
    let mut candidate_messages = cm.messages().to_vec();
    candidate_messages.extend(head.inject);
    let context = composer::compose(
        CompositionInput {
            messages: candidate_messages,
            system: head.system,
            runtime: head.environment_section,
            tool_set: head.latest_tools,
            context_budget_tokens,
            // 预览是只读快照：不走压缩循环（机械折叠/摘要只在 assemble 触发）
        },
        cm.prompt().as_ref(),
    );
    let usage = cm.preview_usage(
        &context,
        context_budget_tokens,
        policy.tool_schema_budget_tokens,
    );
    Ok(ContextPreview { context, usage })
}

pub(crate) async fn assemble(
    cm: &mut ContextManager,
    req: AssembleRequest,
) -> Result<ModelContext, String> {
    let AssembleRequest {
        user_context,
        working_dir,
        model,
        agent_id,
        system_prompt_override,
        context_policy,
        tools,
        tool_names,
        api,
        compaction,
        persist,
    } = req;

    // 模型或策略切换后，旧摘要基于的是另一套运行配置，不能进入本 Step。
    // 必须在消费 pending 之前比较，否则刚切换后的第一个 Step 会误应用旧结果。
    cm.observe_run_identity(&model, context_policy.as_ref());

    // ── ⓪ step 边界应用：后台压缩的就绪结果 ──────────────────────
    // 摘要完成于任意时刻，但落 boundary + 折叠必须等配对完整的安全边界
    // （step 开始处：工具结果全就位后）——这就是「无感替换」的应用点。
    // 过期结果（快照后发生过其他折叠）由 apply_compact 在写账本之前拦下，只记日志
    let mut compacted = false;
    if let Some(fold) = cm.take_pending_compact() {
        compacted = cm.apply_compact(fold, &persist)?;
    }

    // ── ①② 环境层 + 注入区 + system：与预览同一条首段 ───────────
    let head = build_head(
        cm,
        &tools,
        HeadInput {
            working_dir: &working_dir,
            user_context: &user_context,
            tool_names: &tool_names,
            agent_id: &agent_id,
            system_prompt_override: system_prompt_override.as_deref(),
        },
        HeadMode::Assemble { compacted },
    )
    .await;
    let environment_section = head.environment_section;
    let inject = head.inject;
    let latest_tools = head.latest_tools;
    let mut system = head.system;
    // 摘要请求现算现用：复用「当前」system + 工具定义的前缀（缓存按前缀
    // 比对）——同步压缩成功会重建前缀，冻结在循环前的请求命不中新前缀，
    // 同一段历史就要全价重算
    let summary_request = |system: &str, keep_tail_messages: usize| SummaryRequest {
        system: system.to_string(),
        tools: latest_tools.defs().to_vec(),
        keep_tail_messages,
    };
    // ── ③ 压缩线：触线就压 ───────────────────────────────────────
    // 两件事各收一处：占了多少只有 ContextUsage::used 一个出口（每圈重新组装后
    // 从那里读回来），要不要压只有 decide 一个判据（压缩线、热区、窗口一半、
    // 范围与手段都在 compaction 里）。这里只按返回值执行，不再自己写条件
    let mut progress = decide::Progress::default();
    let composition = loop {
        let composition =
            compose_current(cm, &inject, &system, &environment_section, &latest_tools);
        // 先记再读：读回来的占用描述的就是刚组装好的这份视图
        let used = cm.reestimate(&composition);
        let step = decide::decide(decide::View {
            used,
            budget: cm.context_budget_tokens(),
            policy: cm.policy(),
            messages: cm.messages(),
            progress,
            summary_gate: cm.summary_gate(),
            has_api: api.is_some(),
            prompt: cm.prompt().as_ref(),
            strategy: compaction.as_ref(),
        });
        match step {
            CompactStep::Stop(reason) => {
                reason.trace(used, cm.context_budget_tokens());
                break composition;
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
                if !cm.apply_compact(fold.into_fold(), &persist)? {
                    tracing::warn!("机械压缩结果已过期，本次组装放弃压缩");
                    break composition;
                }
                compacted = true;
                progress.folded = true;
                continue;
            }
            // 装得下窗口：挂后台摘要，本步照发，结果下一个 step 边界接上
            CompactStep::Summary {
                keep_tail_messages,
                mode: SummaryMode::Background,
            } => {
                cm.request_summary(summary_request(&system, keep_tail_messages));
                break composition;
            }
            CompactStep::Summary {
                keep_tail_messages,
                mode: SummaryMode::Blocking,
            } => {
                let Some(api) = api.as_ref() else {
                    // 决策只在有模型接口时才给同步压缩；走到这里说明状态在两次
                    // 判断之间变了，退回后台，不拿旧视图蛮干
                    cm.request_summary(summary_request(&system, keep_tail_messages));
                    break composition;
                };
                let request = summary_request(&system, keep_tail_messages);
                if let Err(error) = cm.compact(api.as_ref(), &persist, Some(&request)).await {
                    // 自动压缩失败 = 本步继续用超窗上下文（下轮再试）；留痕，否则
                    // 反复失败时上游只报「超窗」，看不出压缩一直没成功
                    tracing::warn!(%error, "上下文压缩失败，本次组装放弃压缩");
                    break composition;
                }
                compacted = true;
                progress.previous_used = Some(used);
                // 压缩换掉了历史：前缀允许重建——指南换成最新工具集，与当前声明面一致
                cm.refresh_guide_tools(&latest_tools);
                // 与首段走同一个组装入口（system 只组装一处）
                system = assemble_system(
                    cm,
                    &latest_tools,
                    &working_dir,
                    system_prompt_override.as_deref(),
                )
                .await;
            }
        }
    };

    // ── ④ 压缩效果记账 ─────────────────────────────────────────
    // 本次应用过压缩才记录：仍贴压缩线 = 压不动（+1 累计），达上限时 cm 内部
    // 置警告标记（loop 组装完这一段后取走并广播）
    if compacted {
        cm.record_compact_effect();
        // 压缩换掉了历史：前缀里那份环境基线描述的是压缩前那份对话，
        // 下次组装重建它（压缩是用户认可的「可以动前缀」时机）
        cm.mark_environment_stale();
    }
    Ok(composition)
}

fn compose_current(
    cm: &ContextManager,
    inject: &[LedgerMessage],
    system: &str,
    runtime: &str,
    tool_set: &crate::agent::tools::AgentToolSet,
) -> ModelContext {
    let mut messages = cm.messages().to_vec();
    messages.extend(inject.iter().cloned());
    composer::compose(
        CompositionInput {
            messages,
            system: system.to_string(),
            runtime: runtime.to_string(),
            tool_set: tool_set.clone(),
            context_budget_tokens: cm.context_budget_tokens(),
        },
        cm.prompt().as_ref(),
    )
}

// ─── 测试 ─────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::agent::context::ContextPolicy;
    use crate::agent::context::UserContext;
    use crate::agent::ledger::MessageSender;
    use crate::vocabulary::ContentBlock;
    use crate::vocabulary::ProtocolMessage;
    use async_trait::async_trait;

    use super::*;
    use crate::agent::ledger::{HistoryWrite, MessageKind, PersistFn};
    use crate::agent::tools::ToolRegistry;
    use crate::model_api::{GenerationStream, ModelApi, ModelApiError, ToolDef};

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
            _messages: &[ProtocolMessage],
            _tools: &[ToolDef],
        ) -> Result<GenerationStream, ModelApiError> {
            unreachable!("组装测试不走流式生成")
        }

        async fn complete_generation(
            &self,
            _system: &str,
            messages: &[ProtocolMessage],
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
            _messages: &[ProtocolMessage],
            _tools: &[ToolDef],
        ) -> Result<GenerationStream, ModelApiError> {
            // 组装测试不产生模型流：这条路径只在真跑 loop 时用到
            unreachable!("组装测试不走流式生成")
        }

        async fn complete_generation(
            &self,
            _system: &str,
            _messages: &[ProtocolMessage],
            _tools: &[ToolDef],
        ) -> Result<String, ModelApiError> {
            let calls = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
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
    fn reasoning(units: usize) -> LedgerMessage {
        LedgerMessage::assistant_blocks(
            MessageSender::new(MessageSender::ASSISTANT),
            vec![ContentBlock::Thinking {
                text: cjk(units),
                signature: None,
            }],
        )
    }

    /// 一条带工具调用的 assistant 消息（机械压缩连同它的结果一起折掉）
    fn tool_call(id: &str) -> LedgerMessage {
        LedgerMessage::assistant_blocks(
            MessageSender::new(MessageSender::ASSISTANT),
            vec![ContentBlock::ToolUse {
                id: id.into(),
                name: "read_file".into(),
                input: serde_json::json!({ "path": "a.rs" }),
            }],
        )
    }

    /// 工具输出：机械压缩的主要弃物
    fn tool_result(id: &str, units: usize) -> LedgerMessage {
        LedgerMessage::tool_results(
            MessageSender::new(MessageSender::TOOL),
            vec![ContentBlock::ToolResult {
                tool_use_id: id.into(),
                content: vec![ContentBlock::Text { text: cjk(units) }],
                is_error: false,
                artifact: None,
                metadata: None,
                task_id: None,
            }],
        )
    }

    fn policy() -> ContextPolicy {
        ContextPolicy {
            // 环境采集要跑 git、读文件：这里只关心压缩循环
            include_environment: false,
            ..Default::default()
        }
    }

    /// 组装一个 Step，返回（压缩落账次数, 是否留下后台摘要请求）。
    /// 落账次数 = 这一步真的压了几次；后台摘要请求 = 循环把剩下的余量交给
    /// 下一步，而不是继续在本步里蛮干
    async fn assemble_step(
        cm: &mut ContextManager,
        api: Option<Arc<dyn ModelApi>>,
    ) -> (usize, bool) {
        assemble_step_with(
            cm,
            api,
            Arc::new(crate::agent::context::compaction::ThresholdStrategy),
        )
        .await
    }

    /// 同上，但换一份压缩策略（可拔插的入口）
    async fn assemble_step_with(
        cm: &mut ContextManager,
        api: Option<Arc<dyn ModelApi>>,
        compaction: Arc<dyn crate::agent::context::compaction::CompactionStrategy>,
    ) -> (usize, bool) {
        let compacts = Arc::new(Mutex::new(0usize));
        let counter = compacts.clone();
        let persist: PersistFn = Arc::new(move |write: HistoryWrite| {
            if matches!(write, HistoryWrite::Compact { .. }) {
                *counter.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            }
            Ok(())
        });
        // 空目录即可：文件夹说明书读不到就当没有。目录活到本函数末尾，组装全在
        // 这期间跑完
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        let working_dir_path = working_dir.path().to_path_buf();
        let assembled = tokio::time::timeout(
            Duration::from_secs(20),
            cm.assemble(AssembleRequest {
                user_context: UserContext::default(),
                working_dir: working_dir_path,
                model: String::new(),
                agent_id: String::new(),
                system_prompt_override: None,
                context_policy: None,
                tools: Arc::new(ToolRegistry::new()),
                tool_names: Vec::new(),
                api,
                compaction,
                persist,
            }),
        )
        .await
        .expect("组装必须收敛：压缩循环没有进展就得停，否则这一步永远不会返回");
        assembled.expect("组装应成功");
        let compacts = *compacts.lock().unwrap_or_else(|e| e.into_inner());
        (compacts, cm.take_summary_request().is_some())
    }

    /// 永远说 Keep 的策略：可拔插的入口真被用到——它说不压，就一次都不压
    struct KeepStrategy;

    impl crate::agent::context::compaction::CompactionStrategy for KeepStrategy {
        fn decide(
            &self,
            _input: &crate::agent::context::compaction::CompactionInput,
        ) -> crate::agent::context::compaction::CompactionDecision {
            crate::agent::context::compaction::CompactionDecision::Keep
        }
    }

    /// 自定义策略被调用：一个总说 Keep 的策略 → 越过压缩线也不压
    #[tokio::test]
    async fn a_custom_keep_strategy_compresses_nothing() {
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        cm.set_messages(prose_total(COMPACT_LINE + 5_000));
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let (compacts, summary_requested) =
            assemble_step_with(&mut cm, None, Arc::new(KeepStrategy)).await;

        assert_eq!(compacts, 0, "策略说 Keep：不机械折也不摘要");
        assert!(!summary_requested, "策略说 Keep：不挂摘要请求");
    }

    /// 硬上限兜底是机制不是策略：策略说 Keep，但窗口已经装不下 → 仍然要压
    #[tokio::test]
    async fn a_keep_strategy_cannot_stop_the_hard_cap() {
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        cm.set_messages(prose_total(BUDGET + 10_000));
        assert!(
            cm.snapshot().used > cm.context_budget_tokens(),
            "前提：窗口装不下"
        );

        let (_, summary_requested) =
            assemble_step_with(&mut cm, None, Arc::new(KeepStrategy)).await;

        assert!(
            summary_requested,
            "策略 Keep 也挡不住硬上限：这里必须仍然挂上摘要/压缩"
        );
    }

    /// 不变式：同一步的机械压缩至多是「折一次」，而且折到窗口一半以下就收工。
    ///
    /// 折叠一落账，占用立刻跟着新视图走（apply_compact 里重估）。所以这一折
    /// 压够了就该停：再折一次只会把刚写好的摘要又折一遍，每一步重建一次前缀，
    /// 缓存永远暖不回来；再多挂一次摘要也是白付一次模型调用
    #[tokio::test]
    async fn mechanical_fold_below_half_the_window_stops_without_a_summary() {
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        // 80k 推理草稿（折得掉）+ 16k 正文尾部（落在热区里，保留）
        let mut messages: Vec<LedgerMessage> = (0..4).map(|_| reasoning(20_000)).collect();
        messages.push(LedgerMessage::user(cjk(8_000)));
        messages.push(LedgerMessage::assistant(cjk(8_000)));
        cm.set_messages(messages);
        // 前提：占用越过压缩线、又没到窗口上限
        assert!(cm.snapshot().used > COMPACT_LINE);
        assert!(cm.snapshot().used <= cm.context_budget_tokens());

        let (compacts, summary_requested) = assemble_step(&mut cm, None).await;

        assert_eq!(compacts, 1, "同一步只该折叠一次");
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
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        // 上一版压缩摘要（正文 57k）+ 新跑的一轮工具（输出 20k，折得掉）
        // + 最近一段正文（10k，落在热区里，保留）
        let digest = LedgerMessage::compact(MessageSender::new(MessageSender::USER), cjk(57_000));
        let messages = vec![
            digest,
            tool_call("t1"),
            tool_result("t1", 20_000),
            LedgerMessage::user(cjk(10_000)),
        ];
        cm.set_messages(messages);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let (compacts, summary_requested) = assemble_step(&mut cm, None).await;

        assert_eq!(compacts, 0, "折完仍在一半以上：不折，直接把正文交摘要");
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
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        // 80k 正文（该进摘要）+ 13k 正文尾部（热区内保留）
        cm.set_messages(vec![
            LedgerMessage::user(format!("{PROSE_MARK}{}", cjk(80_000))),
            LedgerMessage::user(cjk(13_000)),
        ]);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let (compacts, summary_requested) = assemble_step(&mut cm, None).await;
        assert_eq!(compacts, 0, "全是正文：机械折叠无从下手");
        assert!(summary_requested, "这一段正文该交给摘要");

        // assemble_step 已经把请求取走进布尔返回值；这里按同一口径重建一份
        //（keep_tail=1 由同文件 the_range_decided_on_the_pre_fold_view... 钉住）
        let request = crate::agent::context::compaction::compact::SummaryRequest {
            system: String::new(),
            tools: Vec::new(),
            keep_tail_messages: 1,
        };
        let api = Arc::new(RecordingProvider::default());
        let fold = tokio::time::timeout(
            Duration::from_secs(20),
            crate::agent::context::compaction::compact::summarize(
                &cm.messages().to_vec(),
                Some(&request),
                api.as_ref(),
                request.keep_tail_messages,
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

        let persist: PersistFn = Arc::new(|_| Ok(()));
        assert!(cm.apply_compact(fold, &persist).expect("落账"));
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
            self, CompactStep, Progress, SummaryGate, View,
        };
        let prompt = crate::tests::TestPrompt::default();
        let messages = vec![
            LedgerMessage::user(cjk(60_000)),
            LedgerMessage::user(cjk(13_000)),
        ];
        let step = decide::decide(View {
            used: 90_000,
            budget: BUDGET,
            policy: &policy(),
            messages: &messages,
            progress: Progress::default(),
            summary_gate: SummaryGate::Allowed,
            has_api: false,
            prompt: &prompt,
            strategy: &crate::agent::context::compaction::strategy::ThresholdStrategy,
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
        }
    }

    /// 不变式：占用不下降就停手（同一步不再付第二次摘要调用）。
    ///
    /// 摘要由模型二次生成，可能比被压掉的历史还长；这时再压一次只多付一次
    /// 模型调用、多重建一次前缀，体积还可能更大。
    /// 判据只能是比较。
    /// 本圈占用比上一圈小才算有进展，占用是这条链路上唯一的进展证据
    #[tokio::test]
    async fn sync_compaction_stops_when_the_estimate_does_not_shrink() {
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        // 120k 正文（机械压缩只丢工具输出与推理，正文丢不掉，只能交模型摘要）
        // + 16k 正文尾部（热区）
        let mut messages: Vec<LedgerMessage> = (0..5)
            .map(|i| LedgerMessage::user(format!("{}{i}", cjk(24_000))))
            .collect();
        messages.push(LedgerMessage::user(cjk(8_000)));
        messages.push(LedgerMessage::assistant(cjk(8_000)));
        cm.set_messages(messages);
        assert!(
            cm.snapshot().used > cm.context_budget_tokens(),
            "前提：窗口装不下"
        );
        let api = Arc::new(MockProtocol {
            calls: AtomicUsize::new(0),
            // 摘要比原文还长：压完体积反而变大，第二圈必须收手
            summary: cjk(200_000),
        });

        let (compacts, summary_requested) = assemble_step(&mut cm, Some(api.clone())).await;

        assert_eq!(
            api.calls.load(Ordering::SeqCst),
            1,
            "估算没下降时不该再压第二次"
        );
        assert_eq!(compacts, 1, "同步压缩只落一次账");
        assert!(summary_requested, "余量交给后台摘要");
    }

    /// 正文-only 的历史凑到指定 token 数：多条消息，每条最多 1000
    fn prose_total(units: u32) -> Vec<LedgerMessage> {
        let mut messages = Vec::new();
        let mut left = units as usize;
        while left > 0 {
            let take = left.min(1_000) as usize;
            messages.push(LedgerMessage::user(cjk(take)));
            left -= take;
        }
        messages
    }

    /// 判据的边界：压缩线是「严格越过」才压。刚好落在线上不动——线本身给热区
    /// 留了余量，没有再压的理由；多一个 token 就把热区之前交给摘要
    #[tokio::test]
    async fn the_compact_line_is_exclusive_one_token_over_goes_to_the_summary() {
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        // 固定头（system 等）也计入占用：先用空历史量出它的开销，正文才能精确
        // 落在线上（不能拿一条短 ASCII 消息量——它估算不足 1 token，会差一个）
        cm.set_messages(Vec::new());
        assemble_step(&mut cm, None).await;
        let fixed = cm.snapshot().used;

        cm.set_messages(prose_total(COMPACT_LINE - fixed));
        let (compacts, summary) = assemble_step(&mut cm, None).await;
        assert_eq!(cm.snapshot().used, COMPACT_LINE, "前提：刚好落在线上");
        assert_eq!((compacts, summary), (0, false), "刚好到线：不压");

        cm.set_messages(prose_total(COMPACT_LINE - fixed + 1));
        let (compacts, summary) = assemble_step(&mut cm, None).await;
        assert_eq!(compacts, 0, "全是正文：机械折叠无从下手");
        assert!(summary, "越线一个 token：这一段该交给摘要");
    }

    /// 机械折叠丢的是过程，上一版摘要属于正文：它要进新摘要，摘要链不能断
    #[tokio::test]
    async fn mechanical_fold_carries_the_previous_digest_into_the_new_one() {
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        let messages = vec![
            LedgerMessage::compact(
                MessageSender::new(MessageSender::USER),
                "旧摘要：结论是 X。".repeat(2_000),
            ),
            // 可丢的过程用推理草稿而不是工具输出：出口会先截断过长的工具结果，
            // 决策看到的就不是原始消息上的那个数了
            reasoning(50_000),
            LedgerMessage::user(cjk(12_000)),
            LedgerMessage::assistant(cjk(12_000)),
        ];
        cm.set_messages(messages);
        assert!(cm.snapshot().used > COMPACT_LINE, "前提：越过压缩线");

        let (compacts, summary) = assemble_step(&mut cm, None).await;

        assert_eq!(
            compacts,
            1,
            "推理草稿折得掉：机械折叠一次（compacts={compacts} summary={summary} used={}）",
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
        let mut cm = ContextManager::with_max(
            policy(),
            BUDGET,
            std::sync::Arc::new(crate::tests::TestPrompt::default()),
            std::sync::Arc::new(crate::tests::TestProbe),
        );
        cm.set_messages(vec![
            LedgerMessage::user("先看一眼"),
            LedgerMessage::assistant("好的"),
        ]);
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        let tools = Arc::new(crate::tests::probe_registry());
        let tool_names = tools.all_names();
        let persist: PersistFn = Arc::new(|_| Ok(()));

        let preview = cm
            .preview(PreviewRequest {
                user_context: UserContext::default(),
                working_dir: working_dir.path().to_path_buf(),
                agent_id: String::new(),
                system_prompt_override: None,
                tools: tools.clone(),
                tool_names: tool_names.clone(),
                context_budget_tokens: BUDGET,
            })
            .await
            .expect("预览应成功");
        let assembled = cm
            .assemble(AssembleRequest {
                user_context: UserContext::default(),
                working_dir: working_dir.path().to_path_buf(),
                model: String::new(),
                agent_id: String::new(),
                system_prompt_override: None,
                context_policy: None,
                tools,
                tool_names,
                api: None,
                compaction: Arc::new(crate::agent::context::compaction::ThresholdStrategy),
                persist,
            })
            .await
            .expect("组装应成功");

        assert_eq!(
            preview.context.system, assembled.system,
            "system 必须逐字节相同"
        );
        let preview_defs: Vec<&str> = preview
            .context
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
            format!("{:?}", preview.context.entries),
            format!("{:?}", assembled.entries),
            "条目序列必须相同"
        );
    }
}
