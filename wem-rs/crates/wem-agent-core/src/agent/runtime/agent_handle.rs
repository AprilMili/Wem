//! Agent — 一个装好的 agent 的句柄：装配、投递、问答、换组件。
//!
//! crate 外只经 Agent::assemble 出生 agent（AgentRuntime::new 是内部）。句柄里两样东西：
//! 运行时（锁住）与组件集的共享句柄。换组件什么时候生效由结构定：每个 Turn 开始拍
//! 一张组件集快照，Turn 内稳定，Turn 间可换。两档规则在这里执行——模型、工具箱、
//! 工具面、文案、钩子在下一个 Turn 生效；记录器、事件流、统计绑定 agent 的身份与
//! 这本账，只能在空闲时换；上下文管理器整轮持有，换它的工厂同样只在空闲时做，`n//! 换时旧管理器的有效消息带到新管理器。
//!
//! cancel、replace_components_with、set_model 是 async 而不是同步：忙闲判据与轮级取消
//! 令牌都在运行时的锁后面，同步拿锁要么假失败（try_lock 撞上步边界的持锁）、要么丢
//! 一轮（cancel 没送到），不另造一份镜像。

use std::sync::Arc;

use tokio::sync::{Mutex, broadcast};

use crate::agent::events::AgentUpdate;
use crate::agent::events::event_stream::SequencedUpdate;
use crate::agent::inbox::{DeliveryTiming, InputOrigin, QueuedInput};
use crate::agent::message::AgentMessage;
use crate::agent::runtime::run_ended::RunOutcome;
use crate::model::Model;

use super::agent::{AgentRuntime, Delivered, Delivery};
use super::component_set::{ComponentHandle, ComponentSet, handle, load, replace};
use super::context_manager::ContextManagerInit;
use super::model_selector::FixedModel;
use super::profile::AgentProfile;

/// 一个装好的 agent。clone 句柄就是 clone 两把 Arc：所有句柄操作同一个运行时、同一份组件集
#[derive(Clone)]
pub struct Agent {
    runtime: Arc<Mutex<AgentRuntime>>,
    components: ComponentHandle,
}

/// 一次问答的结果：拼好的文字与这一轮的终态
#[derive(Debug, Clone)]
pub struct Reply {
    pub text: String,
    pub outcome: RunOutcome,
}

impl Agent {
    // ─── 出生 ────────────────────────────────────────────────────────────

    /// 按组件集的当前快照造上下文管理器，出生一个 agent。fork 也是一次出生，只是
    /// 上下文 / 策略 / 用户上下文在出生档案里从被克隆方带来
    pub fn assemble(components: ComponentSet, profile: AgentProfile) -> Self {
        let components = handle(components);
        let runtime = Arc::new(Mutex::new(AgentRuntime::new(profile, components.clone())));
        Self {
            runtime,
            components,
        }
    }

    /// 当前组件集（快照：拿到手的那份不会被之后的替换改掉）
    pub fn components(&self) -> Arc<ComponentSet> {
        load(&self.components)
    }

    // ─── 投递与问答 ──────────────────────────────────────────────────────

    /// 问一句、答一句：订阅事件流 → 投递 → 收到 RunSettled 为止拼文字 → 等这一轮收尾。
    /// 只对空闲的 agent 提问；要逐字画事件流、控制投递时机的人走 stream 与 deliver
    pub async fn prompt(&self, text: &str) -> Result<Reply, String> {
        let mut events = self.stream();
        let delivered = self
            .deliver(Delivery {
                input: QueuedInput {
                    message: AgentMessage::user(text),
                    priority: 1,
                    timing: DeliveryTiming::NextTurn,
                    origin: InputOrigin {
                        kind: "user".into(),
                        id: None,
                        display_name: None,
                    },
                },
                request_id: None,
                on_done: None,
                run_lease: None,
                wake: true,
            })
            .await?;
        let Delivered::Started(run) = delivered else {
            return Err("agent 正忙：prompt 只对空闲的 agent 提问，忙时请走 deliver 入队".into());
        };
        let mut text_out = String::new();
        let mut outcome = None;
        while let Ok(update) = events.recv().await {
            match update.update {
                AgentUpdate::TextDelta { text } => text_out.push_str(&text),
                AgentUpdate::RunSettled { outcome: settled } => {
                    outcome = Some(settled);
                    break;
                }
                _ => {}
            }
        }
        run.wait().await;
        Ok(Reply {
            text: text_out,
            outcome: outcome.ok_or("事件流在 RunSettled 之前关闭")?,
        })
    }

