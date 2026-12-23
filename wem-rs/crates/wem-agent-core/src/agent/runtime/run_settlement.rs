//! 一轮的收尾只有这一条路：完成、取消、失败、强制中止都从这里落定——修复在途
//! 配对、写终态记录、置状态、广播收口信号、接力队列里的输入。
//!
//! 循环只交回结局（loop_runner::run），落定归这里；监督者
//!（agent::PreparedRun::spawn_after）是唯一调用方。

use std::sync::Arc;

use tokio::sync::Mutex;

use crate::agent::events::AgentUpdate;
use crate::agent::runtime::component_set::ComponentSet;
use crate::agent::runtime::context_manager::ContextHandle;
use crate::agent::time::now_iso;
use crate::agent::tools::ToolResult;
use crate::model::vocabulary::ContentBlock;

use super::agent::{AgentRunState, AgentRuntime, WorkLease};
use super::prompt_text::PromptText;
use super::recorder::ToolResultFact;
use super::run_ended::{RunEnded, RunOutcome};
use super::runtime_error::AgentError;

/// 取消时给模型点名却没结果的工具调用补「已取消」结果：assistant 消息里的
/// tool_use 已经落盘，没有结果下次请求会被端点拒绝（Anthropic 系要求一一配对）。
/// 要补哪些从上下文算：消息里有 tool_use 而没有对应 tool_result 的那些——不在
/// 别处另记一份在途名单，那份账与消息说的是同一件事，两份迟早不同步。
/// 已经有结果的调用不补：模型可能把上一步的调用 id 原样再发一次，给已有结果的
/// 调用再挂一条「已取消」，多出来的那条就找不到对应的 tool_use（实拍「工具结果
/// 已丢弃」），配对照样破
///
/// 协作退出的路径由循环在收尾前调用；失败与强制中止的路径由收尾调用。走拒绝
/// 这一档（Outcome::Denied）：取消不是工具出错
pub(crate) async fn record_cancelled_tool_results(
    components: &ComponentSet,
    context_manager: &ContextHandle,
) -> Result<(), AgentError> {
    let messages = context_manager.messages().await;
    let answered: std::collections::HashSet<&str> = messages
        .iter()
        .flat_map(|message| {
            message.content().iter().filter_map(|block| match block {
                ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
                _ => None,
            })
        })
        .collect();
    // 在途：点名了、还没有结果的那些（按出现顺序，同一个 id 只算一次）
    let mut pending: Vec<&str> = Vec::new();
    for message in &messages {
        for block in message.content() {
            let ContentBlock::ToolUse { id, .. } = block else {
                continue;
            };
            let id = id.as_str();
            if answered.contains(id) || pending.contains(&id) {
                continue;
            }
            pending.push(id);
        }
    }
    let facts: Vec<ToolResultFact> = pending
        .into_iter()
        .map(|call_id| ToolResultFact {
            call_id: call_id.to_string(),
            outcome: ToolResult::denied(components.prompt.text(PromptText::CancelledToolResult)),
        })
        .collect();
    if facts.is_empty() {
        return Ok(());
    }
    let message = components.recorder.tool_results(&facts).await?;
    context_manager.append(vec![message]).await;
    Ok(())
}

/// 一轮的收尾。顺序不变量：事实先于事件——终态记录（RunEnded）写完才广播收口
/// 信号，补发时从记录重建拿到的就是这次的结果；失败先广播 Error（内容）再落定
/// （收口信号），客户端不必判断「Error 算不算结束」
pub(crate) async fn settle_run(
    runtime: &Arc<Mutex<AgentRuntime>>,
    generation: u64,
    components: &ComponentSet,
    work_lease: Option<WorkLease>,
    end: Result<RunOutcome, AgentError>,
) {
    let (outcome, error) = match end {
        Ok(outcome) => (outcome, None),
        Err(error) => (RunOutcome::Failed, Some(error.to_string())),
    };

    // 取消 / 失败：模型点名的工具调用可能还没落结果（assistant 的 tool_use 已
    // 落盘、结果没跑出来），补齐配对。正常完成不扫：循环收尾前已把每个结果落账
    if matches!(outcome, RunOutcome::Cancelled | RunOutcome::Failed) {
        let context_manager = runtime.lock().await.context_handle();
        if let Err(error) = record_cancelled_tool_results(components, &context_manager).await {
            tracing::warn!(%error, "在途工具调用的配对修复失败");
        }
    }

    if let Some(message) = &error {
        components.sink.send(AgentUpdate::Error {
            message: message.clone(),
        });
    }
    if let Err(error) = components
        .recorder
        .run_ended(RunEnded {
            outcome,
            error,
            at: now_iso(),
        })
        .await
    {
        tracing::warn!(%error, "RunEnded 写入失败");
    }
    {
        // 一次锁内双操作：幂等账收尾 + 置终态，不留中间态窗口。代数变了说明
        // 新一轮已起（接力），这一轮迟来的收尾不碰状态
        let mut rt = runtime.lock().await;
        if rt.run_generation == generation {
            rt.inbox.finish_request();
            rt.set_state(match outcome {
                RunOutcome::Failed => AgentRunState::Error,
                _ => AgentRunState::Settled,
            });
        }
    }
    components.sink.send(AgentUpdate::RunSettled { outcome });
    let stats = components.stats.as_ref();
    match outcome {
        RunOutcome::Completed => stats.record_completed(),
        RunOutcome::Cancelled => stats.record_cancelled(),
        RunOutcome::Failed => stats.record_error(),
    }

    relay_backlog(runtime, work_lease).await;
}

