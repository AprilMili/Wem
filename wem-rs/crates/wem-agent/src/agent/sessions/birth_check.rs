//! 出生检查：产品的每个出生点在造 agent 之前一次查完——工具名单、harness 预设、运行环境。
//!
//! 名单（在册、子 agent 拿得到）、harness 预设（不越主 agent 的范围）、运行环境五项
//!（模型、凭据、思考档、工作目录、工具来源，与名册自检共用 assembly::readiness 那一份）
//! 全部查完一起交回，不是碰到第一条就停。Error 拒出生（出生点把全部 Error 一次报出），
//! Warning 照常出生、留一条 warn。
//!
//! 独立使用没有角色与预设，它的出生点（AgentBuilder）直接用在册校验与装配自检拼，
//! 不走这里

use std::path::Path;

use crate::agent::assembly::birth_lists::check_registered;
use crate::agent::assembly::readiness::{Finding, Level, environment};
use crate::agent::catalog::snapshot::CatalogSnapshot;
use crate::agent::config::SessionAgentSettings;
use crate::agent::sessions::harness::{self, MainScope, NamedHarness};
use crate::agent::sessions::tool_allowlist::sub_agent_can_have;
use crate::agent::tools::ToolRegistry;

/// 这次出生是哪一种。决定运行环境里的 Error 拦不拦出生：
/// - Session：主 agent 随会话出生（create 与 load 共用）。拒了等于把用户锁在修复路径
///   （名册上的 ⚠ 与 /model）外，环境问题一律留痕不拦——能拦的只有名单
/// - SubAgent：派发、fork、休眠唤醒。错回到调用方手上，什么都不丢
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BirthKind {
    Session,
    SubAgent,
}

impl BirthKind {
    /// 模型解不出来算哪一档：会话出生留痕，子 agent 当场拒
    fn model_level(self) -> Level {
        match self {
            Self::Session => Level::Warning,
            Self::SubAgent => Level::Error,
        }
    }
}

/// 出生检查要查的 harness 配置与它要对齐的主 agent 范围：配置（具名预设或内联配置）
/// 只能落在主 agent 的范围之内。名字跟着配置（NamedHarness）走
#[derive(Debug, Clone, Copy)]
pub struct HarnessScope<'a> {
    pub harness: NamedHarness<'a>,
    pub main: MainScope<'a>,
}

/// 出生检查要的事实：两份名单与预设是出生事实，模型与思考档在会话级设置里，工作目录
/// 是出生事实；注册表与目录是此刻的快照
#[derive(Clone, Copy)]
pub struct BirthCheckInput<'a> {
    pub kind: BirthKind,
    pub registry: &'a ToolRegistry,
    pub catalog: &'a CatalogSnapshot,
    pub allowed_tools: Option<&'a [String]>,
    pub denied_tools: &'a [String],
    pub harness: Option<HarnessScope<'a>>,
    pub settings: &'a SessionAgentSettings,
    pub working_dir: &'a Path,
}

/// 一次出生检查。有 Error 就是拒出生的依据（birth_refusal 把全部 Error 一次报出）
pub fn birth_check(input: &BirthCheckInput<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    check_registered(
        input.registry,
        input.allowed_tools,
        input.denied_tools,
        &mut findings,
    );
    if input.kind == BirthKind::SubAgent {
        check_reachability(input.registry, input.allowed_tools, &mut findings);
    }
    if let Some(scope) = &input.harness {
        findings.extend(harness::check(
            &scope.harness,
            input.registry,
            &input.catalog.catalog,
            &scope.main,
        ));
    }
    environment(
        input.settings,
        input.working_dir,
        input.registry,
        input.catalog,
        input.kind.model_level(),
        &mut findings,
    );
    findings
}

