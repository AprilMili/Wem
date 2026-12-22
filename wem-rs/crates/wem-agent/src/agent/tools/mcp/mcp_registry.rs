//! 连接管理：让已连接的 server 集合与配置对齐
//!
//! daemon 启动（此时一个都没连）与配置热重载走同一个入口 sync：配置里删掉的
//! 断开并移出注册表，配置变了的按新配置重连，新加的连接并装进注册表，没变的
//! 连接不动。单个 server 失败只记原因，不打断其余。
//!
//! 每个 server 的工具集合由 mcp_capabilities 按握手声明的能力面装配，整组
//! 原子地替换进注册表。怎么跟一个 server 说话在 transport，不在这里。

use std::sync::{Arc, RwLock};

use tokio::sync::{Mutex, mpsc};

use crate::agent::tools::tool_registry::{ToolOrigin, ToolRegistry};
use crate::agent::tools::tool_source::ToolSource;

use super::mcp_capabilities;
use super::mcp_process::connect_server;
use super::mcp_server_config::McpServerConfig;
use super::mcp_sync::plan_sync;
use super::transport::{McpServiceHandle, McpTimeouts};

pub struct McpRegistry {
    /// 已连接的 server。只在启动对齐、热重载和清单刷新时读写；
    /// 网络等待一律在锁外
    servers: RwLock<Vec<(McpServerConfig, Arc<McpServiceHandle>)>>,
    changes: mpsc::UnboundedSender<String>,
    change_rx: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    /// 文件监听与配置界面可能同时触发重载：对齐串行执行，
    /// 后到的按先到的结果重新算方案
    syncing: Mutex<()>,
    /// 每个 server 的连接、发现、调用各自的上界
    timeouts: McpTimeouts,
}

impl Default for McpRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl McpRegistry {
    pub fn new() -> Self {
        let (changes, change_rx) = mpsc::unbounded_channel();
        Self {
            servers: RwLock::new(Vec::new()),
            changes,
            change_rx: Mutex::new(Some(change_rx)),
            syncing: Mutex::new(()),
            timeouts: McpTimeouts::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_timeouts(timeouts: McpTimeouts) -> Self {
        Self {
            timeouts,
            ..Self::new()
        }
    }

    /// 订阅 server 的清单变化通知（tools、resources、prompts 三个面同一处），
    /// 并原子刷新全局 ToolRegistry。
    pub fn spawn_refresh(self: Arc<Self>, registry: Arc<ToolRegistry>) {
        tokio::spawn(async move { self.run_refresh(registry).await });
    }

    async fn run_refresh(self: Arc<Self>, registry: Arc<ToolRegistry>) {
        let Some(mut changes) = self.change_rx.lock().await.take() else {
            return;
        };
        while let Some(server) = changes.recv().await {
            if let Err(error) = self.refresh_server(&server, &registry).await {
                tracing::warn!("MCP server '{server}' 清单刷新失败: {error}");
            }
        }
    }

    async fn refresh_server(&self, server: &str, registry: &ToolRegistry) -> Result<(), String> {
        let handle = self
            .installed(server)
            .ok_or_else(|| "server is not installed".to_string())?;
        let catalog = mcp_capabilities::discover(&handle).await?;
        let (tools, verdicts) = mcp_capabilities::build_tools(server, &handle, catalog);
        registry.replace_mcp_tools(server, tools, verdicts)?;
        // 发现是一次网络往返（最长 discover 上界）：期间对齐可能把这个 server 移除了、
        // 或按新配置换了一支连接。那时刚装回去的是一组指向退役连接的僵尸工具，
        // 调用必失败——不再是当前安装就当场撤掉
        if !self.is_current_installation(server, &handle) {
            registry.remove_origin(&ToolOrigin::Mcp {
                server: server.to_string(),
            });
        }
        Ok(())
    }

    /// 某个 server 当前的连接（None = 现在没装这个 server）
    pub(super) fn installed(&self, server: &str) -> Option<Arc<McpServiceHandle>> {
        self.servers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(config, _)| config.name == server)
            .map(|(_, handle)| handle.clone())
    }

    /// 这支连接还是不是该 server 当前的安装（同一支 Arc 才算）
    fn is_current_installation(&self, server: &str, handle: &Arc<McpServiceHandle>) -> bool {
        self.installed(server)
            .is_some_and(|current| Arc::ptr_eq(&current, handle))
    }

    /// 让已连接的 server 集合与配置对齐。daemon 启动（此时一个都没连）与
    /// 配置热重载共用这一个入口：
    /// - 配置里删掉的：断开，整组工具移出注册表
    /// - 配置变了的：先按上面断开，再按新配置重连
    /// - 新加的：连接并装进注册表
    /// - 没变的：原样保留，连接不动
    ///
    /// 单个 server 失败不影响其余，返回没对齐成功的 server 与原因。
    /// 每个 server 的等待都有上界（握手与发现各自的常量），所以整体耗时上界是
    /// 「server 数 × 单源上界」，不是无穷
    pub async fn sync(
        &self,
        desired: &[McpServerConfig],
        registry: &ToolRegistry,
    ) -> Vec<(String, String)> {
        let _serial = self.syncing.lock().await;
        let current: Vec<McpServerConfig> = self
            .servers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(config, _)| config.clone())
            .collect();
        let plan = plan_sync(&current, desired);

        for name in &plan.remove {
            self.remove_server(name, registry).await;
        }
        // 目录（source_get / 来源列表）要能说出这个源为什么不可用——模型没有
        // 界面，看不到 daemon 日志。逐源更新：只动这一次对齐碰过的 server
        for (server, reason) in &plan.failures {
            registry.set_source_failure(&ToolSource::mcp(server.as_str()), Some(reason.clone()));
        }
        let mut failures = plan.failures;
        for config in &plan.connect {
            let reason = match self.install_server(config, registry).await {
                Ok(()) => None,
                Err(error) => {
                    tracing::warn!(
                        "MCP server '{}' connection failed, skipped: {error}",
                        config.name
                    );
                    failures.push((config.name.clone(), error.clone()));
                    Some(error)
                }
            };
            registry.set_source_failure(&ToolSource::mcp(config.name.as_str()), reason);
        }
        // 配置里不再有的 server：原因跟着走。它可能从没装成过（不在已连接的
        // 清单里），走不到上面那条移除路径
        for source in registry.source_failures().into_keys() {
            if !desired
                .iter()
                .any(|config| ToolSource::mcp(config.name.as_str()) == source)
            {
                registry.set_source_failure(&source, None);
            }
        }
        failures
    }