/// 一轮结束后的队列契约：仍排着的条目由新一轮接力投递。循环内的排干点只覆盖
/// 「正常收尾」——取消 / 出错 / 强制中止在到达它之前就退出了。正常收尾时队列
/// 已空，这里是空操作；会话关闭时不动队列（行未销账，重装载会重投）
async fn relay_backlog(runtime: &Arc<Mutex<AgentRuntime>>, work_lease: Option<WorkLease>) {
    let mut work_lease = work_lease;
    let prepared = {
        let mut rt = runtime.lock().await;
        if rt.is_busy() || rt.inbox.is_empty() || rt.scope_cancel.is_cancelled() {
            return;
        }
        // 起轮前置（提档 / 换令牌）与投递空闲分支同一份：新的一轮把积压条目
        // 当作本轮输入，第一步边界即投递
        AgentRuntime::begin_turn_locked(&mut rt, None);
        AgentRuntime::prepare_run_locked(&rt, runtime.clone(), work_lease.take())
    };
    prepared.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::AgentMessage;
    use crate::agent::runtime::agent::AgentRunState;
    use crate::agent::runtime::component_set::ComponentSet;
    use std::sync::Arc;

    /// 一条点名了若干工具调用的 assistant 消息（tool_use 已落盘，结果还没有）
    fn assistant_calling(ids: &[&str]) -> AgentMessage {
        AgentMessage::assistant_blocks(
            ids.iter()
                .map(|id| ContentBlock::ToolUse {
                    id: id.to_string(),
                    name: "read_file".to_string(),
                    input: serde_json::json!({}),
                })
                .collect(),
        )
    }

    /// 上下文里点名的每条调用各有多少条结果
    async fn results_for(context_manager: &ContextHandle, id: &str) -> Vec<ContentBlock> {
        context_manager
            .messages()
            .await
            .iter()
            .flat_map(|message| message.content().to_vec())
            .filter(|block| matches!(block, ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id == id))
            .collect()
    }

    /// 强制中止后，模型点名却没记结果的工具调用由收尾补「已取消」结果：要补哪些
    /// 从上下文算（有 tool_use、没有 tool_result），不另记一份在途名单
    #[tokio::test]
    async fn an_aborted_run_gets_cancelled_results_for_its_inflight_tool_calls() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let components = ComponentSet::new(
            Arc::new(crate::tests::TestSelector::empty()),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );
        let runtime = Arc::new(Mutex::new(crate::tests::test_runtime(
            components.clone(),
            dir.path(),
        )));
        let (generation, context_manager) = {
            let rt = runtime.lock().await;
            (rt.run_generation, rt.context_handle())
        };
        context_manager
            .append(vec![assistant_calling(&["call-1"])])
            .await;

        settle_run(
            &runtime,
            generation,
            &components,
            None,
            Ok(RunOutcome::Cancelled),
        )
        .await;

        assert_eq!(runtime.lock().await.state(), AgentRunState::Settled);
        let repaired = results_for(&context_manager, "call-1").await;
        assert_eq!(repaired.len(), 1, "call-1 应有一条「已取消」的 tool_result");
        let ContentBlock::ToolResult {
            content, is_error, ..
        } = &repaired[0]
        else {
            unreachable!("上面按 ToolResult 筛过");
        };
        assert!(is_error, "给模型标红");
        let text = content.iter().find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        });
        let cancelled = components.prompt.text(PromptText::CancelledToolResult);
        assert_eq!(
            text.as_deref(),
            Some(cancelled.as_str()),
            "文案就是取消那一份"
        );
    }

    /// 已经有结果的调用不再补「已取消」：模型把上一步的调用 id 原样再发时，
    /// 多补的那条找不到对应的 tool_use，下一次组装就被当成孤儿丢掉
    #[tokio::test]
    async fn a_call_that_already_has_a_result_gets_no_second_cancelled_result() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let components = ComponentSet::new(
            Arc::new(crate::tests::TestSelector::empty()),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );
        let runtime = Arc::new(Mutex::new(crate::tests::test_runtime(
            components.clone(),
            dir.path(),
        )));
        let (generation, context_manager) = {
            let rt = runtime.lock().await;
            (rt.run_generation, rt.context_handle())
        };
        context_manager
            .append(vec![assistant_calling(&["call-1"])])
            .await;
        // 这条调用先有一条结果（真跑出来的与这里补的都算数：账上只认配对）
        record_cancelled_tool_results(&components, &context_manager)
            .await
            .expect("第一次补结果");

        settle_run(
            &runtime,
            generation,
            &components,
            None,
            Ok(RunOutcome::Cancelled),
        )
        .await;

        assert_eq!(
            results_for(&context_manager, "call-1").await.len(),
            1,
            "一个调用只能有一条结果"
        );
    }

    /// 作用域键从出生档案到收尾：第一个 Run 自己没调工具，排着的输入由收尾接力成
    /// 第二个 Run——它的工具上下文带的就是档案里那个键，不是投递方另给的
    #[tokio::test]
    async fn the_scope_key_in_the_birth_profile_reaches_the_run_relayed_at_settlement() {
        struct ScopeProbe(Arc<std::sync::Mutex<Vec<String>>>);

        #[async_trait::async_trait]
        impl crate::agent::tools::Tool for ScopeProbe {
            fn name(&self) -> &str {
                "scope_probe"
            }
            fn description(&self) -> &str {
                "探针：记下工具上下文里的作用域键"
            }
            fn input_schema(&self) -> serde_json::Value {
                serde_json::json!({"type": "object"})
            }
            fn summary(
                &self,
                _: &serde_json::Value,
                _: &crate::agent::tools::ToolResult,
            ) -> String {
                "scope".into()
            }
            async fn execute(
                &self,
                _: serde_json::Value,
                ctx: &crate::agent::tools::ToolContext,
            ) -> crate::agent::tools::ToolResult {
                self.0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(ctx.ident.scope_id.clone());
                crate::agent::tools::ToolResult::ok("ok")
            }
        }

        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut components = ComponentSet::new(
            Arc::new(crate::tests::TestSelector::with(
                "mock-1",
                Arc::new(crate::tests::ScriptedProvider::new(vec![
                    crate::tests::call_stream("scope_probe", "{}"),
                ])),
            )),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );
        let registry = crate::agent::tools::ToolRegistry::new();
        registry.register_in(
            crate::agent::tools::tool_source::ToolSource::builtin("probe"),
            Arc::new(ScopeProbe(seen.clone())),
        );
        components.tools = Arc::new(registry);
        components.recorder = Arc::new(crate::tests::NoopRecorder);
        components.sink = Arc::new(crate::agent::events::event_stream::AgentEventStream::new(
            "scope-1", "main",
        ));
        let runtime = Arc::new(Mutex::new(crate::tests::test_runtime_in_scope(
            components.clone(),
            dir.path(),
            "scope-1",
        )));
        // 排一条输入再让第一轮收尾：收尾看见队列非空，接力起第二个 Run
        let generation = {
            let mut rt = runtime.lock().await;
            rt.inbox.enqueue(crate::agent::inbox::PendingMessage {
                id: "queued-1".to_string(),
                input: crate::tests::test_queued(AgentMessage::user("你好"), 1, "user"),
            });
            rt.run_generation
        };
        settle_run(
            &runtime,
            generation,
            &components,
            None,
            Ok(RunOutcome::Completed),
        )
        .await;
        // settle_run 返回时接力的那一轮已经在跑：等它收尾
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while runtime.lock().await.is_busy() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("接力的一轮应在限时内收尾");
        assert_eq!(
            *seen.lock().unwrap_or_else(|e| e.into_inner()),
            vec!["scope-1".to_string()],
            "工具上下文里的作用域键是出生档案里那一个"
        );
    }
}
