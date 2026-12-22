//! daemon 进程的初始化序列：config → db → provider → tools → hub → daemon_state
//!
//! 服务端启动时构建全部 agent 组件。客户端（TUI / 桌面端）不经过这里。

use std::sync::Arc;

use wem_agent::agent::SessionRegistry;
use wem_agent::agent::catalog::snapshot::CatalogSnapshot;
use wem_agent::agent::tools::{McpRegistry, ToolRegistry};
use wem_agent::repo::Db;
use wem_protocol::settings::Config;

use crate::DaemonState;
use crate::knowledge::Knowledge;

/// 初始化的全部产物，供 daemon 启动使用
pub(crate) struct DaemonContext {
    pub daemon_state: Arc<DaemonState>,
    pub knowledge: Arc<Knowledge>,
    /// daemon 自己的运行数据目录（工作空间清单、settings.json）：跟着库走
    pub data_dir: String,
}

/// 从配置文件初始化全部组件。失败时打印错误并 exit(1)。
pub(crate) async fn init() -> DaemonContext {
    let cfg = crate::config::file::load();
    // 生产目录骨架（会话/日志/本地模型）一次建好：用户看得见东西都在哪
    // 建不出来就在启动时停下——运行期再发现就没有清楚的落点了
    wem_layout::ensure_layout().unwrap_or_else(|error| {
        eprintln!("数据目录建不出来（检查数据根权限与 WEM_DATA_ROOT）: {error}");
        std::process::exit(1);
    });
    let db = wem_agent::repo::init_db(&cfg.database.path).unwrap_or_else(|e| {
        tracing::error!("数据库初始化失败: {e}");
        std::process::exit(1);
    });

    let tools = ToolRegistry::new();
    // 启动即校验 harness 配置：坏配置不允许带着跑起来（写盘与热重载走 commit::apply 的同一份校验）
    if let Err(error) =
        crate::config::validate::validate_harness_configs(&cfg.agent.harness, &tools)
    {
        tracing::error!("配置 harness 段不合法：{error}");
        std::process::exit(1);
    }
    recover_interrupted_tasks(&db);
    let hub = build_runtime(&cfg, db.clone(), tools);
    // 启动与配置热重载走同一个对齐入口：连不上的 server 记 warn 跳过
    let mcp = Arc::new(McpRegistry::new());
    crate::mcp_align::align_once(
        &mcp,
        &crate::config::translate::mcp_servers(&cfg.agent.mcp_servers),
        &hub.tool_registry(),
    )
    .await;
    mcp.clone().spawn_refresh(hub.tool_registry());
    // 热重载引起的对齐交给后台的一条循环：保存配置的人不等连接
    let mcp_align = crate::mcp_align::McpAligner::spawn(mcp, hub.tool_registry());
    // 闲置回收循环（子 agent 空闲休眠 + 会话闲置卸载）
    wem_agent::agent::sessions::maintenance::MaintenanceScheduler::new(hub.clone()).spawn();
    let daemon_state = build_daemon_state(hub, mcp_align);

    let data_dir = derive_data_dir(&cfg.database.path);
    let knowledge = open_knowledge(&data_dir);

    DaemonContext {
        daemon_state,
        knowledge,
        data_dir,
    }
}

/// 打开知识库：照着数据目录里的清单，把打开过的工作空间再打开一遍。
fn open_knowledge(data_dir: &str) -> Arc<Knowledge> {
    let registry = std::path::Path::new(data_dir).join("workspaces.json");
    Knowledge::load(&registry)
}

fn recover_interrupted_tasks(db: &wem_agent::repo::Db) {
    // daemon 重启后，旧进程已经不存在，遗留 running 行统一标成 interrupted。
    let recovered = wem_agent::repo::background_repo::recover_interrupted(db)
        + wem_agent::repo::agent_repo::recover_interrupted(db);
    if recovered > 0 {
        tracing::info!("后台任务恢复：{recovered} 个进行中任务标记为 interrupted");
    }
}

fn build_runtime(cfg: &Config, db: Db, tools: ToolRegistry) -> Arc<SessionRegistry> {
    let model = crate::config::translate::model_settings(&cfg.agent);
    let settings = crate::config::translate::session_settings(&cfg.agent);
    // 与热重载同一条路：目录、压缩选择在 build 里一次解析
    let catalog = CatalogSnapshot::build(&model)
        .or_else(|error| {
            // 未配置供应商不致命：内核照常服务——设置界面的 RPC 才有得谈，
            // 用户是在界面里配供应商的；真用模型时再给「未配置供应商」的明确错误
            tracing::warn!("{error}；以内核空注册表启动，配置供应商后自动生效");
            CatalogSnapshot::with_empty_catalog(&model)
        })
        .unwrap_or_else(|error| {
            // 目录与压缩模型都不可用：照常启动但当场留痕（不是悄悄降级）
            tracing::error!("{error}；压缩模型这次用不了，修好配置后热重载即生效");
            CatalogSnapshot::default()
        });
    // 数据根与全局助手工作区是本机的布局：daemon 是唯一认识 wem_layout 的地方，
    // 算好路径交给会话表
    Arc::new(SessionRegistry::with_db(
        db,
        catalog,
        settings,
        tools,
        &wem_layout::data_root(),
        &wem_layout::assistant_working_dir(),
    ))
}

fn build_daemon_state(
    session_manager: Arc<SessionRegistry>,
    mcp_align: crate::mcp_align::McpAligner,
) -> Arc<DaemonState> {
    Arc::new(DaemonState {
        session_manager,
        mcp_align,
    })
}

/// daemon 的运行数据目录：库的父目录。WEM_DB_PATH 或 [database].path 把库挪走，这些也跟着走
fn derive_data_dir(db_path: &str) -> String {
    std::path::Path::new(db_path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| ".".to_string())
}
