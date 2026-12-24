//! harness 配置：装一个子 agent 要什么（业务侧形状）。
//!
//! 同一个形状有两个来处。具名预设存在 wem.json 的 agent.harness 段：形状住在
//! wem-protocol 的 settings（前端照它渲染表单），daemon 在 config/translate 里翻成这一份，
//! spawn_agent 的 harness 参数按名字读它。内联配置由 spawn_agent 的 config 参数当场给，
//! 这一份类型自己就是工具 schema 里的那个形状。两个来处走同一条 check / apply：check
//! 纯查（出生检查 birth_check 调它，越界的全部点名），apply 只落——有 Error 就不会
//! 走到 apply。装下来的是子 agent 的会话级设置（模型、思考档）与出生事实（工具名单、
//! 预算、身份段）。harness 配置说的是这次要装什么，组件集才是装配结果

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use wem_agent_core::model::ThinkingLevel;

use crate::agent::assembly::{Finding, Level};
use crate::agent::catalog::Catalog;
use crate::agent::config::{BirthRecord, SessionAgentSettings};
use crate::agent::sessions::tool_allowlist::sub_agent_can_have;
use crate::agent::tools::ToolRegistry;

/// 一套 harness 配置：这次装配要什么。字段全可缺省，缺省 = 沿用主 agent 那份。
/// 具名预设与内联配置共用这一个形状：反序列化与 schema 给 spawn_agent 的 config 参数用
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct HarnessConfig {
    /// 模型名；None = 跟主 agent 用同一个
    #[serde(default)]
    pub model: Option<String>,
    /// 思考档位；None = 跟主 agent 一样。不参与「只能更紧」：要的档模型不支持时
    /// 照常夹取并进自检
    #[serde(default)]
    pub thinking: Option<ThinkingLevel>,
    /// 工具白名单（规范名或别名）；None = 继承主 agent 的可用范围
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// 角色说明：接在子 agent 的身份段之后进 system
    #[serde(default)]
    pub prompt: Option<String>,
    /// 单次 Run 的 token 预算；None = 跟主 agent 一样
    #[serde(default)]
    pub budget_tokens: Option<u64>,
}

impl HarnessConfig {
    /// 与主 agent 范围无关的形状检查：写了字段却没填，或者把「不限」写成了 0。
    /// name 是这份配置在报错里的名字（具名预设的名字，或内联配置的参数名）。
    /// 读配置（daemon 的 validate）与出生检查（check）都调这一份。
    /// 返回全部问题，报几条由调用方定：读配置只报第一条（一条错文案就够占一屏），
    /// 出生检查全报（一次改齐）
    pub fn field_problems(&self, name: &str) -> Vec<String> {
        let mut problems = Vec::new();
        // 「没有」不写成 0：预算写 0 是笔误，不是「不限」（不限就不写这个字段）
        if self.budget_tokens == Some(0) {
            problems.push(format!(
                "harness 配置「{name}」的 budget_tokens=0 不成立：不限预算就别写这个字段，要限就给一个正数"
            ));
        }
        // 写了字段却没填内容是笔误，与 model 那条同理：apply 会跳过空的角色说明，不拒就等于
        // 静默夹掉
        if self
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.trim().is_empty())
        {
            problems.push(format!(
                "harness 配置「{name}」的 prompt 是空的：不要角色说明就别写这个字段"
            ));
        }
        problems
    }
}

/// 派发时 harness 配置的来处。两处互斥由类型保证：一个值只能是其中一处
pub enum HarnessSource {
    /// wem.json 的 agent.harness 段里的一份具名预设
    Preset(String),
    /// spawn_agent 的 config 参数当场给的一份：形状同具名预设，只是没存进配置
    Inline(HarnessConfig),
}

/// 一条 harness 配置和它在报错里的名字：具名预设是 wem.json 里那份的名字，内联配置是
/// spawn_agent 的参数名 config。名字跟着配置走，校验与文案不用各收一个参数
#[derive(Debug, Clone, Copy)]
pub struct NamedHarness<'a> {
    pub name: &'a str,
    pub config: &'a HarnessConfig,
}

/// 内联配置在报错里的名字：就是它在 spawn_agent 里的参数名，模型对着自己那次调用
/// 一眼对得上是哪一份越了界
pub const INLINE_CONFIG_NAME: &str = "config";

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

/// 收窄校验要对齐的主 agent 此刻的范围（从它的运行时读）：两份名单与预算。
/// 允许名单 None = 全部注册的工具
#[derive(Debug, Clone, Copy)]
pub struct MainScope<'a> {
    pub allowed_tools: Option<&'a [String]>,
    pub denied_tools: &'a [String],
    pub budget_tokens: Option<u64>,
}