    /// 事件流接收端：想逐字画的人自己读。当前组件集里的事件流；它只能在空闲时换，
    /// 订阅之后一轮之内不会换
    pub fn stream(&self) -> broadcast::Receiver<SequencedUpdate> {
        load(&self.components).sink.subscribe()
    }

    /// 想控制投递时机的人用：入队并按忙闲决定起不起轮。作用域键固定为 standalone
    ///（独立使用的 agent 没有会话；产品的投递经运行时带会话 id）
    pub async fn deliver(&self, input: Delivery) -> Result<Delivered, String> {
        AgentRuntime::deliver(&self.runtime, "standalone", input).await
    }

    /// 取消当前这一轮：下一个检查点停下。为什么是 async 见模块注释
    pub async fn cancel(&self) {
        self.runtime.lock().await.cancel.cancel();
    }

    // ─── 运行中换组件 ────────────────────────────────────────────────────

    /// 从当前组件集派生一份新的，整套换：下一个 Turn 开始生效。
    /// 运行中调用时，记录器 / 事件流 / 统计 / 上下文工厂任一不同就拒——前三个绑定
    /// agent 的身份与这本账，换了两处同一轮的事实会落在两处；上下文管理器整轮持有。
    /// 空闲时换上下文工厂，旧管理器里的有效消息原样带到新管理器（配对先修复）；
    /// 策略、额度、用户上下文不用带——它们每步随组装请求进来，归运行时
    pub async fn replace_components_with(
        &self,
        f: impl FnOnce(ComponentSet) -> ComponentSet,
    ) -> Result<(), String> {
        let current = load(&self.components);
        let next = Arc::new(f((*current).clone()));
        let (busy, generation, scope_cancel) = {
            let rt = self.runtime.lock().await;
            (rt.is_busy(), rt.run_generation, rt.scope_cancel.clone())
        };
        let context_changed = !Arc::ptr_eq(&current.context, &next.context);
        if busy && (ledger_bound_change(&current, &next) || context_changed) {
            return Err(
                "记录器 / 事件流 / 统计 / 上下文管理器只能在空闲时换：运行中换会让同一轮的事实落在两处或丢失".into(),
            );
        }
        // 先换管理器再换组件集：换管理器可能因期间起了新一轮而失败，失败时组件集不动
        if context_changed {
            self.rebuild_context(&next, generation, scope_cancel)
                .await?;
        }
        replace(&self.components, next);
        Ok(())
    }

    /// 最常见的一处换法：换模型。走 replace_components_with，因此也是 async；
    /// 下一 Turn 解析模型时快照里已经是新选择器
    pub async fn set_model(&self, model: Model) -> Result<(), String> {
        self.replace_components_with(|mut components| {
            components.model = Arc::new(FixedModel(model));
            components
        })
        .await
    }

