//! 环境 — 采集（git/文档/IDE）+ 初始快照 + 变化 update 注入
//!
//! 注入规则（频率 × 时效敏感性两维）：
//! - 首次组装：低频项快照进 system 静态段（缓存友好）
//! - 变化时：<environment-update> 消息注入会话流（actor=system，受控追加）
//! - 时间：不注入（current_time 工具自查）

use crate::agent::context::probe::EnvironmentProbe;
use crate::agent::prompt::EnvironmentSnapshot;
use crate::agent::runtime::UserContext;

/// 采集环境快照（git 状态 + 工作目录；IDE 部分由调用方从 UserContext 填充）
pub(crate) async fn collect_environment(
    probe: &std::sync::Arc<dyn EnvironmentProbe>,
    working_dir: &std::path::Path,
    user_context: &UserContext,
    agents: String,
    permission_bypass: bool,
) -> EnvironmentSnapshot {
    // 采集与缓存策略都在探针实现里（业务）；这里只做异步包装
    //（探针可能跑子进程，不占 runtime 线程）
    let dir = working_dir.to_path_buf();
    let probe = probe.clone();
    let (git_branch, git_dirty_files) =
        match tokio::task::spawn_blocking(move || probe.git_status(&dir)).await {
            Ok(status) => status,
            // 探针 panic 与「这里不是 git 目录」是两件事：不记一笔，模型看到的
            // 环境就凭空少了分支与未提交数，排查时查不到原因
            Err(error) => {
                tracing::warn!(%error, "git 状态采集没跑完，本次环境快照按非 git 目录呈现");
                (None, 0)
            }
        };
    EnvironmentSnapshot {
        working_dir: working_dir.to_string_lossy().into_owned(),
        git_branch,
        git_dirty_files,
        permission_bypass,

        ide_context: user_context.ide_context.clone(),
        agents,
    }
}

// 环境块的措辞（初始段 / 变化段）在 AssemblyPrompt 实现：快照只有事实，渲染归文案

#[cfg(test)]
mod tests {
    use super::*;

    /// 快照整体比较（diff_environment 的口径）：ide_context 变化必须触发差异
    #[test]
    fn ide_context_change_differs_snapshot() {
        let base = EnvironmentSnapshot {
            working_dir: "/p".into(),
            ..Default::default()
        };
        let with_ide = EnvironmentSnapshot {
            working_dir: "/p".into(),
            ide_context: Some("x".into()),
            ..Default::default()
        };
        assert_ne!(base, with_ide);
    }
}