/// 纯查：一份 harness 配置能不能装到一个子 agent 上。全部越界项一起交回，都是 Error。
/// 报错里的名字由 NamedHarness 带着：具名预设是它的名字，内联配置是它的参数名
///
/// 收窄不许破：工具白名单与预算都必须落在主 agent 的范围之内——静默夹掉等于让人
/// 以为配上了。工具还必须在子 agent 拿得到的那一集里：不在的话写下来也永远不会出现
/// 在声明面，用户只会以为它生效了。
///
/// 主 agent 的可用范围按它此刻的两份名单算（允许名单 None = 全部注册的工具），
/// 子 agent 拿得到的按 tool_allowlist 的清单算
pub(crate) fn check(
    named: &NamedHarness<'_>,
    registry: &ToolRegistry,
    catalog: &Catalog,
    main: &MainScope<'_>,
) -> Vec<Finding> {
    let (name, harness) = (named.name, named.config);
    let mut findings = Vec::new();
    let mut refuse = |message: String| {
        findings.push(Finding {
            level: Level::Error,
            message,
        });
    };
    // 模型名怎么解析只有目录那一份：未注册、端点没声明、裸模型名多端点歧义都在这里点名
    if let Some(model_name) = harness.model.as_deref() {
        let model_name = model_name.trim();
        if model_name.is_empty() {
            refuse(format!(
                "harness 配置「{name}」的 model 是空的：要跟主 agent 用同一个模型就别写这个字段"
            ));
        } else if let Err(reason) = catalog.resolve(model_name) {
            refuse(format!("harness 配置「{name}」的 model 用不了：{reason}"));
        }
    }
    if let Some(requested) = &harness.tools {
        // 别名在这里归一；不在册的名字不静默剔掉——带着有空缺的名单出生等于能力缺失
        let mut unknown = Vec::new();
        let canonical = registry.resolve_names(requested, |tool| unknown.push(tool.to_string()));
        if !unknown.is_empty() {
            refuse(format!(
                "harness 配置「{name}」的 tools 里有不在注册表的名字：{}；可用的有：{}",
                unknown.join("、"),
                registry.all_names().join("、")
            ));
        }
        if canonical.is_empty() {
            refuse(format!(
                "harness 配置「{name}」的 tools 里没有一个已注册的工具"
            ));
        } else {
            let main_range = main_range(registry, main);
            let beyond_main: Vec<&str> = canonical
                .iter()
                .map(String::as_str)
                .filter(|tool| !main_range.iter().any(|name| name == tool))
                .collect();
            if !beyond_main.is_empty() {
                refuse(format!(
                    "harness 配置「{name}」的 tools 超出主 agent 的可用范围：{}（子 agent 只能是主 agent 的子集）",
                    beyond_main.join("、")
                ));
            }
            let unreachable: Vec<&str> = canonical
                .iter()
                .map(String::as_str)
                .filter(|tool| !sub_agent_can_have(registry, tool))
                .collect();
            if !unreachable.is_empty() {
                refuse(format!(
                    "harness 配置「{name}」的 tools 里有些工具子 agent 拿不到：{}",
                    unreachable.join("、")
                ));
            }
        }
    }
    if let Some(budget) = harness.budget_tokens
        && let Some(main_budget) = main.budget_tokens
        && budget > main_budget
    {
        refuse(format!(
            "harness 配置「{name}」的预算 {budget} 超过主 agent 的 {main_budget}：预算只能更紧，不能更宽"
        ));
    }
    // 与主 agent 范围无关的形状规则只有 field_problems 一份：具名预设读配置时已按同一条
    // 文案拒过，这里兜的是当场给的内联配置
    for problem in harness.field_problems(name) {
        refuse(problem);
    }
    findings
}

/// 落配置：模型与思考档进会话级设置，工具名单、预算与角色说明进出生事实。
/// 不判——调用方先 birth_check（它调 check），有 Error 就不会走到这里。
/// 模型引用的写法与别名归一和 check 同一份：都是对同一份目录快照与注册表的纯查
pub(crate) fn apply(
    settings: &mut SessionAgentSettings,
    birth: &mut BirthRecord,
    harness: &HarnessConfig,
    registry: &ToolRegistry,
    catalog: &Catalog,
) {
    if let Some(model_name) = harness.model.as_deref() {
        let entry = catalog
            .resolve(model_name.trim())
            .expect("birth_check 先调过 harness::check：模型解不出来就到不了这里，同一份目录快照上再解一次只会是同一结果");
        settings.model = catalog.model_reference(entry);
    }
    if let Some(thinking) = harness.thinking {
        settings.thinking = Some(thinking);
    }
    if let Some(requested) = &harness.tools {
        birth.allowed_tools = Some(registry.canonicalize_names(requested));
    }
    if let Some(budget) = harness.budget_tokens {
        birth.budget_tokens = Some(budget);
    }
    if let Some(role) = harness.prompt.as_deref().map(str::trim) {
        birth.system_prompt_override = Some(append_role(birth.system_prompt_override.take(), role));
    }
}

