//! 占住运行位：手动操作（压缩 / 清空 / 回退）与执行互斥的协议。
//!
//! 协议只有这一份：锁内查忙闲与排队、置 Running、记下执行代数；收尾经 release，
//! 走不到收尾的（future 被取消、panic）由 Drop 兜底复位。漏掉任一步的后果都是
//! 会话永久停在 Running——之后用户消息只静默入队、没人起轮

use std::sync::Arc;

use tokio::sync::Mutex;

use super::{AgentRunState, AgentRuntime};

/// 占住运行位的凭据。活着 = 这个 runtime 正被一次手动操作占着
pub struct RunOccupancy {
    runtime: Arc<Mutex<AgentRuntime>>,
    /// 占位时的执行代数：期间若新一轮起跑，代数已变，迟到的复位不得生效
    generation: u64,
    armed: bool,
}

impl AgentRuntime {
    /// 给一次手动操作占住运行位。忙（运行 / 等用户）或还有排队输入就拒，拒绝时
    /// 不碰运行态。占住期间投递一律入队，压缩到一半不会又起一轮
    pub async fn occupy(runtime: &Arc<Mutex<Self>>) -> Result<RunOccupancy, String> {
        let mut rt = runtime.lock().await;
        if rt.is_busy() || !rt.pending.is_empty() {
            return Err("会话正在运行或压缩中，或还有排队输入；空闲后再压缩".to_string());
        }
        rt.set_state(AgentRunState::Running);
        Ok(RunOccupancy {
            runtime: runtime.clone(),
            generation: rt.run_generation,
            armed: true,
        })
    }
}

impl RunOccupancy {
    /// 正常收尾：复位 Idle 并撤掉兜底。代数变了（期间新一轮起跑）就不动
    pub async fn release(mut self) {
        self.armed = false;
        let mut rt = self.runtime.lock().await;
        if rt.run_generation == self.generation && rt.is_busy() {
            rt.set_state(AgentRunState::Idle);
        }
    }
}

impl std::fmt::Debug for RunOccupancy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // runtime 本身不可打印；占位凭据值得看的是代数与兜底位
        f.debug_struct("RunOccupancy")
            .field("generation", &self.generation)
            .field("armed", &self.armed)
            .finish()
    }
}

impl Drop for RunOccupancy {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let runtime = self.runtime.clone();
        let generation = self.generation;
        // Drop 里不能 await：交给后台任务复位，保证取消路径也生效
        tokio::spawn(async move {
            let mut rt = runtime.lock().await;
            // 代数变了 = 新一轮已经起跑，这次复位是上一轮的迟到动作，丢掉
            if rt.run_generation != generation || !rt.is_busy() {
                return;
            }
            rt.set_state(AgentRunState::Idle);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::sync::Mutex;

    use crate::agent::inbox::{DeliveryTiming, InputOrigin};
    use crate::agent::message::AgentMessage;
    use crate::agent::runtime::{AgentRuntimeInit, ContextPolicy, RuntimeDeps, UserContext};

    use super::*;

    async fn runtime() -> Arc<Mutex<AgentRuntime>> {
        let deps = RuntimeDeps::new(
            Arc::new(crate::tests::TestSelector::empty()),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );
        Arc::new(Mutex::new(AgentRuntime::new(AgentRuntimeInit {
            id: "main".to_string(),
            context_policy: None,
            window: None,
            global_policy: ContextPolicy::default(),
            user_context: UserContext::default(),
            initial_context: Vec::new(),
            scope_cancel: tokio_util::sync::CancellationToken::new(),
            deps,
        })))
    }

    /// 等到运行位空出来（兜底复位在后台任务里，等它落地；上限到了就按失败报）
    async fn wait_idle(runtime: &Arc<Mutex<AgentRuntime>>) -> AgentRunState {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if !runtime.lock().await.is_busy() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("运行位应在上限内复位");
        runtime.lock().await.state()
    }

    /// 忙或 有排队输入都拒，且拒绝不碰运行态
    #[tokio::test]
    async fn occupy_refuses_a_busy_or_queued_runtime_without_touching_its_state() {
        let runtime = runtime().await;
        runtime.lock().await.set_state(AgentRunState::Running);
        let refused = AgentRuntime::occupy(&runtime)
            .await
            .expect_err("运行中必须拒");
        assert!(refused.contains("正在运行或压缩中"), "{refused}");
        assert_eq!(
            runtime.lock().await.state(),
            AgentRunState::Running,
            "拒绝不改运行位"
        );

        runtime.lock().await.set_state(AgentRunState::Idle);
        runtime.lock().await.enqueue(
            DeliveryTiming::NextTurn,
            "q1".to_string(),
            AgentMessage::user("排队中"),
            1,
            InputOrigin {
                kind: "user".into(),
                id: None,
                display_name: None,
            },
        );
        let refused = AgentRuntime::occupy(&runtime)
            .await
            .expect_err("有排队输入必须拒");
        assert!(refused.contains("排队输入"), "{refused}");
        assert_eq!(runtime.lock().await.state(), AgentRunState::Idle);
    }

    /// 占住后是 Running；release 复位 Idle
    #[tokio::test]
    async fn release_returns_the_runtime_to_idle() {
        let runtime = runtime().await;
        let occupancy = AgentRuntime::occupy(&runtime)
            .await
            .expect("空闲会话应占住");
        assert!(runtime.lock().await.is_busy(), "占住期间算忙");
        occupancy.release().await;
        assert_eq!(runtime.lock().await.state(), AgentRunState::Idle);
    }

    /// 没走到 release 就被丢掉（future 取消 / panic）：Drop 兜底复位
    #[tokio::test]
    async fn dropping_without_release_resets_the_runtime_to_idle() {
        let runtime = runtime().await;
        let occupancy = AgentRuntime::occupy(&runtime)
            .await
            .expect("空闲会话应占住");
        drop(occupancy);
        assert_eq!(wait_idle(&runtime).await, AgentRunState::Idle);
    }

    /// 兜底复位是上一轮的迟到动作时（期间新一轮已起跑），不得把忙碌状态抹成 Idle
    #[tokio::test]
    async fn a_late_drop_does_not_clobber_a_new_run() {
        let runtime = runtime().await;
        let occupancy = AgentRuntime::occupy(&runtime)
            .await
            .expect("空闲会话应占住");
        {
            let mut rt = runtime.lock().await;
            rt.run_generation += 1;
            rt.set_state(AgentRunState::Running);
        }
        drop(occupancy);
        // 给兜底任务跑一次的机会：它必须被代数挡住，什么都不做
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            runtime.lock().await.state(),
            AgentRunState::Running,
            "迟到的复位不得抹掉新一轮的 Running"
        );
    }
}
