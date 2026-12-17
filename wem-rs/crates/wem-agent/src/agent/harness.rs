//! harness 配置：一套具名的装配预设（业务侧形状）。
//!
//! 形状住在 wem-protocol 的 settings（wem.json 的 agent.harness 段，前端照它渲染
//! 表单），daemon 在 config/kernel 里翻成这一份。装配时 spawn_agent 的 harness
//! 参数按名字读到它，翻成子 agent 的配置与压缩策略——harness 配置是 RuntimeDeps
//! 的命名预设，RuntimeDeps 才是装配结果。

use std::collections::BTreeMap;
use std::sync::Arc;

use wem_agent_core::agent::context::ContextPolicy;
use wem_agent_core::agent::context::compaction::{CompactionStrategy, ThresholdStrategy};

use crate::agent::config::AgentConfig;

/// core 自带的压缩策略：压缩线、热区、窗口一半那套判据
pub const THRESHOLD_STRATEGY: &str = "threshold";

/// 配置里能写出来的压缩策略名。校验（拒绝未知名）与装配（按名选实现）都从这里取
pub const COMPACTION_STRATEGIES: &[&str] = &[THRESHOLD_STRATEGY];

/// 按名取压缩策略的实现。None = 不认识这个名字——校验期就该拦住，装配期是兜底
pub fn compaction_strategy(name: &str) -> Option<Arc<dyn CompactionStrategy>> {
    match name {
        THRESHOLD_STRATEGY => Some(Arc::new(ThresholdStrategy)),
        _ => None,
    }
}

/// 一套具名的 harness 配置：这次装配要什么。字段全可缺省，缺省 = 沿用主 agent 那份
#[derive(Debug, Clone, PartialEq)]
pub struct HarnessConfig {
    /// 模型名；None = 跟主 agent 用同一个
    pub model: Option<String>,
    /// 工具白名单（规范名）；None = 继承主 agent 的可用范围
    pub tools: Option<Vec<String>>,
    /// 角色说明：接在子 agent 的身份段之后进 system
    pub prompt: Option<String>,
    /// 单次 Run 的 token 预算；None = 跟主 agent 一样
    pub budget_tokens: Option<u64>,
    /// 压缩线；None = 用主 agent 的策略
    pub compact_threshold: Option<f32>,
    /// 压缩策略名；None = core 的默认（阈值策略）
    pub compaction_strategy: Option<String>,
}

/// 配置名 → 一套配置。名字就是 spawn_agent 的 harness 参数写的那个词
#[derive(Debug, Clone, Default)]
pub struct HarnessConfigTable(BTreeMap<String, HarnessConfig>);

impl HarnessConfigTable {
    pub fn new(configs: BTreeMap<String, HarnessConfig>) -> Self {
        Self(configs)
    }

    pub fn get(&self, name: &str) -> Option<&HarnessConfig> {
        self.0.get(name)
    }