/// 主 agent 此刻的可用范围：允许名单（None = 全部注册的）减去拒绝名单
fn main_range(registry: &ToolRegistry, main: &MainScope<'_>) -> Vec<String> {
    let mut range = match main.allowed_tools {
        Some(allowed) => allowed.to_vec(),
        None => registry.all_names(),
    };
    range.retain(|name| !main.denied_tools.iter().any(|denied| denied == name));
    range
}

/// 身份段后面接上 harness 配置给的角色说明。身份段不能丢——子 agent 得知道
/// 上级是谁；这一句只是加在它后面
fn append_role(identity: Option<String>, role: &str) -> String {
    match identity {
        Some(identity) => format!("{identity}\n\n{role}"),
        None => role.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::agent::catalog::EndpointInfo;
    use crate::agent::catalog::declaration::test_model;
    use crate::agent::tools::{Tool, ToolContext, ToolResult};
    use wem_agent_core::model::ThinkingLevel::High;
    use wem_provider::EndpointConfig;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    /// 只有名字的探针工具：名单的用例只看名字，不执行；别名喂给注册表的别名表
    struct Probe {
        name: &'static str,
        aliases: &'static [&'static str],
    }

    #[async_trait::async_trait]
    impl Tool for Probe {
        fn name(&self) -> &str {
            self.name
        }
        fn description(&self) -> &str {
            "名单探针"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn aliases(&self) -> &'static [&'static str] {
            self.aliases
        }
        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "probe".to_string()
        }
        async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> ToolResult {
            ToolResult::ok("ok")
        }
    }

    /// 测试工具箱：子 agent 清单里的三样加回传通道，再加只属于主 agent 的派发工具；
    /// read_file 另有别名 read
    fn registry() -> ToolRegistry {
        let registry = ToolRegistry::new();
        registry.register_runtime(Arc::new(Probe {
            name: "read_file",
            aliases: &["read"],
        }));
        for name in ["grep", "shell_exec", "send_to_main", "spawn_agent"] {
            registry.register_runtime(Arc::new(Probe { name, aliases: &[] }));
        }
        registry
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

    fn main_settings() -> SessionAgentSettings {
        SessionAgentSettings {
            model: "main-model".to_string(),
            ..Default::default()
        }
    }

    fn main_birth() -> BirthRecord {
        BirthRecord {
            budget_tokens: Some(100_000),
            ..Default::default()
        }
    }

    /// 主 agent 没有允许名单（全部）、预算十万；拒绝名单由用例给
    fn scope<'a>(main_denied: &'a [String]) -> MainScope<'a> {
        MainScope {
            allowed_tools: None,
            denied_tools: main_denied,
            budget_tokens: Some(100_000),
        }
    }

    fn reviewer() -> HarnessConfig {
        HarnessConfig {
            model: Some("cheap-model".to_string()),
            thinking: Some(High),
            tools: Some(names(&["read_file", "grep"])),
            prompt: Some("只读评审".to_string()),
            budget_tokens: Some(40_000),
        }
    }

    /// check 的名字与配置一起传：具名预设是配置里的名字，内联配置是参数名
    fn named<'a>(name: &'a str, config: &'a HarnessConfig) -> NamedHarness<'a> {
        NamedHarness { name, config }
    }

    /// check 没有发现，apply 把每个字段落到它该在的地方：模型与思考档进会话级设置，
    /// 工具、预算、角色说明进出生事实；角色说明接在身份段后面，身份段不丢
    #[test]
    fn check_passes_and_apply_installs_every_field_in_one_place() {
        let registry = registry();
        let catalog = models();
        let denied = names(&["send_to_main"]);
        let mut settings = main_settings();
        let mut birth = BirthRecord {
            system_prompt_override: Some("身份段".to_string()),
            ..main_birth()
        };
        assert!(
            check(
                &named("reviewer", &reviewer()),
                &registry,
                &catalog,
                &scope(&denied)
            )
            .is_empty(),
            "合法配置不该有发现"
        );
        apply(&mut settings, &mut birth, &reviewer(), &registry, &catalog);

        assert_eq!(
            settings,
            SessionAgentSettings {
                model: "cheap-model".to_string(),
                thinking: Some(High),
                ..Default::default()
            }
        );
        assert_eq!(
            birth,
            BirthRecord {
                system_prompt_override: Some("身份段\n\n只读评审".to_string()),
                budget_tokens: Some(40_000),
                allowed_tools: Some(names(&["read_file", "grep"])),
                ..main_birth()
            }
        );
    }

    /// 缺省字段沿用主 agent 那份：写了的才改
    #[test]
    fn apply_leaves_everything_else_alone() {
        let registry = registry();
        let catalog = models();
        let denied = names(&["send_to_main"]);
        let mut settings = main_settings();
        let mut birth = main_birth();
        let empty = HarnessConfig {
            model: None,
            thinking: None,
            tools: None,
            prompt: None,
            budget_tokens: None,
        };
        assert!(
            check(
                &named("empty", &empty),
                &registry,
                &catalog,
                &scope(&denied)
            )
            .is_empty()
        );
        let before = (settings.clone(), birth.clone());
        apply(&mut settings, &mut birth, &empty, &registry, &catalog);
        assert_eq!((settings, birth), before);
    }

    /// 模型的名字写错时点名并列出可用的
    #[test]
    fn check_names_the_available_models() {
        let registry = registry();
        let denied = names(&["send_to_main"]);
        let findings = check(
            &named(
                "reviewer",
                &HarnessConfig {
                    model: Some("nope-model".to_string()),
                    ..reviewer()
                },
            ),
            &registry,
            &models(),
            &scope(&denied),
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].level, Level::Error);
        assert!(findings[0].message.contains("nope-model"), "{findings:?}");
        assert!(
            findings[0].message.contains("cheap-model"),
            "要点名列可用的模型：{findings:?}"
        );
    }

    /// harness 的 model 与 /model 清单同一种写法：`<端点>/<模型>` 与裸模型名都认，
    /// 落进配置的是能唯一指到那个模型的最短写法
    #[test]
    fn full_selections_and_bare_names_alike_resolve_to_the_shortest_reference() {
        let registry = registry();
        let catalog = models();
        let denied = names(&["send_to_main"]);

        let mut settings = main_settings();
        let mut birth = main_birth();
        assert!(
            check(
                &named("reviewer", &reviewer()),
                &registry,
                &catalog,
                &scope(&denied)
            )
            .is_empty()
        );
        apply(&mut settings, &mut birth, &reviewer(), &registry, &catalog);
        assert_eq!(settings.model, "cheap-model", "裸模型名唯一命中");

        let mut settings = main_settings();
        let full = HarnessConfig {
            model: Some("GLM/cheap-model".to_string()),
            ..reviewer()
        };
        assert!(
            check(
                &named("reviewer", &full),
                &registry,
                &catalog,
                &scope(&denied)
            )
            .is_empty()
        );
        apply(&mut settings, &mut birth, &full, &registry, &catalog);
        assert_eq!(settings.model, "cheap-model", "全目录唯一时落裸模型名");
    }

    /// 同名模型声明在两个端点上：裸名有歧义当场点名两家，写全名固定那一家
    #[test]
    fn an_ambiguous_bare_name_is_rejected_by_naming_the_endpoints() {
        let registry = registry();
        let denied = names(&["send_to_main"]);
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

        let findings = check(
            &named("reviewer", &reviewer()),
            &registry,
            &shared,
            &scope(&denied),
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].message.contains("reviewer"), "{findings:?}");
        assert!(findings[0].message.contains("official"), "{findings:?}");
        assert!(findings[0].message.contains("gateway"), "{findings:?}");

        let mut settings = main_settings();
        let mut birth = main_birth();
        let pinned = HarnessConfig {
            model: Some("gateway/cheap-model".to_string()),
            ..reviewer()
        };
        assert!(
            check(
                &named("reviewer", &pinned),
                &registry,
                &shared,
                &scope(&denied)
            )
            .is_empty()
        );
        apply(&mut settings, &mut birth, &pinned, &registry, &shared);
        assert_eq!(
            settings.model, "gateway/cheap-model",
            "多家声明时配置存全名"
        );
    }

    /// 带 `[1M]` 这类标注的模型：harness 写裸名（去掉标注的名字）照样认，落进配置的是
    /// 声明的那个名字（带标注）
    #[test]
    fn a_context_annotated_model_matches_its_bare_name() {
        let registry = registry();
        let denied = names(&["send_to_main"]);
        let catalog = model_catalog(&["main-model", "cheap-model[1M]"]);
        let mut settings = main_settings();
        let mut birth = main_birth();
        assert!(
            check(
                &named("reviewer", &reviewer()),
                &registry,
                &catalog,
                &scope(&denied)
            )
            .is_empty(),
            "标注是展示约定，harness 写纯名应认"
        );
        apply(&mut settings, &mut birth, &reviewer(), &registry, &catalog);
        assert_eq!(settings.model, "cheap-model[1M]");
    }

    /// 写了 model 字段却没填名字是笔误：删掉这个字段才是「跟主 agent 用同一个」
    #[test]
    fn an_empty_model_field_is_rejected_by_name() {
        let registry = registry();
        let denied = names(&["send_to_main"]);
        let findings = check(
            &named(
                "reviewer",
                &HarnessConfig {
                    model: Some("  ".to_string()),
                    ..reviewer()
                },
            ),
            &registry,
            &models(),
            &scope(&denied),
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].message.contains("reviewer"), "{findings:?}");
        assert!(findings[0].message.contains("model"), "{findings:?}");
        assert!(findings[0].message.contains("别写这个字段"), "{findings:?}");
    }

    /// 别名归一：harness 写旧名 read，落进出生名单的是规范名 read_file
    #[test]
    fn apply_canonicalizes_tool_aliases_through_the_registry() {
        let registry = registry();
        let catalog = models();
        let denied = names(&["send_to_main"]);
        let reader = HarnessConfig {
            tools: Some(names(&["read"])),
            ..reviewer()
        };
        assert!(
            check(
                &named("reader", &reader),
                &registry,
                &catalog,
                &scope(&denied)
            )
            .is_empty()
        );
        let mut settings = main_settings();
        let mut birth = main_birth();
        apply(&mut settings, &mut birth, &reader, &registry, &catalog);
        assert_eq!(birth.allowed_tools, Some(names(&["read_file"])));
    }

    /// 不在册的工具名不静默剔掉：点名错的那个，附上可用的
    #[test]
    fn unregistered_tool_names_are_refused_with_the_available_ones() {
        let registry = registry();
        let denied = names(&["send_to_main"]);
        let findings = check(
            &named(
                "reviewer",
                &HarnessConfig {
                    tools: Some(names(&["read_file", "nope"])),
                    ..reviewer()
                },
            ),
            &registry,
            &models(),
            &scope(&denied),
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].message.contains("nope") && findings[0].message.contains("read_file"),
            "{findings:?}"
        );
    }

    /// 预算写 0、角色说明写空串都是笔误，整条发现照文案拒下来：不限、不要就不写这个字段。
    /// 具名预设读配置时已拒过同一条，这里兜的是内联配置——报错按参数名 config 点名
    #[test]
    fn a_zero_budget_and_a_blank_prompt_are_refused_in_full() {
        let registry = registry();
        let denied = names(&["send_to_main"]);
        let refused = |config: &HarnessConfig| {
            check(
                &named(INLINE_CONFIG_NAME, config),
                &registry,
                &models(),
                &scope(&denied),
            )
        };
        assert_eq!(
            refused(&HarnessConfig {
                budget_tokens: Some(0),
                ..reviewer()
            }),
            vec![Finding {
                level: Level::Error,
                message: "harness 配置「config」的 budget_tokens=0 不成立：不限预算就别写这个字段，要限就给一个正数"
                    .to_string(),
            }]
        );
        assert_eq!(
            refused(&HarnessConfig {
                prompt: Some("  ".to_string()),
                ..reviewer()
            }),
            vec![Finding {
                level: Level::Error,
                message: "harness 配置「config」的 prompt 是空的：不要角色说明就别写这个字段"
                    .to_string(),
            }]
        );
    }

    /// 内联配置从模型给的 JSON 读进来：字段全可缺省，思考档写线上名；写错的档位读不进来
    #[test]
    fn an_inline_config_reads_from_json_with_every_field_optional() {
        let empty: HarnessConfig = serde_json::from_str("{}").expect("空对象 = 全部沿用主 agent");
        assert_eq!(
            empty,
            HarnessConfig {
                model: None,
                thinking: None,
                tools: None,
                prompt: None,
                budget_tokens: None,
            }
        );
        let cheap: HarnessConfig = serde_json::from_value(serde_json::json!({
            "model": "cheap-model",
            "thinking": "high",
            "tools": ["read_file", "grep"],
            "prompt": "只读评审",
            "budget_tokens": 40_000
        }))
        .expect("五个字段都读得进来");
        assert_eq!(cheap, reviewer());
        assert!(
            serde_json::from_value::<HarnessConfig>(serde_json::json!({ "thinking": "ultra" }))
                .is_err(),
            "不在四档里的档位读不进来，不静默当成没写"
        );
    }
}
