//! harness 配置：一套具名的装配预设（业务侧形状）。
//!
//! 形状住在 wem-protocol 的 settings（wem.json 的 agent.harness 段，前端照它渲染
//! 表单），daemon 在 config/translate 里翻成这一份。装配时 spawn_agent 的 harness
//! 参数按名字读到它，翻成子 agent 的配置——harness 配置是组件集的命名预设，
//! 组件集才是装配结果

use std::collections::BTreeMap;

use wem_agent_core::agent::runtime::ContextPolicy;

use crate::agent::catalog::Catalog;
use crate::agent::config::AgentConfig;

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
/// tools 是已经过别名归一的那一份（调用方拿注册表算过）。
pub(crate) fn apply_to(
    config: &mut AgentConfig,
    name: &str,
    harness: &HarnessConfig,
    tools: Option<&[String]>,
    main_tools: &[String],
    sub_tools: &[String],
    catalog: &Catalog,
    global_policy: &ContextPolicy,
) -> Result<(), String> {
    // ─── 先全判完，再落进配置：拒了就是一条都没动 ───────────────
    // 模型名怎么解析只有目录那一份：未注册、端点没声明、裸模型名多端点歧义都在这里点名
    let mut harness_model: Option<String> = None;
    if let Some(model) = harness.model.as_deref() {
        let model = model.trim();
        if model.is_empty() {
            return Err(format!(
                "harness 配置「{name}」的 model 是空的：要跟主 agent 用同一个模型就别写这个字段"
            ));
        }
        let entry = catalog
            .resolve(model)
            .map_err(|error| format!("harness 配置「{name}」的 model 用不了：{error}"))?;
        harness_model = Some(catalog.model_reference(entry));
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
    // ─── 全部通过，落进配置 ────────────────────────────────────
    if let Some(model) = harness_model {
        config.model = model;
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::catalog::EndpointInfo;
    use crate::agent::catalog::declaration::test_model;
    use wem_agent_core::model::EndpointConfig;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    /// 测试目录：一个端点 GLM 声明这些模型
    fn model_catalog(models: &[&str]) -> Catalog {
        Catalog::from_endpoints(vec![(
            EndpointConfig::default(),
            EndpointInfo {
                models: models
                    .iter()
                    .map(|id| test_model(id, None))
                    .collect::<Vec<_>>(),
                ..EndpointInfo::blank("GLM")
            },
        )])
        .expect("测试目录")
    }

    fn models() -> Catalog {
        model_catalog(&["main-model", "cheap-model"])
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
        }
    }

    /// 模型、工具、预算、压缩线都从配置来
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
            &models(),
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
            },
            None,
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &models(),
            &ContextPolicy::default(),
        )
        .expect("空配置什么都不改");

        assert_eq!(config, before);
    }

    /// 越出主 agent 范围的一律拒，且拒了就是一条都没动（不是静默夹掉）
    #[test]
    fn apply_to_rejects_widening_without_touching_the_config() {
        let cases: Vec<(HarnessConfig, Vec<String>, Vec<String>, &str)> = vec![
            (
                HarnessConfig {
                    tools: Some(names(&["shell_exec"])),
                    ..reviewer()
                },
                names(&["shell_exec"]),
                names(&["read_file", "grep"]),
                "超出主 agent 的可用范围",
            ),
            (
                HarnessConfig {
                    tools: Some(names(&["spawn_agent"])),
                    ..reviewer()
                },
                names(&["spawn_agent"]),
                names(&["spawn_agent", "read_file"]),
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
                "预算",
            ),
        ];
        for (harness, tools, main_tools, expected) in cases {
            let mut config = main_config();
            let before = config.clone();
            let error = apply_to(
                &mut config,
                "wide",
                &harness,
                Some(&tools),
                &main_tools,
                &names(&["read_file", "grep", "shell_exec"]),
                &models(),
                &ContextPolicy::default(),
            )
            .expect_err("越权必须拒");
            assert!(error.contains(expected), "{error}");
            assert_eq!(config, before, "拒了就不许改配置（不是静默夹）");
        }
    }

    /// 模型的名字写错时点名并列出可用的
    #[test]
    fn apply_to_names_the_available_models() {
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
            &models(),
            &ContextPolicy::default(),
        )
        .expect_err("未注册的模型必须拒");
        assert!(error.contains("nope-model"), "{error}");
        assert!(error.contains("cheap-model"), "要点名列可用的模型：{error}");
    }

    /// harness 的 model 与 /model 清单同一种写法：`<端点>/<模型>` 与裸模型名都认，
    /// 落进配置的是能唯一指到那个模型的最短写法
    #[test]
    fn apply_to_accepts_full_selections_and_bare_names_alike() {
        let mut config = main_config();
        apply_to(
            &mut config,
            "reviewer",
            &reviewer(),
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &models(),
            &ContextPolicy::default(),
        )
        .expect("裸模型名唯一命中应认");
        assert_eq!(config.model, "cheap-model");

        let mut config = main_config();
        apply_to(
            &mut config,
            "reviewer",
            &HarnessConfig {
                model: Some("GLM/cheap-model".to_string()),
                ..reviewer()
            },
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &models(),
            &ContextPolicy::default(),
        )
        .expect("全名应认");
        assert_eq!(config.model, "cheap-model", "全目录唯一时落裸模型名");
    }

    /// 同名模型声明在两个端点上：裸名有歧义当场点名两家，写全名固定那一家
    #[test]
    fn apply_to_rejects_an_ambiguous_bare_name_by_naming_the_endpoints() {
        let shared = Catalog::from_endpoints(vec![
            (
                EndpointConfig::default(),
                EndpointInfo {
                    models: vec![test_model("cheap-model", None)],
                    ..EndpointInfo::blank("official")
                },
            ),
            (
                EndpointConfig::default(),
                EndpointInfo {
                    models: vec![test_model("cheap-model", None)],
                    ..EndpointInfo::blank("gateway")
                },
            ),
        ])
        .expect("同名模型两端点并存");

        let mut config = main_config();
        let error = apply_to(
            &mut config,
            "reviewer",
            &reviewer(),
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &shared,
            &ContextPolicy::default(),
        )
        .expect_err("裸名多命中必须拒");
        assert!(error.contains("reviewer"), "{error}");
        assert!(error.contains("official"), "{error}");
        assert!(error.contains("gateway"), "{error}");

        let mut config = main_config();
        apply_to(
            &mut config,
            "reviewer",
            &HarnessConfig {
                model: Some("gateway/cheap-model".to_string()),
                ..reviewer()
            },
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &shared,
            &ContextPolicy::default(),
        )
        .expect("写全名固定那一家");
        assert_eq!(config.model, "gateway/cheap-model", "多家声明时配置存全名");
    }

    /// 带 `[1M]` 这类标注的模型：harness 写裸名（去掉标注的名字）照样认，落进配置的是
    /// 声明的那个名字（带标注）
    #[test]
    fn apply_to_matches_models_with_a_context_annotation() {
        let mut config = main_config();
        apply_to(
            &mut config,
            "reviewer",
            &reviewer(),
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &model_catalog(&["main-model", "cheap-model[1M]"]),
            &ContextPolicy::default(),
        )
        .expect("标注是展示约定，harness 写纯名应认");
        assert_eq!(config.model, "cheap-model[1M]");
    }

    /// 写了 model 字段却没填名字是笔误：删掉这个字段才是「跟主 agent 用同一个」
    #[test]
    fn apply_to_rejects_an_empty_model_field_by_name() {
        let mut config = main_config();
        let before = config.clone();
        let error = apply_to(
            &mut config,
            "reviewer",
            &HarnessConfig {
                model: Some("  ".to_string()),
                ..reviewer()
            },
            Some(&names(&["read_file", "grep"])),
            &names(&["read_file", "grep", "shell_exec"]),
            &names(&["read_file", "grep", "shell_exec"]),
            &models(),
            &ContextPolicy::default(),
        )
        .expect_err("空的 model 字段必须拒");
        assert!(error.contains("reviewer"), "{error}");
        assert!(error.contains("model"), "{error}");
        assert!(error.contains("别写这个字段"), "{error}");
        assert_eq!(config.model, before.model, "拒了就是一条都没动");
    }
}
