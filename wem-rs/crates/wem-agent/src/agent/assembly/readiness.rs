//! 装配自检：一台 agent 装完之后，能不能跑、第一次用到哪一块会碰壁。
//!
//! 只算现成能算的：模型在目录里解不出来、凭据拿不拿得到、思考档有没有被夹、
//! 工作目录在不在、工具来源刚才有没有连上。不发请求、不试钩子——那些要跑起来才知道。
//! 全部现算不缓存（内存判断加一次 stat）：roster 每次推送都会重算。
//!
//! 发现的形状（Level、Finding）、留痕（warn_findings）与拒出生的拼法（birth_refusal）
//! 全 crate 只有这一份：名册的自检（readiness）、产品的出生检查（sessions::birth_check）
//! 与独立使用的出生点（AgentBuilder）都用它

use std::path::Path;

use crate::agent::catalog::snapshot::CatalogSnapshot;
use crate::agent::config::{SessionAgentSettings, ThinkingLayer};
use crate::agent::tools::ToolRegistry;
use wem_agent_core::model::ThinkingLevel;

/// 发现的一档：Error = 跑不起来（出生检查里：不出生）；Warning = 跑得起来，
/// 第一次用到那一块才会碰壁
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Self::Error => "错误",
            Self::Warning => "警告",
        }
    }
}

/// 一条发现：档位 + 给人看的一句话（点名到具体端点 / 环境变量 / 目录）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub message: String,
}

