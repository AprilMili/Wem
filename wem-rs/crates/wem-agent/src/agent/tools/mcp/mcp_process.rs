//! 首次连接：握手 + 清单发现（重连路径不走这里——工具签名已固定）

use std::sync::Arc;

use tokio::sync::mpsc;

use super::mcp_capabilities::{self, Catalog};
use super::mcp_server_config::McpServerConfig;
use super::transport::{McpChangeHandler, McpServiceHandle, McpTimeouts};

/// 首次连接：握手 + 清单发现（重连路径不走这里——工具签名已固定）。
/// 发现失败要亲手把刚起的子进程收掉：失败的对齐不该留下一个连着的进程
pub(super) async fn connect_server(
    cfg: &McpServerConfig,
    changes: mpsc::UnboundedSender<String>,
    timeouts: McpTimeouts,
) -> Result<(Arc<McpServiceHandle>, Catalog), String> {
    let handler = McpChangeHandler::new(&cfg.name, changes.clone());
    let service = McpServiceHandle::connect(cfg, handler, timeouts).await?;
    let handle = Arc::new(McpServiceHandle::new(
        cfg.clone(),
        service,
        changes,
        timeouts,
    ));
    match mcp_capabilities::discover(&handle).await {
        Ok(catalog) => Ok((handle, catalog)),
        Err(error) => {
            handle.retire();
            handle.disconnect().await;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::mcp_registry::McpRegistry;
    use super::super::mcp_server_config::McpServerConfig;
    use super::super::transport::{McpServiceHandle, McpTimeouts};
    use crate::agent::tools::ToolContext;
    use crate::agent::tools::tool_registry::ToolRegistry;
    use crate::agent::tools::tool_source::ToolSource;

    /// 测试用的回话 server：真实子进程、真实握手。参数不同就算配置不同
    fn echo_server(name: &str, extra_args: &[&str]) -> McpServerConfig {
        let mut args =
            vec![concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/echo_mcp.mjs").to_string()];
        args.extend(extra_args.iter().map(|arg| arg.to_string()));
        McpServerConfig {
            name: name.to_string(),
            command: "node".to_string(),
            args,
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
        }
    }

    /// 测试里用的 handle 取法：与刷新路径同一个入口
    fn handle_of(manager: &McpRegistry, name: &str) -> Option<Arc<McpServiceHandle>> {
        manager.installed(name)
    }

    /// 机器上有没有 node：真实链路的用例都起这个脚本当子进程
    async fn node_available() -> bool {
        let ready = tokio::process::Command::new("node")
            .arg("--version")
            .output()
            .await
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !ready {
            eprintln!("跳过：机器上没有 node，起不了测试用的 MCP server 脚本");
        }
        ready
    }

    /// 测试注入的上界：握手走生产上界——健康 server 的 node 冷启动是秒级，拿紧界
    /// 去卡等于拿墙上时钟判事实；读清单与调用收紧成秒级：不回话的 server 靠它们
    /// 快速失败，调用那条路只剩一次应答，给一半就够，也顺带让 timeout_text 的
    /// 毫秒写法被真正读到
    fn fast_timeouts() -> McpTimeouts {
        McpTimeouts {
            discover: Duration::from_secs(2),
            call: Duration::from_millis(500),
            ..McpTimeouts::default()
        }
    }

    fn manager_with_timeouts(timeouts: McpTimeouts) -> McpRegistry {
        McpRegistry::with_timeouts(timeouts)
    }

    /// 落盘进调用方给的会话目录（独占的临时目录，必须活到用例结尾）
    fn ctx(sessions_root: &std::path::Path) -> ToolContext {
        crate::tests::test_ctx(std::path::Path::new("."), sessions_root)
    }

    /// 握手正常、读清单时不应答的 server：对齐在清单那道界内返回，它进失败表，
    /// 其余 server 照常装上（它排在前面，失败不打断后面的）。
    ///
    /// 挂死点放在清单而不是握手：握手界得留给健康 server 的 node 冷启动（生产
    /// 上界），挂死落在哪一步，紧的那道界才只卡住真不回话的那家
    #[tokio::test]
    async fn a_silent_server_times_out_and_the_others_still_install() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = manager_with_timeouts(fast_timeouts());
        let silent = "tools/list 超时（2s）：server 没在界内答复";

        let failures = manager
            .sync(
                &[
                    echo_server("silent", &["--hang=tools/list"]),
                    echo_server("works", &[]),
                ],
                &registry,
            )
            .await;

        // 不拿墙上时钟判「只花掉自己的上界」：这条断言要两个 node 子进程的冷启动
        // 都算进去，满并发跑全仓时它们本身就慢过那个界；而串行与并行的差距（一个
        // 清单界）在绝对时间上也分不开。失败表点名 silent 且原因是那道清单界，
        // 就已经说明它没拖住别人
        assert_eq!(failures, vec![("silent".to_string(), silent.to_string())]);
        assert!(
            registry.get("mcp__works__echo").is_some(),
            "排在后面的 server 照常装上"
        );
        assert_eq!(
            registry
                .source_view(&ToolSource::mcp("silent"))
                .and_then(|view| view.detail),
            Some(silent.to_string()),
            "失败原因要能被 source_get / 设置页读到"
        );
    }

    /// 调用一个不应答的工具：界内返回一条失败结果，不是挂住。握手与清单都正常，
    /// 只有 tools/call 不答——工具已经装进注册表，被调用的那一刻才卡
    #[tokio::test]
    async fn a_call_to_a_silent_tool_fails_instead_of_hanging() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = manager_with_timeouts(fast_timeouts());
        let failures = manager
            .sync(
                &[echo_server("silent-call", &["--hang=tools/call"])],
                &registry,
            )
            .await;
        assert!(failures.is_empty(), "握手与清单都正常: {failures:?}");
        let entry = registry
            .get("mcp__silent-call__echo")
            .expect("工具应装进注册表");

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        // 上界只防挂死：语义断言是下面那句超时文案（调用被它自己那条 500ms 界切断）
        let result = tokio::time::timeout(
            Duration::from_secs(60),
            entry.tool().execute(
                serde_json::json!({ "text": "hi" }),
                &ctx(sessions_root.path()),
            ),
        )
        .await
        .expect("调用必须在界内返回，不能挂住");
        assert_eq!(
            result.content,
            "tools/call 超时（500ms）：server 没在界内答复"
        );
        assert!(result.is_error(), "{result:?}");
    }

    /// 真实链路：对齐走完握手、发现、安装、重连、移除。机器上没有 node
    /// 就跑不了这个脚本，跳过并说明
    #[tokio::test]
    async fn sync_follows_the_config_against_a_real_server() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();

        // 新加：连上并装进注册表
        let failures = manager.sync(&[echo_server("one", &[])], &registry).await;
        assert!(failures.is_empty(), "新加的 server 应连上: {failures:?}");
        let first = handle_of(&manager, "one").expect("连上后应有 handle");
        assert!(registry.get("mcp__one__echo").is_some());

        // 没变的：连接原样保留，不重连
        let failures = manager
            .sync(
                &[echo_server("one", &[]), echo_server("two", &[])],
                &registry,
            )
            .await;
        assert!(failures.is_empty(), "第二个 server 应连上: {failures:?}");
        let kept = handle_of(&manager, "one").expect("没变的 server 应保留");
        assert!(Arc::ptr_eq(&first, &kept), "配置没变的 server 不该重连");
        assert!(registry.get("mcp__two__echo").is_some());

        // 配置变了：按新配置重连，工具说明跟着变
        let failures = manager
            .sync(
                &[echo_server("one", &["--v2"]), echo_server("two", &[])],
                &registry,
            )
            .await;
        assert!(
            failures.is_empty(),
            "配置变了的 server 应重连: {failures:?}"
        );
        let description = registry
            .get("mcp__one__echo")
            .expect("重连后工具应重新装进注册表")
            .spec
            .description;
        assert!(description.contains("v2"), "应按新配置重连: {description}");
        let reconnected = handle_of(&manager, "one").expect("重连后应有 handle");
        assert!(
            !Arc::ptr_eq(&kept, &reconnected),
            "配置变了的 server 该换一个新连接"
        );

        // 删掉：断开、工具移出；旧句柄不会再把它重连回来
        let failures = manager.sync(&[echo_server("two", &[])], &registry).await;
        assert!(failures.is_empty(), "移除不应报失败: {failures:?}");
        assert!(registry.get("mcp__one__echo").is_none());
        assert!(registry.get("mcp__two__echo").is_some());
        let retired = handle_of(&manager, "one");
        assert!(retired.is_none(), "删掉的 server 不该留在管理器里");
        let err = reconnected
            .ensure_connected()
            .await
            .expect_err("退役的句柄不该重连");
        assert!(err.contains("removed"), "错误应说明是配置里删掉了: {err}");

        // 连不上：只跳过它，其余照常
        let mut broken = echo_server("three", &[]);
        broken.command = "definitely-not-a-command-xyz".into();
        let failures = manager
            .sync(&[echo_server("two", &[]), broken], &registry)
            .await;
        assert_eq!(failures.len(), 1, "连不上的只有 three: {failures:?}");
        assert_eq!(failures[0].0, "three");
        assert!(registry.get("mcp__two__echo").is_some());
        assert!(!registry.get("mcp__three__echo").is_some());
        // 失败原因进了目录：source_get 能报出这个源为什么不可用
        let view = registry
            .source_view(&ToolSource::mcp("three"))
            .expect("连不上的 server 要在目录里");
        assert_eq!(view.status, crate::agent::tools::SourceStatus::NeedsConfig);
        assert!(
            view.detail
                .unwrap_or_default()
                .contains("definitely-not-a-command-xyz"),
            "原因要指向起不来的命令"
        );

        // 收尾：全部移除，子进程随之退出
        let failures = manager.sync(&[], &registry).await;
        assert!(failures.is_empty(), "移除全部不应报失败: {failures:?}");
        assert!(!registry.get("mcp__two__echo").is_some());
        assert!(
            registry.source_failures().is_empty(),
            "没有 server 就没有失败清单"
        );
    }

    /// 命令写的是本机确实有的可执行（node）：照原样起，不走补全；args 里的 -y
    /// 与 @scope/name 这类串原样交给子进程——npm 生态的 server 都这么写，夹具
    /// 把不认识的参数忽略掉，能起来并握手就说明命令行没被搞坏
    #[tokio::test]
    async fn a_command_that_exists_is_spawned_as_written() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        let failures = manager
            .sync(
                &[echo_server("npm-style", &["-y", "@z_ai/mcp-server"])],
                &registry,
            )
            .await;
        assert!(failures.is_empty(), "{failures:?}");

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let echo = registry
            .get("mcp__npm-style__echo")
            .expect("工具应装进注册表")
            .tool()
            .execute(
                serde_json::json!({ "text": "还是好的" }),
                &ctx(sessions_root.path()),
            )
            .await;
        assert_eq!(echo.content, "还是好的");
        assert!(!echo.is_error(), "{echo:?}");
        manager.sync(&[], &registry).await;
    }

    // ─── 能力面 ────────────────────────────────────────────────────

    /// 只声明 tools 的 server 不该多出资源与提示工具：能力面没声明，装了也是
    /// 一个调用必失败的入口，徒增模型的选择成本
    #[tokio::test]
    async fn a_tools_only_server_gets_no_resource_or_prompt_tools() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        let failures = manager.sync(&[echo_server("plain", &[])], &registry).await;
        assert!(failures.is_empty(), "{failures:?}");

        assert_eq!(
            registry.source_operations(&ToolSource::mcp("plain")),
            vec!["mcp__plain__echo"]
        );
        for name in [
            "mcp__plain__list_resources",
            "mcp__plain__read_resource",
            "mcp__plain__list_prompts",
            "mcp__plain__get_prompt",
        ] {
            assert!(registry.get(name).is_none(), "没声明能力面却装了 {name}");
        }
        manager.sync(&[], &registry).await;
    }

    /// 声明了 resources 与 prompts 的 server：四个导航工具都在，名字对得上。
    /// 顺带验证 tools/list 的两页被翻完（远端工具一个都不少）
    #[tokio::test]
    async fn declared_capabilities_install_the_four_navigation_tools() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        let failures = manager
            .sync(
                &[echo_server("rich", &["--resources", "--pages=2"])],
                &registry,
            )
            .await;
        assert!(failures.is_empty(), "{failures:?}");

        assert_eq!(
            registry.source_operations(&ToolSource::mcp("rich")),
            vec![
                "mcp__rich__echo-1",
                "mcp__rich__echo-2",
                "mcp__rich__get_prompt",
                "mcp__rich__list_prompts",
                "mcp__rich__list_resources",
                "mcp__rich__read_resource",
            ],
            "两页远端工具 + 四个导航工具"
        );
        // 参数契约：读资源要 uri，取提示要 name 与 arguments
        let read_resource = registry.get("mcp__rich__read_resource").unwrap();
        assert_eq!(
            read_resource.spec.input_schema["required"],
            serde_json::json!(["uri"])
        );
        let get_prompt = registry.get("mcp__rich__get_prompt").unwrap();
        assert_eq!(
            get_prompt.spec.input_schema["required"],
            serde_json::json!(["name"])
        );
        assert!(
            get_prompt.spec.input_schema["properties"]["arguments"].is_object(),
            "{}",
            get_prompt.spec.input_schema
        );
        manager.sync(&[], &registry).await;
    }

    /// resources/list 的两页要拼起来，模板单列一段
    #[tokio::test]
    async fn list_resources_combines_pages_and_lists_templates() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        manager
            .sync(
                &[echo_server("pages", &["--resources", "--pages=2"])],
                &registry,
            )
            .await;

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let result = registry
            .get("mcp__pages__list_resources")
            .expect("声明了 resources 就该有这个工具")
            .tool()
            .execute(serde_json::json!({}), &ctx(sessions_root.path()))
            .await;

        assert!(!result.is_error(), "{result:?}");
        assert_eq!(
            result.content,
            "Resources (2):\n\
             - wem://doc/1  doc-1  text/plain  第 1 页的文档\n\
             - wem://doc/2  doc-2  text/plain  第 2 页的文档\n\
             Resource templates (1):\n\
             - wem://doc/{id}  doc  text/plain  按 id 取一份文档"
        );
        manager.sync(&[], &registry).await;
    }

    /// 文本资源直出；二进制资源落盘，上下文里只有路径
    #[tokio::test]
    async fn read_resource_returns_text_and_spills_blobs() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        manager
            .sync(&[echo_server("res", &["--resources"])], &registry)
            .await;
        let tool = registry
            .get("mcp__res__read_resource")
            .expect("声明了 resources 就该有这个工具");
        // 落盘进这个会话自己的目录，用例之间不打架
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let mut ctx = ctx(sessions_root.path());
        crate::tests::rebind_scope(
            &mut ctx,
            format!("mcp-read-test-{}", uuid::Uuid::new_v4().simple()),
            sessions_root.path(),
        );

        let text = tool
            .tool()
            .execute(serde_json::json!({ "uri": "wem://doc/1" }), &ctx)
            .await;
        assert_eq!(text.content, "文档内容：wem://doc/1");
        assert!(!text.is_error(), "{text:?}");

        let blob = tool
            .tool()
            .execute(serde_json::json!({ "uri": "wem://blob" }), &ctx)
            .await;
        assert!(!blob.is_error(), "{blob:?}");
        assert_eq!(
            blob.content,
            format!(
                "(binary content saved to {} — 15 bytes, application/octet-stream, uri: wem://blob)",
                blob_path(&ctx, sessions_root.path()).display()
            )
        );
        assert_eq!(
            tokio::fs::read(blob_path(&ctx, sessions_root.path()))
                .await
                .unwrap(),
            "二进制载荷".as_bytes()
        );

        manager.sync(&[], &registry).await;
    }

    /// 会话工具目录里唯一的落盘文件（用例把它当「这次 blob 落在哪」）
    fn blob_path(ctx: &ToolContext, sessions_root: &std::path::Path) -> std::path::PathBuf {
        let dir = sessions_root.join(&ctx.ident.scope_id).join("tools");
        let mut entries = std::fs::read_dir(&dir)
            .unwrap_or_else(|error| panic!("落盘目录 {} 读不到: {error}", dir.display()));
        let path = entries
            .next()
            .expect("blob 应落盘")
            .expect("目录项可读")
            .path();
        assert!(entries.next().is_none(), "只该有一个落盘文件: {path:?}");
        path
    }

    /// 带参数取提示：server 渲染的结果原样回来
    #[tokio::test]
    async fn get_prompt_renders_arguments() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        manager
            .sync(&[echo_server("pr", &["--resources"])], &registry)
            .await;

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let listed = registry
            .get("mcp__pr__list_prompts")
            .expect("声明了 prompts 就该有这个工具")
            .tool()
            .execute(serde_json::json!({}), &ctx(sessions_root.path()))
            .await;
        assert_eq!(
            listed.content,
            "Prompts (2):\n\
             - review — 审阅一段代码 — arguments: code (required)\n\
             - daily — 没有参数的提示"
        );

        let rendered = registry
            .get("mcp__pr__get_prompt")
            .expect("声明了 prompts 就该有这个工具")
            .tool()
            .execute(
                serde_json::json!({ "name": "review", "arguments": { "code": "fn main() {}" } }),
                &ctx(sessions_root.path()),
            )
            .await;
        assert_eq!(
            rendered.content,
            "审阅一段代码\n\n[user]\n请审阅：fn main() {}"
        );
        assert!(!rendered.is_error(), "{rendered:?}");
        manager.sync(&[], &registry).await;
    }

    /// server 一直回 nextCursor：翻页到上界就收手，把原因交给模型；
    /// 连接不受影响，同一个 server 的其他工具照常可用
    #[tokio::test]
    async fn an_endless_cursor_stops_at_the_page_cap() {
        if !node_available().await {
            return;
        }
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        let failures = manager
            .sync(
                &[echo_server("endless", &["--resources", "--endless"])],
                &registry,
            )
            .await;
        assert!(failures.is_empty(), "{failures:?}");

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let result = registry
            .get("mcp__endless__list_resources")
            .unwrap()
            .tool()
            .execute(serde_json::json!({}), &ctx(sessions_root.path()))
            .await;
        assert_eq!(
            result.content,
            "resources/list 翻了 100 页还没到底：server 一直在回 nextCursor，翻页到此为止"
        );
        assert!(result.is_error(), "{result:?}");

        let echo = registry
            .get("mcp__endless__echo")
            .unwrap()
            .tool()
            .execute(
                serde_json::json!({ "text": "还是好的" }),
                &ctx(sessions_root.path()),
            )
            .await;
        assert_eq!(echo.content, "还是好的");
        manager.sync(&[], &registry).await;
    }

    /// resources 与 prompts 的清单变化通知都触发该 server 的重发现：
    /// server 换了清单并推一条通知，注册表里的工具说明随之更新
    #[tokio::test]
    async fn list_changed_notifications_refresh_the_server_catalog() {
        if !node_available().await {
            return;
        }
        for face in ["resources", "prompts"] {
            let registry = Arc::new(ToolRegistry::new());
            let manager = Arc::new(McpRegistry::new());
            manager.clone().spawn_refresh(registry.clone());
            let server = format!("notify-{face}");
            let notify = format!("--notify={face}");
            let failures = manager
                .sync(
                    &[echo_server(&server, &["--resources", &notify])],
                    &registry,
                )
                .await;
            assert!(failures.is_empty(), "{failures:?}");

            let mut changes = registry.subscribe_changes();
            let before = registry.generation();
            let echo = format!("mcp__{server}__echo");
            let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
            let call = registry
                .get(&echo)
                .expect("远端工具应装进注册表")
                .tool()
                .execute(
                    serde_json::json!({ "text": "go" }),
                    &ctx(sessions_root.path()),
                )
                .await;
            assert_eq!(call.content, "go");

            // 刷新是异步的：等注册表的这次改动，不 sleep
            let refreshed = tokio::time::timeout(Duration::from_secs(5), async {
                while registry.generation() <= before {
                    changes.recv().await.expect("注册表变更通道应还活着");
                }
            })
            .await;
            assert!(refreshed.is_ok(), "{face}/list_changed 没触发刷新");
            assert!(
                registry
                    .get(&echo)
                    .expect("刷新后工具还在")
                    .spec
                    .description
                    .contains("清单已刷新"),
                "{face}/list_changed 触发的刷新没读到新清单"
            );
            manager.sync(&[], &registry).await;
        }
    }
}