    /// 全部名字（字典序）——报错时点名「可用的有」
    pub fn names(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}

/// 把一份 harness 配置装到子 agent 的配置上。
///
/// 收窄不许破：工具白名单与预算都必须落在主 agent 的范围之内，越出去直接拒——
/// 静默夹掉等于让人以为配上了。工具还必须在子 agent 拿得到的那一集里：不在的话
/// 写下来也永远不会出现在声明面，用户只会以为它生效了。
///
/// `tools` 是已经过别名归一的那一份（调用方拿注册表算过）。
pub(crate) fn apply_to(
    config: &mut AgentConfig,
    name: &str,
    harness: &HarnessConfig,
    tools: Option<&[String]>,
    main_tools: &[String],
    sub_tools: &[String],
    models: &[String],
    global_policy: &ContextPolicy,
) -> Result<(), String> {
    // ─── 先全判完，再落进配置：拒了就是一条都没动 ───────────────
    if let Some(model) = harness.model.as_deref()
        && !models.iter().any(|registered| registered == model)
    {
        return Err(format!(
            "harness 配置「{name}」的模型「{model}」未注册；可用的有：{}",
            list_or_none(models)
        ));
    }
    if let Some(tools) = tools {
        if tools.is_empty() {
            return Err(format!(
                "harness 配置「{name}」的 tools 里没有一个已注册的工具"
            ));
        }
        let beyond_main: Vec<&str> = tools
            .iter()
            .map(String::as_str)
            .filter(|tool| !main_tools.iter().any(|name| name == tool))
            .collect();
        if !beyond_main.is_empty() {
            return Err(format!(
                "harness 配置「{name}」的 tools 超出主 agent 的可用范围：{}（子 agent 只能是主 agent 的子集）",
                beyond_main.join("、")
            ));
        }
        let unreachable: Vec<&str> = tools
            .iter()
            .map(String::as_str)
            .filter(|tool| !sub_tools.iter().any(|name| name == tool))
            .collect();
        if !unreachable.is_empty() {
            return Err(format!(
                "harness 配置「{name}」的 tools 里有些工具子 agent 拿不到：{}",
                unreachable.join("、")
            ));
        }
    }
    if let Some(budget) = harness.budget_tokens
        && let Some(main_budget) = config.budget_tokens
        && budget > main_budget
    {
        return Err(format!(
            "harness 配置「{name}」的预算 {budget} 超过主 agent 的 {main_budget}：预算只能更紧，不能更宽"
        ));
    }
    if let Some(strategy) = harness.compaction_strategy.as_deref()
        && compaction_strategy(strategy).is_none()
    {
        return Err(format!(
            "harness 配置「{name}」的压缩策略「{strategy}」不认识；可用的有：{}",
            COMPACTION_STRATEGIES.join("、")
        ));
    }
    // ─── 全部通过，落进配置 ────────────────────────────────────
    if let Some(model) = harness.model.as_deref() {
        config.model = model.to_string();
    }
    if let Some(tools) = tools {
        config.allowed_tools = tools.to_vec();
    }
    if let Some(budget) = harness.budget_tokens {
        config.budget_tokens = Some(budget);
    }
    if let Some(threshold) = harness.compact_threshold {
        let base = config
            .context_policy
            .clone()
            .unwrap_or_else(|| global_policy.clone());
        config.context_policy = Some(ContextPolicy {
            compact_threshold: threshold,
            ..base
        });
    }
    if let Some(strategy) = harness.compaction_strategy.as_deref() {
        config.compaction_strategy = Some(strategy.to_string());
    }
    Ok(())
}

fn list_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "（一个也没有）".to_string()
    } else {
        names.join("、")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::config::AgentConfig;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn main_config() -> AgentConfig {
        AgentConfig {
            model: "main-model".to_string(),
            budget_tokens: Some(100_000),
            allowed_tools: names(&["read_file", "grep", "shell_exec"]),
            ..Default::default()
        }
    }

    fn reviewer() -> HarnessConfig {
        HarnessConfig {
            model: Some("cheap-model".to_string()),
            tools: Some(names(&["read_file", "grep"])),
            prompt: Some("只读评审".to_string()),
            budget_tokens: Some(40_000),
            compact_threshold: Some(0.6),
            compaction_strategy: Some(THRESHOLD_STRATEGY.to_string()),
        }
    }

    /// 模型、工具、预算、压缩线、压缩策略都从配置来
    #[test]
    fn apply_to_installs_model_tools_budget_and_compaction() {
        let mut config = main_config();
        apply_to(
            &mut config,
            "reviewer",
            &reviewer(),
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["main-model", "cheap-model"]),
            &ContextPolicy::default(),
        )
        .expect("合法配置应装上");

        assert_eq!(config.model, "cheap-model");
        assert_eq!(config.allowed_tools, names(&["read_file", "grep"]));
        assert_eq!(config.budget_tokens, Some(40_000));
        assert_eq!(
            config
                .context_policy
                .as_ref()
                .map(|policy| policy.compact_threshold),
            Some(0.6)
        );
        assert_eq!(
            config.compaction_strategy.as_deref(),
            Some(THRESHOLD_STRATEGY)
        );
    }

    /// 缺省字段沿用主 agent 那份：写了的才改
    #[test]
    fn apply_to_leaves_everything_else_alone() {
        let mut config = main_config();
        let before = config.clone();
        apply_to(
            &mut config,
            "empty",
            &HarnessConfig {
                model: None,
                tools: None,
                prompt: None,
                budget_tokens: None,
                compact_threshold: None,
                compaction_strategy: None,
            },
            None,
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["main-model"]),
            &ContextPolicy::default(),
        )
        .expect("空配置什么都不改");

        assert_eq!(config, before);
    }

    /// 越出主 agent 范围的一律拒，且拒了就是一条都没动（不是静默夹掉）
    #[test]
    fn apply_to_rejects_widening_without_touching_the_config() {
        let cases: Vec<(HarnessConfig, Vec<String>, Vec<String>, Vec<String>, &str)> = vec![
            (
                HarnessConfig {
                    tools: Some(names(&["shell_exec"])),
                    ..reviewer()
                },
                names(&["shell_exec"]),
                names(&["read_file", "grep"]),
                names(&["main-model", "cheap-model"]),
                "超出主 agent 的可用范围",
            ),
            (
                HarnessConfig {
                    tools: Some(names(&["spawn_agent"])),
                    ..reviewer()
                },
                names(&["spawn_agent"]),
                names(&["spawn_agent", "read_file"]),
                names(&["main-model", "cheap-model"]),
                "子 agent 拿不到",
            ),
            (
                HarnessConfig {
                    // 主 agent 十万，这份写二十万：预算只能更紧
                    budget_tokens: Some(200_000),
                    ..reviewer()
                },
                names(&["read_file", "grep"]),
                names(&["read_file", "grep", "shell_exec"]),
                names(&["main-model", "cheap-model"]),
                "预算",
            ),
        ];
        for (harness, tools, main_tools, models, expected) in cases {
            let mut config = main_config();
            let before = config.clone();
            let error = apply_to(
                &mut config,
                "wide",
                &harness,
                Some(&tools),
                &main_tools,
                &names(&["read_file", "grep", "shell_exec"]),
                &models,
                &ContextPolicy::default(),
            )
            .expect_err("越权必须拒");
            assert!(error.contains(expected), "{error}");
            assert_eq!(config, before, "拒了就不许改配置（不是静默夹）");
        }
    }

    /// 模型与压缩策略的名字写错时点名并列出可用的
    #[test]
    fn apply_to_names_the_available_models_and_compaction_strategies() {
        let mut config = main_config();
        let error = apply_to(
            &mut config,
            "reviewer",
            &HarnessConfig {
                model: Some("nope-model".to_string()),
                ..reviewer()
            },
            Some(&names(&["read_file"])),
            &names(&["read_file"]),
            &names(&["read_file"]),
            &names(&["main-model", "cheap-model"]),
            &ContextPolicy::default(),
        )
        .expect_err("未注册的模型必须拒");
        assert!(error.contains("nope-model"), "{error}");
        assert!(error.contains("cheap-model"), "要点名列可用的模型：{error}");

        let mut config = main_config();
        let error = apply_to(
            &mut config,
            "reviewer",
            &HarnessConfig {
                compaction_strategy: Some("magic".to_string()),
                ..reviewer()
            },
            Some(&names(&["read_file"])),
            &names(&["read_file"]),
            &names(&["read_file"]),
            &names(&["main-model", "cheap-model"]),
            &ContextPolicy::default(),
        )
        .expect_err("不认识的压缩策略必须拒");
        assert!(error.contains("magic"), "{error}");
        assert!(
            error.contains(THRESHOLD_STRATEGY),
            "要点名可用的策略：{error}"
        );
    }

    /// 名字只有一份清单：配置里能写的每个策略名都取得到实现
    #[test]
    fn every_advertised_compaction_strategy_resolves() {
        for name in COMPACTION_STRATEGIES {
            assert!(
                compaction_strategy(name).is_some(),
                "清单里的「{name}」取不到实现"
            );
        }
        assert!(compaction_strategy("magic").is_none());
    }
}