    /// 断开并移除一个 server。先退役再断开：旧工具快照里的调用不会把它
    /// 重连回来；最后才把整组工具移出注册表
    async fn remove_server(&self, name: &str, registry: &ToolRegistry) {
        let handle = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            let Some(index) = servers.iter().position(|(config, _)| config.name == name) else {
                return;
            };
            servers.remove(index).1
        };
        handle.retire();
        handle.disconnect().await;
        registry.remove_origin(&ToolOrigin::Mcp {
            server: name.to_string(),
        });
        tracing::info!("MCP server '{name}' disconnected and removed");
    }

    /// 按配置新建一个 server：握手、发现清单、整组装进注册表。
    /// 装不进去（例如与别的来源重名）就连忙断开，不留一个连着却用不上的进程
    async fn install_server(
        &self,
        config: &McpServerConfig,
        registry: &ToolRegistry,
    ) -> Result<(), String> {
        let (handle, catalog) = connect_server(config, self.changes.clone(), self.timeouts).await?;
        let count = catalog.remote_tool_count();
        let (tools, verdicts) = mcp_capabilities::build_tools(&config.name, &handle, catalog);
        if let Err(error) = registry.replace_mcp_tools(&config.name, tools, verdicts) {
            handle.retire();
            handle.disconnect().await;
            return Err(error);
        }
        tracing::info!(
            "MCP server '{}' connected, {count} remote tools discovered",
            config.name
        );
        self.servers
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push((config.clone(), handle));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn config(name: &str, args: &[&str]) -> McpServerConfig {
        McpServerConfig {
            name: name.to_string(),
            command: "run-mcp".to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
        }
    }

    /// 缺变量的 server 连不上，原因写明缺哪个变量；同一个原因在目录里查得到
    #[tokio::test]
    async fn missing_env_variable_fails_the_server_with_its_name() {
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        let mut needs_token = config("needs-token", &[]);
        needs_token.env.insert(
            "MCP_TOKEN".to_string(),
            "${WEM_TEST_ABSENT_VAR}".to_string(),
        );

        let failures = manager.sync(&[needs_token], &registry).await;

        assert_eq!(
            failures,
            vec![(
                "needs-token".to_string(),
                "env[MCP_TOKEN]: 缺环境变量 WEM_TEST_ABSENT_VAR".to_string()
            )]
        );
        let view = registry
            .source_view(&ToolSource::mcp("needs-token"))
            .expect("连不上的来源要出现在目录里");
        assert_eq!(view.status, crate::agent::tools::SourceStatus::NeedsConfig);
        assert_eq!(
            view.detail,
            Some("env[MCP_TOKEN]: 缺环境变量 WEM_TEST_ABSENT_VAR".to_string())
        );
    }

    /// 连不上的 server 没进已连接清单，每次对齐都会重试一次，原因随最新结果刷新；
    /// 配置里删掉之后原因也跟着走——它从没装成过，走不到「断开并移除」那条路
    #[tokio::test]
    async fn failed_server_is_retried_and_its_reason_follows_the_config() {
        let registry = ToolRegistry::new();
        let manager = McpRegistry::new();
        let mut needs_token = config("needs-token", &[]);
        needs_token.env.insert(
            "MCP_TOKEN".to_string(),
            "${WEM_TEST_ABSENT_VAR}".to_string(),
        );

        let first = manager
            .sync(std::slice::from_ref(&needs_token), &registry)
            .await;
        assert_eq!(first.len(), 1, "{first:?}");
        let second = manager
            .sync(std::slice::from_ref(&needs_token), &registry)
            .await;
        assert_eq!(second, first, "同一份配置每次对齐都重试，原因不变");
        assert_eq!(
            registry
                .source_view(&ToolSource::mcp("needs-token"))
                .and_then(|view| view.detail),
            Some("env[MCP_TOKEN]: 缺环境变量 WEM_TEST_ABSENT_VAR".to_string())
        );

        // 配置里删掉：目录里不再提它
        manager.sync(&[], &registry).await;
        assert!(
            registry
                .source_view(&ToolSource::mcp("needs-token"))
                .is_none(),
            "配置里没有它了，目录里也不该提"
        );
    }
}