/// 出生点的闸门：有 Error 就是那条报错（全部 Error 逐条换行，一条不丢），没有就 None。
/// 没拒的发现交给 warn_findings 留痕
pub fn birth_refusal(findings: &[Finding]) -> Option<String> {
    let errors: Vec<&str> = findings
        .iter()
        .filter(|finding| finding.level == Level::Error)
        .map(|finding| finding.message.as_str())
        .collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

/// 装配点留痕：有发现才打，一次出生一条 warn 带全部发现（不逐条刷屏）
pub fn warn_findings(agent: &str, findings: &[Finding]) {
    if findings.is_empty() {
        return;
    }
    let detail = findings
        .iter()
        .map(|finding| format!("[{}] {}", finding.level.label(), finding.message))
        .collect::<Vec<_>>()
        .join("；");
    tracing::warn!(agent, "出生检查：{detail}");
}

/// 名册的自检：此刻跑不跑得起来。模型解不出来是 Error（第一轮就会失败）；凭据、
/// 思考档、工作目录、工具来源是 Warning（跑得起来，用到那一块才碰壁）
pub fn readiness(
    settings: &SessionAgentSettings,
    working_dir: &Path,
    tools: &ToolRegistry,
    catalog: &CatalogSnapshot,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    environment(
        settings,
        working_dir,
        tools,
        catalog,
        Level::Error,
        &mut findings,
    );
    findings
}

/// 五项环境检查，每个检查项一个小函数，加一项就加一个函数、往 findings 里推。
/// 模型的档位由问的问题定（名册问跑不跑得起来，恒 Error；出生检查看是谁在出生），
/// 其余四项恒为 Warning
pub(crate) fn environment(
    settings: &SessionAgentSettings,
    working_dir: &Path,
    tools: &ToolRegistry,
    catalog: &CatalogSnapshot,
    model_level: Level,
    findings: &mut Vec<Finding>,
) {
    check_model(settings, &catalog.catalog, model_level, findings);
    check_credential(settings, &catalog.catalog, findings);
    check_thinking(settings, &catalog.catalog, findings);
    check_working_dir(working_dir, findings);
    check_tool_sources(tools, findings);
}

/// 模型：按这一轮的规则在目录里解一次，解不出来就用目录那句原文（已含可用清单）
fn check_model(
    settings: &SessionAgentSettings,
    catalog: &crate::agent::catalog::Catalog,
    level: Level,
    findings: &mut Vec<Finding>,
) {
    if let Err(message) = catalog.resolve(&settings.model) {
        findings.push(Finding { level, message });
    }
}

/// 凭据：这一轮可能用到的每一家端点（路由的候选逐家）都得拿得到凭据。
/// 拿不拿得到由 Credential 判，这里只问到每一家
fn check_credential(
    settings: &SessionAgentSettings,
    catalog: &crate::agent::catalog::Catalog,
    findings: &mut Vec<Finding>,
) {
    let Ok(endpoints) = catalog.selection_endpoints(&settings.model) else {
        // 模型根本解不出来，check_model 已经报过，这里不再重复一句
        return;
    };
    for endpoint in endpoints {
        if let Err(reason) = endpoint.credential().available() {
            findings.push(Finding {
                level: Level::Warning,
                message: format!("端点 {}：{reason}", endpoint.id),
            });
        }
    }
}

/// 思考档：显式设的档（会话、模型、端点）模型不支持、被夹到了别的档。请求照常发得
/// 出去，但发出去的与配置写的不是同一档，得点名：哪个模型、它支持哪些、请求的哪一档、
/// 实际按哪一档。
///
/// 全局默认（[agent].thinking）被模型适配成能用的档不算配置错，不报——用户什么都没设，
/// 只是默认按能力落在了这一档。夹没夹过照实进名册的 source（clamped）。
/// 模型解不出来时 check_model 已经报过，那一档没有声明可依，不算夹取
fn check_thinking(
    settings: &SessionAgentSettings,
    catalog: &crate::agent::catalog::Catalog,
    findings: &mut Vec<Finding>,
) {
    let shown = catalog.resolve_window(settings);
    let thinking = shown.thinking;
    if shown.context_window.is_none()
        || !thinking.is_clamped()
        || thinking.layer == ThinkingLayer::Global
    {
        return;
    }
    let support = if shown.thinking_levels == [ThinkingLevel::Off] {
        format!("模型 {} 不支持思考", shown.model)
    } else {
        let levels = shown
            .thinking_levels
            .iter()
            .map(|level| level.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        format!("模型 {} 只支持 {levels}", shown.model)
    };
    findings.push(Finding {
        level: Level::Warning,
        message: format!(
            "{support}，请求的思考档 {} 按 {} 生效",
            thinking.requested.as_str(),
            thinking.level.as_str()
        ),
    });
}

/// 工作目录得在：不在（或不是目录）的话 shell 与文件工具第一次调用才会失败，
/// 对话照常——所以是 Warning
fn check_working_dir(dir: &Path, findings: &mut Vec<Finding>) {
    if dir.is_dir() {
        return;
    }
    let what = if dir.exists() {
        "不是目录"
    } else {
        "不存在"
    };
    findings.push(Finding {
        level: Level::Warning,
        message: format!(
            "工作目录 {} {what}：shell 与文件工具第一次调用就会失败",
            dir.display()
        ),
    });
}

/// 工具来源：最近一次安装没成的，一个来源一条警告（原因是安装方写进失败表的）
fn check_tool_sources(tools: &ToolRegistry, findings: &mut Vec<Finding>) {
    for (source, reason) in tools.source_failures() {
        findings.push(Finding {
            level: Level::Warning,
            message: format!("工具来源 {source} 没连上：{reason}"),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::catalog::declaration::EndpointInfo;
    use crate::agent::catalog::model_settings::{ModelSettings, RouteConfig};
    use crate::agent::tools::tool_source::ToolSource;
    use wem_agent_core::model::ThinkingLevel::{High, Low, Medium, Off};
    use wem_provider::ModelApiKind;

    /// 一个能建出目录的端点：明文 key、声明一个模型。模型支持全部思考档——
    /// 全局默认 medium 落在支持集里，「都过了」的用例才不会被夹取的警告搅了
    fn endpoint(id: &str) -> EndpointInfo {
        let mut info = EndpointInfo::new(id, "https://api.example.com/v1", ModelApiKind::Chat)
            .key("sk-inline".to_string())
            .model("glm-5.3", 128_000, 8_192);
        // model() 刚写入了完整的能力声明，取得到
        info.models[0]
            .capabilities
            .as_mut()
            .expect("model() 写入了完整能力")
            .thinking_levels = vec![Low, Medium, High];
        info
    }

    /// 一个不声明思考档的模型：全局默认撞上它就会被夹
    fn thinking_free(id: &str) -> EndpointInfo {
        EndpointInfo::new(id, "https://api.example.com/v1", ModelApiKind::Chat)
            .key("sk-inline".to_string())
            .model("glm-5.3", 128_000, 8_192)
    }

    fn catalog_with(endpoints: Vec<EndpointInfo>, model: &str) -> CatalogSnapshot {
        CatalogSnapshot::build(&ModelSettings {
            model: model.to_string(),
            endpoints,
            ..ModelSettings::default()
        })
        .expect("测试目录应能建出来")
    }

    /// 设置里的 model 写全名
    fn settings(model: &str) -> SessionAgentSettings {
        SessionAgentSettings {
            model: model.to_string(),
            ..SessionAgentSettings::default()
        }
    }

    /// 都过了就是空清单：目录解得出模型、明文 key 在手、思考档没被夹、工作目录在、
    /// 没有失败来源
    #[test]
    fn a_ready_agent_reports_no_findings() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let catalog = catalog_with(vec![endpoint("glm")], "glm/glm-5.3");
        let findings = readiness(
            &settings("glm-5.3"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert!(findings.is_empty(), "{findings:?}");
    }

    /// 模型没注册：报 Error，话就是目录那一句（点名模型与可用清单）
    #[test]
    fn an_unknown_model_is_an_error_in_the_catalogs_own_words() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let catalog = catalog_with(vec![endpoint("glm")], "glm/glm-5.3");
        let expected = match catalog.catalog.resolve("nope") {
            Ok(_) => panic!("没注册的模型解不出来"),
            Err(message) => message,
        };
        let findings = readiness(
            &settings("nope"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert_eq!(
            findings,
            vec![Finding {
                level: Level::Error,
                message: expected,
            }]
        );
    }

    /// 端点只要环境变量做凭据、而进程里没设：报 Warning，点名端点与环境变量；
    /// 模型解不出来时不再重复报凭据
    #[test]
    fn an_unset_credential_env_var_is_a_warning() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let mut by_env = endpoint("glm");
        by_env.api_key = None;
        by_env.env_key = Some("WEM_TEST_READINESS_KEY_THAT_IS_NOT_SET".to_string());
        let catalog = catalog_with(vec![by_env], "glm/glm-5.3");

        let findings = readiness(
            &settings("glm-5.3"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].level, Level::Warning);
        assert!(findings[0].message.contains("glm"), "{findings:?}");
        assert!(
            findings[0]
                .message
                .contains("WEM_TEST_READINESS_KEY_THAT_IS_NOT_SET"),
            "要点名那个环境变量: {findings:?}"
        );

        let unknown = readiness(
            &settings("nope"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert_eq!(unknown.len(), 1, "模型解不出来时只报那一条: {unknown:?}");
        assert_eq!(unknown[0].level, Level::Error);
    }

    /// 明文与环境变量都没写的端点（ollama / vLLM 那档）＝ 不要鉴权，不算缺凭据
    #[test]
    fn an_endpoint_without_credentials_is_not_a_finding() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let mut open = endpoint("ollama");
        open.api_key = None;
        open.env_key = None;
        let catalog = catalog_with(vec![open], "ollama/glm-5.3");
        let findings = readiness(
            &settings("glm-5.3"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert!(findings.is_empty(), "{findings:?}");
    }

    /// 路由的候选逐家查凭据：第一家明文、第二家要环境变量且没设 → 报第二家那一条
    #[test]
    fn every_route_candidate_is_checked_for_its_credential() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let mut by_env = endpoint("gateway");
        by_env.api_key = None;
        by_env.env_key = Some("WEM_TEST_READINESS_ROUTE_KEY".to_string());
        let mut model_settings = ModelSettings {
            model: "auto/glm-5.3".to_string(),
            endpoints: vec![endpoint("official"), by_env],
            ..ModelSettings::default()
        };
        model_settings.routes.insert(
            "auto".to_string(),
            RouteConfig {
                endpoints: vec!["official".to_string(), "gateway".to_string()],
            },
        );
        let catalog = CatalogSnapshot::build(&model_settings).expect("带路由的目录应能建出来");

        let findings = readiness(&settings(""), dir.path(), &ToolRegistry::new(), &catalog);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].level, Level::Warning);
        assert!(findings[0].message.contains("gateway"), "{findings:?}");
        assert!(
            findings[0].message.contains("WEM_TEST_READINESS_ROUTE_KEY"),
            "{findings:?}"
        );
    }

    /// 全局默认 medium 撞上不声明思考档的模型：默认按能力适配成 off，不是配置错，
    /// 不报自检；合流照算（层是全局、被夹过），名册据此出线 clamped
    #[test]
    fn a_global_default_adapted_to_the_model_is_not_a_warning() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let catalog = catalog_with(vec![thinking_free("glm")], "glm/glm-5.3");
        let agent = settings("glm-5.3");
        let findings = readiness(&agent, dir.path(), &ToolRegistry::new(), &catalog);
        assert!(findings.is_empty(), "{findings:?}");
        let shown = catalog.catalog.resolve_window(&agent).thinking;
        assert_eq!(
            (shown.requested, shown.level, shown.layer),
            (Medium, Off, ThinkingLayer::Global)
        );
        assert!(shown.is_clamped(), "被适配过：出线的来源照实标 clamped");
    }

    /// 模型自己的默认档与会话显式设的档被夹：都是显式配置没落到，报 Warning，
    /// 点名模型、请求的档与实际生效的档
    #[test]
    fn an_explicit_level_clamped_by_the_model_is_a_warning() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        // 模型级默认 low：模型不声明思考档，夹成 off
        let mut model_default = thinking_free("glm");
        model_default.thinking = Some(Low);
        let catalog = catalog_with(vec![model_default], "glm/glm-5.3");
        let findings = readiness(
            &settings("glm-5.3"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert_eq!(
            findings,
            vec![Finding {
                level: Level::Warning,
                message: "模型 glm-5.3 不支持思考，请求的思考档 low 按 off 生效".to_string(),
            }]
        );

        // 会话显式设 high：同一句，档是会话给的
        let catalog = catalog_with(vec![thinking_free("glm")], "glm/glm-5.3");
        let agent = SessionAgentSettings {
            thinking: Some(High),
            ..settings("glm-5.3")
        };
        let findings = readiness(&agent, dir.path(), &ToolRegistry::new(), &catalog);
        assert_eq!(
            findings,
            vec![Finding {
                level: Level::Warning,
                message: "模型 glm-5.3 不支持思考，请求的思考档 high 按 off 生效".to_string(),
            }]
        );
    }

    /// 只支持一部分档：端点显式写 low 而 low 不在支持集里，夹到 medium，
    /// 报错里列出支持哪些
    #[test]
    fn a_partly_supported_model_names_the_levels_it_supports() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let mut partial = endpoint("glm");
        partial.thinking = Some(Low);
        partial.models[0]
            .capabilities
            .as_mut()
            .expect("endpoint() 写入了完整能力")
            .thinking_levels = vec![Medium, High];
        let catalog = catalog_with(vec![partial], "glm/glm-5.3");

        let findings = readiness(
            &settings("glm-5.3"),
            dir.path(),
            &ToolRegistry::new(),
            &catalog,
        );
        assert_eq!(
            findings,
            vec![Finding {
                level: Level::Warning,
                message: "模型 glm-5.3 只支持 off / medium / high，请求的思考档 low 按 medium 生效"
                    .to_string(),
            }]
        );
    }

    /// 工作目录不在（或不是目录）：Warning 不拦——对话照常，shell 与文件工具第一次
    /// 调用才碰壁；点名那个路径
    #[test]
    fn a_missing_working_dir_is_a_warning() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let missing = dir.path().join("not-there");
        let catalog = catalog_with(vec![endpoint("glm")], "glm/glm-5.3");
        let findings = readiness(
            &settings("glm-5.3"),
            &missing,
            &ToolRegistry::new(),
            &catalog,
        );
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].level, Level::Warning);
        assert!(birth_refusal(&findings).is_none(), "不拦出生: {findings:?}");
        assert!(
            findings[0].message.contains(&missing.display().to_string()),
            "{findings:?}"
        );
        assert!(findings[0].message.contains("不存在"), "{findings:?}");

        // 同名的文件（不是目录）也算：工具的工作根落不到它上面
        let file = dir.path().join("a-file");
        std::fs::write(&file, "x").expect("写测试文件");
        let findings = readiness(&settings("glm-5.3"), &file, &ToolRegistry::new(), &catalog);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].message.contains("不是目录"), "{findings:?}");
    }

    /// 工具来源没连上：一个来源一条 Warning，点名来源与原因
    #[test]
    fn a_failed_tool_source_is_a_warning() {
        let dir = tempfile::tempdir().expect("临时工作目录");
        let catalog = catalog_with(vec![endpoint("glm")], "glm/glm-5.3");
        let tools = ToolRegistry::new();
        tools.set_source_failure(
            &ToolSource::mcp("github"),
            Some("缺环境变量 GITHUB_TOKEN".into()),
        );
        let findings = readiness(&settings("glm-5.3"), dir.path(), &tools, &catalog);
        assert_eq!(
            findings,
            vec![Finding {
                level: Level::Warning,
                message: "工具来源 mcp:github 没连上：缺环境变量 GITHUB_TOKEN".to_string(),
            }]
        );
    }

    /// 多条 Error 拼成一条报错：逐条换行，一条不丢；没有 Error 就是 None
    #[test]
    fn birth_refusal_joins_every_error_with_newlines() {
        assert!(birth_refusal(&[]).is_none());
        assert!(
            birth_refusal(&[Finding {
                level: Level::Warning,
                message: "只是警告".to_string()
            }])
            .is_none()
        );
        let refusal = birth_refusal(&[
            Finding {
                level: Level::Error,
                message: "第一条".to_string(),
            },
            Finding {
                level: Level::Warning,
                message: "夹在中间的警告".to_string(),
            },
            Finding {
                level: Level::Error,
                message: "第二条".to_string(),
            },
        ])
        .expect("有 Error 必须拒");
        assert_eq!(refusal, "第一条\n第二条", "只收 Error，逐条换行");
    }
}
