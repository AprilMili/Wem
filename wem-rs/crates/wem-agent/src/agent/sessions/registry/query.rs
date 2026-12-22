//! 会话表的信息查询与全局操作：摘要列表、配置热重载、模型名单、统计。

use super::*;

impl SessionRegistry {
    // ─── 信息查询（DB 索引行）────────────────────────────────

    /// 会话摘要列表（DB 索引行；folder 过滤：None=全部）
    pub fn list_session_summaries(
        &self,
        folder: Option<&str>,
    ) -> Result<Vec<SessionSummary>, String> {
        let Some(db) = self.deps.db.as_ref() else {
            return Ok(Vec::new());
        };
        crate::repo::session_repo::list_session_summaries(db, folder)
            .map_err(|error| format!("读取会话列表失败：{error}"))
    }

    // ─── 全局操作 ────────────────────────────────────────────

    /// 热重载：目录与钩子先全部重建，任一步失败全部保留旧态；全成才换句柄——
    /// 目录快照、产品设置、钩子三份一起换，读的一方不会拿到「新目录配旧钩子」
    /// 的组合超过一拍。生效语义：下一轮执行（正在跑的不中断）。配置文件的
    /// 读取是 daemon 的职责。经 SessionDeps 的共享句柄替换——全部 Session 立即可见
    pub fn reload(
        &self,
        model: &ModelSettings,
        settings: &SessionSettings,
    ) -> Result<ReloadSummary, String> {
        let fresh = CatalogSnapshot::build(model)?;
        let summary = ReloadSummary {
            model: model.model.clone(),
            default_provider: fresh
                .catalog
                .default_entry()
                .map(|e| e.info.id.clone())
                .unwrap_or_default(),
            provider_count: fresh.catalog.provider_count(),
            max_tokens: model.max_tokens,
        };
        let hooks = Arc::new(wem_agent_core::agent::hook::HookEngine::new(
            settings.hooks.clone().into_iter().map(Into::into).collect(),
        ));
        // 提交阶段：构建全成之后才换句柄。目录与设置各自整份原子；钩子句柄最后换：
        // 中间读到的最多是「新目录配旧钩子」，钩子只会晚一拍生效，不会拿着新钩子配旧模型
        replace_catalog(&self.deps.catalog, fresh);
        replace_settings(&self.deps.settings, settings.clone());
        self.deps.hooks.replace(hooks);
        Ok(summary)
    }

    pub fn list_models(&self) -> Vec<String> {
        load_catalog(&self.deps.catalog).catalog.list_models()
    }

    /// 模型清单（agent.model.list 的每条）：选择串 + 会话跟随下层时这个模型的生效档
    /// 能选的档。合流与取接口同一处，所以 /model 浮层显示的就是设回 None 后会发的那一档
    pub fn model_choices(&self) -> Vec<crate::agent::catalog::ModelChoice> {
        load_catalog(&self.deps.catalog).catalog.model_choices()
    }

    /// 当前这一版的选择串（`[agent].model` 的形状：`<端点或路由>/<模型>`）；
    /// 没配选择就回第一条已注册模型的名字
    pub fn model_selection(&self) -> String {
        let current = load_catalog(&self.deps.catalog);
        match current.catalog.default_selection() {
            Some(selection) => {
                let head = match &selection.path {
                    crate::agent::catalog::ModelSelectionPath::Route(name) => name,
                    crate::agent::catalog::ModelSelectionPath::Endpoint(id) => id,
                };
                format!("{head}/{}", selection.model)
            }
            None => current
                .catalog
                .default_entry()
                .map(|entry| entry.model().to_string())
                .unwrap_or_default(),
        }
    }

    pub fn stats(&self) -> crate::agent::stats::StatsSnapshot {
        self.deps.stats.snapshot()
    }

    /// 新建会话的默认 Run 预算：从当前设置快照读，热重载后新建的会话即用新值
    pub fn default_budget_tokens(&self) -> Option<u64> {
        load_settings(&self.deps.settings).budget_tokens
    }
}