/// 子 agent 的允许名单里还得都是它拿得到的（按别名归一后的规范名比）——带着有空缺的
/// 名单出生等于能力静默缺失。不在册的名字已由在册校验点过名，这里只看在册的那几个
fn check_reachability(
    registry: &ToolRegistry,
    allowed: Option<&[String]>,
    findings: &mut Vec<Finding>,
) {
    let Some(allowed) = allowed else {
        return;
    };
    let canonical = registry.canonicalize_names(allowed);
    let unreachable: Vec<&str> = canonical
        .iter()
        .filter(|name| !sub_agent_can_have(registry, name))
        .map(String::as_str)
        .collect();
    if unreachable.is_empty() {
        return;
    }
    findings.push(Finding {
        level: Level::Error,
        message: format!(
            "子 agent 的出生名单里有它拿不到的工具：{}（派发、管理与用户通道只属于主 agent）",
            unreachable.join("、")
        ),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::assembly::readiness::{birth_refusal, readiness};
    use crate::agent::catalog::declaration::EndpointInfo;
    use crate::agent::catalog::model_settings::ModelSettings;
    use crate::agent::sessions::harness::HarnessConfig;
    use wem_agent_core::model::ThinkingLevel::{High, Low, Medium};
    use wem_provider::ModelApiKind;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    /// 一个声明了指定模型的端点：明文 key，支持全部思考档（全局默认落在支持集里）
    fn endpoint_declaring(id: &str, model: &str) -> EndpointInfo {
        let mut info = EndpointInfo::new(id, "https://api.example.com/v1", ModelApiKind::Chat)
            .key("sk-inline".to_string())
            .model(model, 128_000, 8_192);
        info.models[0]
            .capabilities
            .as_mut()
            .expect("model() 写入了完整能力")
            .thinking_levels = vec![Low, Medium, High];
        info
    }

    fn catalog_with(endpoints: Vec<EndpointInfo>, model: &str) -> CatalogSnapshot {
        CatalogSnapshot::build(&ModelSettings {
            model: model.to_string(),
            endpoints,
            ..ModelSettings::default()
        })
        .expect("测试目录应能建出来")
    }

    fn settings(model: &str) -> SessionAgentSettings {
        SessionAgentSettings {
            model: model.to_string(),
            ..SessionAgentSettings::default()
        }
    }

    /// 没有名单、没有预设的子 agent 出生检查输入，用例按需改字段
    fn input<'a>(
        registry: &'a ToolRegistry,
        catalog: &'a CatalogSnapshot,
        settings: &'a SessionAgentSettings,
        working_dir: &'a Path,
    ) -> BirthCheckInput<'a> {
        BirthCheckInput {
            kind: BirthKind::SubAgent,
            registry,
            catalog,
            allowed_tools: None,
            denied_tools: &[],
            harness: None,
            settings,
            working_dir,
        }
    }

    /// 一份 harness 预设：没写的字段都 None
    fn harness(
        model: Option<&str>,
        tools: Option<&[&str]>,
        budget_tokens: Option<u64>,
    ) -> HarnessConfig {
        HarnessConfig {
            model: model.map(str::to_string),
            thinking: None,
            tools: tools.map(names),
            prompt: None,
            budget_tokens,
        }
    }

    fn errors(findings: &[Finding]) -> Vec<&str> {
        findings
            .iter()
            .filter(|finding| finding.level == Level::Error)
            .map(|finding| finding.message.as_str())
            .collect()
    }

    /// 模型没注册：话是目录那一句。档位看是谁在出生——会话出生留痕（名册上仍是 Error、
    /// /model 改得了），子 agent 当场拒
    #[test]
    fn an_unknown_model_is_a_warning_for_a_session_birth_and_an_error_for_a_sub_agent() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let catalog = catalog_with(vec![endpoint_declaring("glm", "glm-5.3")], "glm/glm-5.3");
        let tools = ToolRegistry::new();
        let settings = settings("nope");
        let expected = match catalog.catalog.resolve("nope") {
            Ok(_) => panic!("没注册的模型解不出来"),
            Err(message) => message,
        };
        let session = birth_check(&BirthCheckInput {
            kind: BirthKind::Session,
            ..input(&tools, &catalog, &settings, dir.path())
        });
        assert_eq!(
            session,
            vec![Finding {
                level: Level::Warning,
                message: expected.clone(),
            }]
        );
        assert_eq!(
            errors(&readiness(&settings, dir.path(), &tools, &catalog)),
            vec![expected.as_str()],
            "名册问的是此刻跑不跑得起来：还是 Error"
        );
        let sub = birth_check(&input(&tools, &catalog, &settings, dir.path()));
        assert_eq!(errors(&sub), vec![expected.as_str()]);
    }

    /// Warning 不拦出生：工作目录不在、凭据没设、来源没连上，birth_refusal 仍是 None
    #[test]
    fn warnings_do_not_refuse_a_birth() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let mut by_env = endpoint_declaring("glm", "glm-5.3");
        by_env.api_key = None;
        by_env.env_key = Some("WEM_TEST_BIRTH_CHECK_KEY_THAT_IS_NOT_SET".to_string());
        let catalog = catalog_with(vec![by_env], "glm/glm-5.3");
        let tools = ToolRegistry::new();
        tools.set_source_failure(
            &crate::agent::tools::tool_source::ToolSource::mcp("github"),
            Some("缺环境变量".into()),
        );
        let missing = dir.path().join("not-there");
        let settings = settings("glm-5.3");
        let findings = birth_check(&input(&tools, &catalog, &settings, &missing));
        assert_eq!(findings.len(), 3, "{findings:?}");
        assert!(
            findings
                .iter()
                .all(|finding| finding.level == Level::Warning),
            "{findings:?}"
        );
        assert!(birth_refusal(&findings).is_none(), "{findings:?}");
    }

    /// 出生校验两份名单：不在册的拒；子 agent 的名单里有它拿不到的也拒，主 agent
    /// 的名单不受「拿得到」那一层约束（派发工具本就属于它）；别名归一后也认
    #[test]
    fn birth_lists_are_checked_for_registration_and_reachability() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let registry = mgr.tool_registry();
        let catalog = catalog_with(vec![endpoint_declaring("glm", "glm-5.3")], "glm/glm-5.3");
        let settings = settings("glm-5.3");
        let dir = tempfile::tempdir().expect("临时工作目录");
        let main = BirthCheckInput {
            kind: BirthKind::Session,
            ..input(&registry, &catalog, &settings, dir.path())
        };
        assert!(
            birth_check(&BirthCheckInput {
                denied_tools: &names(&["send_to_main"]),
                ..main
            })
            .is_empty(),
            "主 agent：拒绝回传通道在册即可"
        );
        assert!(
            birth_check(&BirthCheckInput {
                allowed_tools: Some(&names(&["file_read", "find"])),
                ..main
            })
            .is_empty(),
            "主 agent 点名旧名与别名：归一后在册"
        );

        let sub = input(&registry, &catalog, &settings, dir.path());
        let unreachable = birth_check(&BirthCheckInput {
            allowed_tools: Some(&names(&["spawn_agent"])),
            ..sub
        });
        assert_eq!(unreachable.len(), 1, "{unreachable:?}");
        assert_eq!(unreachable[0].level, Level::Error);
        assert!(
            unreachable[0].message.contains("spawn_agent")
                && unreachable[0].message.contains("拿不到"),
            "{unreachable:?}"
        );
        let unknown = birth_check(&BirthCheckInput {
            allowed_tools: Some(&names(&["nope"])),
            ..sub
        });
        assert_eq!(
            unknown.len(),
            1,
            "不在册只报在册那一条，不再重复报「拿不到」: {unknown:?}"
        );
        assert_eq!(unknown[0].level, Level::Error);
        assert!(
            unknown[0].message.contains("nope") && unknown[0].message.contains("不在注册表"),
            "{unknown:?}"
        );

        // 可选来源的 operation 按需点名：子 agent 拿得到
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        assert!(
            birth_check(&BirthCheckInput {
                allowed_tools: Some(&names(&["mcp__demo__probe"])),
                ..sub
            })
            .is_empty()
        );
    }

    /// 预设越出主 agent 范围的一律拒：回传通道只给子 agent（主 agent 的可用范围里没有它）、
    /// 派发工具子 agent 拿不到、预算只能更紧
    #[test]
    fn a_harness_preset_beyond_the_main_agents_scope_is_refused() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let registry = mgr.tool_registry();
        let catalog = catalog_with(
            vec![endpoint_declaring("GLM", "main-model")],
            "GLM/main-model",
        );
        let dir = tempfile::tempdir().expect("临时工作目录");
        let settings = settings("main-model");
        let sub = input(&registry, &catalog, &settings, dir.path());
        let denied = names(&["send_to_main"]);
        for (config, expected) in [
            (
                harness(None, Some(&["send_to_main"]), None),
                "超出主 agent 的可用范围",
            ),
            (
                harness(None, Some(&["spawn_agent"]), None),
                "子 agent 拿不到",
            ),
            (harness(None, None, Some(200_000)), "预算"),
        ] {
            let findings = birth_check(&BirthCheckInput {
                harness: Some(HarnessScope {
                    harness: NamedHarness {
                        name: "wide",
                        config: &config,
                    },
                    main: MainScope {
                        allowed_tools: None,
                        denied_tools: &denied,
                        budget_tokens: Some(100_000),
                    },
                }),
                ..sub
            });
            assert_eq!(findings.len(), 1, "{expected}：{findings:?}");
            assert_eq!(findings[0].level, Level::Error);
            assert!(findings[0].message.contains(expected), "{findings:?}");
        }
    }

    /// 一次出生检查把名单、模型、预设的错一起收齐（不是只报第一条）；报错逐条换行，一条不丢
    #[test]
    fn one_birth_check_collects_list_model_and_preset_errors_together() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let registry = mgr.tool_registry();
        let catalog = catalog_with(
            vec![endpoint_declaring("GLM", "main-model")],
            "GLM/main-model",
        );
        let dir = tempfile::tempdir().expect("临时工作目录");
        let denied = names(&["send_to_main"]);
        let allowed = names(&["nope"]);
        let wide = harness(None, Some(&["spawn_agent"]), Some(200_000));
        let findings = birth_check(&BirthCheckInput {
            allowed_tools: Some(&allowed),
            denied_tools: &denied,
            harness: Some(HarnessScope {
                harness: NamedHarness {
                    name: "wide",
                    config: &wide,
                },
                main: MainScope {
                    allowed_tools: None,
                    denied_tools: &denied,
                    budget_tokens: Some(100_000),
                },
            }),
            ..input(&registry, &catalog, &settings("nope-model"), dir.path())
        });
        let refusal = birth_refusal(&findings).expect("有 Error 必须拒");
        let lines: Vec<&str> = refusal.lines().collect();
        assert_eq!(
            lines.len(),
            4,
            "名单不在册、模型解不出、预设拿不到、预设预算越宽：{refusal}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("nope") && line.contains("不在注册表")),
            "{refusal}"
        );
        assert!(
            lines.iter().any(|line| line.contains("nope-model")),
            "{refusal}"
        );
        assert!(
            lines.iter().any(|line| line.contains("子 agent 拿不到")),
            "{refusal}"
        );
        assert!(lines.iter().any(|line| line.contains("预算")), "{refusal}");
    }

    /// 预设点名的模型解不出：与名单、预算的错一起收齐；预设本身的模型写法走 harness 的用例
    #[test]
    fn an_unresolvable_preset_model_is_collected_with_the_list_error() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let registry = mgr.tool_registry();
        let catalog = catalog_with(
            vec![endpoint_declaring("GLM", "main-model")],
            "GLM/main-model",
        );
        let dir = tempfile::tempdir().expect("临时工作目录");
        let wide = harness(Some("ghost-model"), None, None);
        let findings = birth_check(&BirthCheckInput {
            allowed_tools: Some(&names(&["ghost"])),
            harness: Some(HarnessScope {
                harness: NamedHarness {
                    name: "wide",
                    config: &wide,
                },
                main: MainScope {
                    allowed_tools: None,
                    denied_tools: &[],
                    budget_tokens: None,
                },
            }),
            ..input(&registry, &catalog, &settings("main-model"), dir.path())
        });
        let refusal = birth_refusal(&findings).expect("两条都要拒");
        assert_eq!(refusal.lines().count(), 2, "{refusal}");
        assert!(
            refusal.contains("ghost-model") && refusal.contains("harness 配置「wide」"),
            "{refusal}"
        );
        assert!(
            refusal.contains("ghost") && refusal.contains("不在注册表"),
            "{refusal}"
        );
    }

    /// 都过了就是空清单：名单在册、预设合法、模型解得出、工作目录在
    #[test]
    fn a_ready_sub_agent_reports_no_findings() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let registry = mgr.tool_registry();
        let catalog = catalog_with(vec![endpoint_declaring("glm", "glm-5.3")], "glm/glm-5.3");
        let findings = birth_check(&BirthCheckInput {
            allowed_tools: Some(&names(&["read_file", "grep"])),
            harness: Some(HarnessScope {
                harness: NamedHarness {
                    name: "reviewer",
                    config: &harness(Some("glm-5.3"), Some(&["read_file"]), Some(40_000)),
                },
                main: MainScope {
                    allowed_tools: None,
                    denied_tools: &[],
                    budget_tokens: Some(100_000),
                },
            }),
            ..input(&registry, &catalog, &settings("glm-5.3"), dir.path())
        });
        assert!(findings.is_empty(), "{findings:?}");

        // 对照：同样的名单换一个空工具箱就不在册了——上面那条空清单是真的查过名单
        let tools = ToolRegistry::new();
        let findings = birth_check(&BirthCheckInput {
            allowed_tools: Some(&names(&["read_file"])),
            ..input(&tools, &catalog, &settings("glm-5.3"), dir.path())
        });
        assert_eq!(errors(&findings).len(), 1, "{findings:?}");
    }
}