    /// 用新的出生工厂造一个管理器，带上旧管理器的有效消息，换掉运行时里的句柄
    async fn rebuild_context(
        &self,
        next: &ComponentSet,
        generation: u64,
        scope_cancel: tokio_util::sync::CancellationToken,
    ) -> Result<(), String> {
        let old = self.runtime.lock().await.context_handle();
        // 旧管理器是在工具执行中被换掉时，账里可能有没拿到结果的 tool_use：
        // 转交前修复配对
        let mut messages = old.messages().await;
        let prompt = next.prompt.clone();
        crate::agent::tools::sanitize_transferred_messages(&mut messages, &|_| {
            prompt.cancelled_tool_result()
        });
        let manager = next.context.create(ContextManagerInit {
            initial_context: messages,
            scope_cancel,
        });
        let mut rt = self.runtime.lock().await;
        // 读旧管理器期间若起过一轮（代数变了），带走的消息已不是全部：不动，按严的来
        if rt.is_busy() || rt.run_generation != generation {
            return Err("换上下文管理器期间 agent 起了一轮，空闲后再换".into());
        }
        rt.context_manager = manager;
        Ok(())
    }

    /// 底层运行时。要底层能力才用（审批槽、运行位占用、两段式起轮、上下文句柄）；
    /// 日常的投递、取消、换组件走上面的方法
    pub fn runtime(&self) -> &Arc<Mutex<AgentRuntime>> {
        &self.runtime
    }
}

/// 两份组件集在「绑定账本」的三个字段上是否不同
fn ledger_bound_change(current: &ComponentSet, next: &ComponentSet) -> bool {
    !Arc::ptr_eq(&current.recorder, &next.recorder)
        || !Arc::ptr_eq(&current.sink, &next.sink)
        || !Arc::ptr_eq(&current.stats, &next.stats)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::sync::broadcast::error::TryRecvError;

    use crate::agent::events::AgentUpdate;
    use crate::agent::message::{AgentMessage, MessageKind};
    use crate::agent::runtime::component_set::ComponentSet;
    use crate::agent::runtime::context_manager::ContextHandle;
    use crate::agent::runtime::profile::AgentProfile;
    use crate::agent::runtime::recorder::InMemoryRecorder;
    use crate::agent::runtime::{ContextPolicy, ModelSelector, ResolveFailure, UserContext};
    use crate::agent::tools::ToolSurface;
    use crate::model::Model;
    use crate::tests::{
        ScriptedProvider, TestContextFactory, TestPrompt, reply_stream, test_capabilities,
    };

    use super::*;

    /// 永远交回这个模型名的假路由：两次换模型之间分辨「这一轮解析的是谁」只看名字
    struct NamedSelector(&'static str);

    impl ModelSelector for NamedSelector {
        fn resolve(&self, _: &str) -> Result<Model, ResolveFailure> {
            Ok(named_model(self.0))
        }
    }

    /// 叫这个名字的模型：脚本为空的假端点（这一轮安静收尾，不说话）
    fn named_model(name: &str) -> Model {
        Model {
            name: name.to_string(),
            api: Arc::new(ScriptedProvider::new(Vec::new())),
            capabilities: test_capabilities(None),
        }
    }

    /// 只交回给定名单的工具面
    struct FixedSurface(Vec<String>);

    impl ToolSurface for FixedSurface {
        fn names(&self, _: &[String], _: &crate::agent::tools::ToolRegistry) -> Vec<String> {
            self.0.clone()
        }
    }

    /// 装一个 agent：组件集按用例给；出生档案除 id 外全默认
    fn agent(components: ComponentSet) -> Agent {
        Agent::assemble(
            components,
            AgentProfile {
                id: "main".to_string(),
                agent_id: None,
                working_dir: std::env::temp_dir(),
                budget_tokens: None,
                context_max_tokens: None,

                allowed_tools: Vec::new(),
                system_prompt_override: None,
                context_policy: ContextPolicy::default(),
                user_context: UserContext::default(),
                initial_context: Vec::new(),
                scope_cancel: tokio_util::sync::CancellationToken::new(),
            },
        )
    }

    async fn context_handle(agent: &Agent) -> ContextHandle {
        agent.runtime().lock().await.context_handle()
    }

    /// 排空订阅端里至今的事件（run 返回时缓冲里就是全部事件，不必靠订阅任务排时序）
    fn drained(events: &mut broadcast::Receiver<SequencedUpdate>) -> Vec<AgentUpdate> {
        let mut updates = Vec::new();
        loop {
            match events.try_recv() {
                Ok(event) => updates.push(event.update),
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                Err(TryRecvError::Lagged(dropped)) => {
                    panic!("事件流落后了 {dropped} 条：用例的事件量超过了广播缓冲")
                }
            }
        }
        updates
    }

    /// 这一轮解析出的模型名：每步广播的用量事件都带着它，取第一个即可
    fn resolved_model(updates: &[AgentUpdate]) -> String {
        updates
            .iter()
            .find_map(|update| match update {
                AgentUpdate::Usage { model, .. } => Some(model.clone()),
                _ => None,
            })
            .expect("一轮至少广播一次用量")
    }

    /// 跑一轮并把这一轮的事件排干
    async fn run_and_drain(agent: &Agent, text: &str) -> Vec<AgentUpdate> {
        let mut events = agent.stream();
        agent.prompt(text).await.expect("一轮正常收尾");
        drained(&mut events)
    }

    async fn messages(agent: &Agent) -> Vec<AgentMessage> {
        agent
            .runtime()
            .lock()
            .await
            .context_handle()
            .messages()
            .await
    }

    /// 消息的种类与正文：AgentMessage 不参与相等比较，比这两样足够
    fn outlines(messages: &[AgentMessage]) -> Vec<(&MessageKind, Option<&str>)> {
        messages
            .iter()
            .map(|message| (message.kind(), message.text_content()))
            .collect()
    }

    /// 第一轮按选择器 A 解析；set_model(B) 之后第二轮解析的是 B——换模型只影响下一个 Turn
    #[tokio::test]
    async fn replacing_the_model_takes_effect_on_the_next_turn() {
        let agent = agent(ComponentSet::new(
            Arc::new(NamedSelector("model-a")),
            Arc::new(TestContextFactory),
            Arc::new(TestPrompt::default()),
        ));
        let first = run_and_drain(&agent, "第一轮").await;
        assert_eq!(resolved_model(&first), "model-a", "第一轮按 A 解析");

        agent
            .set_model(named_model("model-b"))
            .await
            .expect("空闲时换模型");
        let second = run_and_drain(&agent, "第二轮").await;
        assert_eq!(resolved_model(&second), "model-b", "第二轮按 B 解析");
    }

    /// 运行位被占着时换记录器必须拒；空闲时同一换法成功
    #[tokio::test]
    async fn swapping_the_recorder_while_running_is_refused() {
        let agent = agent(ComponentSet::new(
            Arc::new(NamedSelector("model-a")),
            Arc::new(TestContextFactory),
            Arc::new(TestPrompt::default()),
        ));
        let occupancy = AgentRuntime::occupy(agent.runtime())
            .await
            .expect("空闲会话应占住");
        let refused = agent
            .replace_components_with(|mut components| {
                components.recorder = Arc::new(InMemoryRecorder::default());
                components
            })
            .await
            .expect_err("运行中换记录器必须拒");
        assert!(refused.contains("只能在空闲时换"), "{refused}");
        occupancy.release().await;

        agent
            .replace_components_with(|mut components| {
                components.recorder = Arc::new(InMemoryRecorder::default());
                components
            })
            .await
            .expect("空闲时换记录器");
    }

    /// 换上下文工厂：旧管理器里的有效消息原样带到新管理器；运行位被占着时同一换法必须拒
    #[tokio::test]
    async fn replacing_the_context_factory_carries_the_effective_messages() {
        let agent = agent(ComponentSet::new(
            Arc::new(NamedSelector("model-a")),
            Arc::new(TestContextFactory),
            Arc::new(TestPrompt::default()),
        ));
        let carried = [
            AgentMessage::user("一"),
            AgentMessage::assistant("二"),
            AgentMessage::user("三"),
        ];
        context_handle(&agent)
            .await
            .replace_all(carried.to_vec())
            .await;

        let occupancy = AgentRuntime::occupy(agent.runtime())
            .await
            .expect("空闲会话应占住");
        let refused = agent
            .replace_components_with(|mut components| {
                components.context = Arc::new(TestContextFactory);
                components
            })
            .await
            .expect_err("运行中换上下文管理器必须拒");
        assert!(refused.contains("只能在空闲时换"), "{refused}");
        occupancy.release().await;

        agent
            .replace_components_with(|mut components| {
                components.context = Arc::new(TestContextFactory);
                components
            })
            .await
            .expect("空闲时换上下文工厂");
        assert_eq!(
            outlines(&context_handle(&agent).await.messages().await),
            outlines(&carried)
        );
    }

    /// 两 Turn 之间换了工具面：第二轮开始前上下文里多一条 Notice，点名增了什么、少了什么
    #[tokio::test]
    async fn a_changed_tool_surface_is_announced_to_the_model() {
        let mut components = ComponentSet::new(
            Arc::new(NamedSelector("model-a")),
            Arc::new(TestContextFactory),
            Arc::new(TestPrompt::default()),
        );
        components.surface = Arc::new(FixedSurface(vec!["read_file".to_string()]));
        let agent = agent(components);
        run_and_drain(&agent, "第一轮").await;
        let first_turn = messages(&agent).await;
        assert!(
            !first_turn
                .iter()
                .any(|message| message.kind() == &MessageKind::Notice),
            "第一个 Turn 没有上一轮可比，不注入通知"
        );
        let before = first_turn.len();

        agent
            .replace_components_with(|mut components| {
                components.surface = Arc::new(FixedSurface(vec!["grep".to_string()]));
                components
            })
            .await
            .expect("空闲时换工具面");
        run_and_drain(&agent, "第二轮").await;
        let second_turn = messages(&agent).await;
        assert_eq!(
            second_turn[before].text_content(),
            Some("第二轮"),
            "第二轮的输入先落位"
        );
        let notice = &second_turn[before + 1];
        assert_eq!(
            notice.kind(),
            &MessageKind::Notice,
            "第二轮输入之后紧跟一条通知"
        );
        assert_eq!(
            notice.text_content(),
            Some("<tools-changed:+grep:-read_file>"),
            "文案经 LoopPrompt::tools_changed，增减各点名"
        );
    }

    /// 问一句答一句：拼好文字、带回终态；agent 忙时拒，不悄悄入队
    #[tokio::test]
    async fn prompt_answers_with_the_settled_text() {
        let provider = Arc::new(ScriptedProvider::new(vec![reply_stream("", "修好了")]));
        let agent = agent(ComponentSet::new(
            Arc::new(crate::tests::TestSelector::with("mock-1", provider)),
            Arc::new(TestContextFactory),
            Arc::new(TestPrompt::default()),
        ));
        let reply = agent.prompt("修好失败的测试").await.expect("问答");
        assert_eq!(reply.text, "修好了");
        assert!(matches!(reply.outcome, RunOutcome::Completed));

        let occupancy = AgentRuntime::occupy(agent.runtime())
            .await
            .expect("空闲会话应占住");
        let busy = agent.prompt("再来").await.expect_err("忙时必须拒");
        assert!(busy.contains("正忙"), "{busy}");
        occupancy.release().await;
    }

    /// cancel 是 async：取消令牌在运行时锁后面，同步拿锁会丢一轮
    #[tokio::test]
    async fn cancel_stops_the_running_turn() {
        let agent = agent(ComponentSet::new(
            Arc::new(crate::tests::TestSelector::with(
                "mock-1",
                Arc::new(ScriptedProvider::new(Vec::new())),
            )),
            Arc::new(TestContextFactory),
            Arc::new(TestPrompt::default()),
        ));
        agent.cancel().await;
        assert!(
            agent.runtime().lock().await.cancel.is_cancelled(),
            "取消送到当前这一轮的令牌"
        );
    }
}
