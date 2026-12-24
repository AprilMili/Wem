//! RPC 方法名 —— 客户端与 daemon 共用的唯一来源
//!
//! 方法名是跨进程协议的一部分，两边各写字符串就会漂移，而且漂移是静默的：
//! daemon 回「未知 method」，客户端把它当成普通错误。已经吃过两次：
//!
//! - 客户端发 session.create，daemon 的生命周期组是 sessions.（复数）——
//!   建会话静默失败，客户端 unwrap_or_default 把它变成空会话 id，之后
//!   每一轮都在对着空 id 报「未找到: session」
//! - 客户端发 sessions.search，daemon 的会话内操作组是 session.（单数）——
//!   /search 直接不可用
//!
//! 名字定义在这里，两侧都引用常量：谁改名字都得改这一处，另一边跟着变；写错
//! 一个字母编译就报「找不到常量」。分组前缀也在这里，路由不再靠各写一遍字符串。

pub mod methods {
    //! 方法名常量（唯一来源；两侧都引用）

    // ─── 会话生命周期（sessions.*）────────────────────────────────

    pub const SESSIONS_CREATE: &str = "sessions.create";
    pub const SESSIONS_LIST: &str = "sessions.list";
    pub const SESSION_SUBSCRIBE: &str = "session.subscribe";
    pub const SESSION_UNSUBSCRIBE: &str = "session.unsubscribe";
    pub const SESSIONS_DESTROY: &str = "sessions.destroy";
    pub const SESSIONS_SET_MODEL: &str = "sessions.set_model";

    // ─── 会话内操作（session.*）──────────────────────────────────

    pub const SESSION_CLEAR: &str = "session.clear";
    pub const SESSION_SEND: &str = "session.send";
    pub const SESSION_SEND_TO_SUB_AGENT: &str = "session.send_to_sub_agent";
    pub const SESSION_ABORT: &str = "session.abort";
    pub const SESSION_COMPACT: &str = "session.compact";
    pub const SESSION_DEQUEUE: &str = "session.dequeue";
    pub const SESSION_PERMISSIONS: &str = "session.permissions";
    pub const SESSION_RESOLVE_PERMISSION: &str = "session.resolve_permission";
    pub const SESSION_RESOLVE_QUESTION: &str = "session.resolve_question";
    pub const SESSION_REWIND_POINTS: &str = "session.rewind_points";
    pub const SESSION_REWIND_CONVERSATION: &str = "session.rewind_conversation";
    pub const SESSION_SEARCH: &str = "session.search";
    pub const SESSION_TASK_OUTPUT: &str = "session.task_output";
    pub const SESSION_TASK_TERMINATE: &str = "session.task_terminate";
    pub const SESSION_UPDATE_CONTEXT: &str = "session.update_context";

    // ─── agent 级（agent.*）──────────────────────────────────────

    pub const AGENT_CANCEL: &str = "agent.cancel";
    pub const AGENT_SUBSCRIBE: &str = "agent.subscribe";
    pub const AGENT_UNSUBSCRIBE: &str = "agent.unsubscribe";
    pub const AGENT_HISTORY: &str = "agent.history";
    pub const AGENT_CONTEXT: &str = "agent.context";
    pub const AGENT_MODEL_LIST: &str = "agent.model.list";
    pub const AGENT_STATS: &str = "agent.stats";
    pub const AGENT_CONFIG_READ: &str = "agent.config.read";
    pub const AGENT_CONFIG_WRITE: &str = "agent.config.write";
    pub const AGENT_ENDPOINT_MODELS: &str = "agent.endpoint.models";
    /// MCP 来源最近一次没连上的原因（设置界面用它显示「这个源为什么不可用」）
    pub const AGENT_MCP_STATUS: &str = "agent.mcp.status";

    // ─── 知识库（workspaces.* / documents.* / folders.* / blocks.* / assets.*）──
    // 工作空间是一个文件夹加它的 .wem，和 git 仓库同一个形状。先打开一个文件夹成为工作空间，
    // 拿到它的句柄，下面的方法都带着这个句柄。
    // 一篇文档是一棵块树。打开它拿整棵树；改它用四个块操作，做完把新的树交回来。
    // 反链和取块只读索引和包，资源放进文档的包里。

    pub const WORKSPACES_INIT: &str = "workspaces.init";
    pub const WORKSPACES_OPEN: &str = "workspaces.open";
    pub const WORKSPACES_LIST: &str = "workspaces.list";
    pub const WORKSPACES_DISCOVER: &str = "workspaces.discover";
    pub const WORKSPACES_CLOSE: &str = "workspaces.close";

    pub const DOCUMENTS_LIST: &str = "documents.list";
    pub const DOCUMENTS_GET: &str = "documents.get";
    pub const DOCUMENTS_CREATE: &str = "documents.create";
    pub const DOCUMENTS_RENAME: &str = "documents.rename";
    pub const DOCUMENTS_OPEN_FILE: &str = "documents.open_file";
    pub const DOCUMENTS_SAVE_FILE: &str = "documents.save_file";

    pub const FOLDERS_CREATE: &str = "folders.create";
    pub const FOLDERS_DELETE: &str = "folders.delete";

    pub const BLOCKS_INSERT: &str = "blocks.insert";
    /// 一次插一批块：整批排在同一个位置，一次存盘、一次进索引
    pub const BLOCKS_INSERT_MANY: &str = "blocks.insert_many";
    pub const BLOCKS_UPDATE: &str = "blocks.update";
    pub const BLOCKS_MOVE: &str = "blocks.move";
    pub const BLOCKS_DELETE: &str = "blocks.delete";
    pub const BLOCKS_SEARCH: &str = "blocks.search";
    pub const BLOCKS_LOOKUP: &str = "blocks.lookup";
    /// 几个块写成 Markdown（复制、导出）和 Markdown 写成块序列（粘贴、导入）。换算只在
    /// 内核一份，界面不自己解析 Markdown 成块。
    pub const BLOCKS_TO_MARKDOWN: &str = "blocks.to_markdown";
    pub const BLOCKS_FROM_MARKDOWN: &str = "blocks.from_markdown";

    pub const ASSETS_PUT: &str = "assets.put";

    // ─── 设置与语音（settings.* / audio.*）──────────────────────

    pub const SETTINGS_GET: &str = "settings.get";
    pub const SETTINGS_SET: &str = "settings.set";
    pub const AUDIO_STATUS: &str = "audio.status";
    pub const AUDIO_CONFIG_READ: &str = "audio.config.read";
    pub const AUDIO_CONFIG_WRITE: &str = "audio.config.write";

    // ─── 其它 ────────────────────────────────────────────────────

    pub const SERVER_INFO: &str = "server.info";
    /// 文件夹信息（文件夹名 + git 分支/脏数）：客户端展示用。采集在内核做一份，
    /// 客户端不自己跑 git
    pub const FOLDER_INFO: &str = "folder.info";

    // ─── 文件树（fs.*）───────────────────────────────────────────
    // 桌面端本地文件树与代码预览的数据源：三条读视图加三条写操作。
    // 路径要过权限门（read_file / write_file 工具同一套规则），越界与敏感路径一律拒。

    pub const FS_LIST: &str = "fs.list";
    pub const FS_READ: &str = "fs.read";
    /// 按版本写单个文件（expected_version=null 只许新建）
    pub const FS_WRITE: &str = "fs.write";
    /// 新建一个空文件或一层文件夹；目标已存在就撞名拒绝，不覆盖
    pub const FS_CREATE: &str = "fs.create";
    /// 移动或改名文件 / 文件夹（含跨目录）；目标已存在就撞名拒绝，不覆盖
    pub const FS_RENAME: &str = "fs.rename";
    /// 把文件 / 文件夹送进系统回收站；根目录与用户主目录拒绝
    pub const FS_DELETE: &str = "fs.delete";

    // ─── daemon 自身状态（daemon.*）──────────────────────────────

    /// 在跑的会话数与后台任务数：桌面端退出前据此决定能不能收 daemon
    pub const DAEMON_ACTIVITY: &str = "daemon.activity";

    /// daemon 支持的全部方法名。一致性测试拿它逐条核对路由——客户端只用其中
    /// 一部分（另一半是给桌面端 / Web 端 / 将来的扩展留的），但每一个都必须能
    /// 路由到处理组，否则就是「有名字没实现」的悬空方法
    pub const ALL: &[&str] = &[
        SESSIONS_CREATE,
        SESSIONS_LIST,
        SESSION_SUBSCRIBE,
        SESSION_UNSUBSCRIBE,
        SESSIONS_DESTROY,
        SESSIONS_SET_MODEL,
        SESSION_CLEAR,
        SESSION_SEND,
        SESSION_SEND_TO_SUB_AGENT,
        SESSION_ABORT,
        SESSION_COMPACT,
        SESSION_DEQUEUE,
        SESSION_PERMISSIONS,
        SESSION_RESOLVE_PERMISSION,
        SESSION_RESOLVE_QUESTION,
        SESSION_REWIND_POINTS,
        SESSION_REWIND_CONVERSATION,
        SESSION_SEARCH,
        SESSION_TASK_OUTPUT,
        SESSION_TASK_TERMINATE,
        SESSION_UPDATE_CONTEXT,
        AGENT_CANCEL,
        AGENT_SUBSCRIBE,
        AGENT_UNSUBSCRIBE,
        AGENT_HISTORY,
        AGENT_CONTEXT,
        AGENT_MODEL_LIST,
        AGENT_STATS,
        AGENT_CONFIG_READ,
        AGENT_CONFIG_WRITE,
        AGENT_ENDPOINT_MODELS,
        AGENT_MCP_STATUS,
        WORKSPACES_INIT,
        WORKSPACES_OPEN,
        WORKSPACES_LIST,
        WORKSPACES_DISCOVER,
        WORKSPACES_CLOSE,
        DOCUMENTS_LIST,
        DOCUMENTS_GET,
        DOCUMENTS_CREATE,
        DOCUMENTS_RENAME,
        DOCUMENTS_OPEN_FILE,
        DOCUMENTS_SAVE_FILE,
        FOLDERS_CREATE,
        FOLDERS_DELETE,
        BLOCKS_INSERT,
        BLOCKS_INSERT_MANY,
        BLOCKS_UPDATE,
        BLOCKS_MOVE,
        BLOCKS_DELETE,
        BLOCKS_SEARCH,
        BLOCKS_LOOKUP,
        BLOCKS_TO_MARKDOWN,
        BLOCKS_FROM_MARKDOWN,
        ASSETS_PUT,
        SETTINGS_GET,
        SETTINGS_SET,
        AUDIO_STATUS,
        AUDIO_CONFIG_READ,
        AUDIO_CONFIG_WRITE,
        SERVER_INFO,
        FOLDER_INFO,
        FS_LIST,
        FS_READ,
        FS_WRITE,
        FS_CREATE,
        FS_RENAME,
        FS_DELETE,
        DAEMON_ACTIVITY,
    ];
}

/// 通知名（daemon → 客户端，单向）。与 RPC 方法名同理：两端各写一遍就会
/// 漂移，且是静默漂移——客户端认不出就丢进 _ => {}
pub mod notifications {
    /// 主 agent / 子 agent 事件（客户端按 agent_id 分流）
    pub const AGENT_EVENT: &str = "agent.event";
    /// 会话级错误（chat 启动失败等；不消费会让客户端永久等下去）
    pub const AGENT_ERROR: &str = "agent.error";
    /// Session 元数据推送（roster、队列）
    pub const SESSION_METADATA: &str = "session.metadata";
    /// 知识库变更。一篇文档变了（新建、改标题、换文件夹、改内容），或者被删了。
    ///
    /// 带着工作空间的句柄和文档 ID，不带操作。树不大，收到通知的界面重新拉这一篇。在通知里
    /// 带操作，协议里要再定义一套能序列化的操作，每个界面还要写一遍怎么应用它，两边迟早
    /// 对不上。
    pub const DOCUMENT_CHANGED: &str = "document.changed";
    pub const DOCUMENT_DELETED: &str = "document.deleted";
    /// 文件树变更：经 fs.create / fs.rename / fs.delete 做的改动，广播给所有连接。
    /// 只报经 RPC 做的手脚，不监听磁盘——外部改动由客户端刷新树时自己发现
    pub const FS_CHANGED: &str = "fs.changed";

    /// 全部通知名（一致性测试用）
    pub const ALL: &[&str] = &[
        AGENT_EVENT,
        AGENT_ERROR,
        SESSION_METADATA,
        DOCUMENT_CHANGED,
        DOCUMENT_DELETED,
        FS_CHANGED,
    ];
}

#[cfg(test)]
mod tests {
    use super::methods::*;

    /// 分组前缀：只给本文件的用例用来钉住「每个方法都归属某个已知前缀」。
    /// 路由不靠它——daemon 按方法名逐个 match，一处漏接由它自己的完备性测试报出来。
    const SESSIONS_PREFIX: &str = "sessions.";
    const SESSION_PREFIX: &str = "session.";
    const AGENT_PREFIX: &str = "agent.";
    const DOCUMENTS_PREFIX: &str = "documents.";
    const FOLDERS_PREFIX: &str = "folders.";
    const BLOCKS_PREFIX: &str = "blocks.";
    const ASSETS_PREFIX: &str = "assets.";
    const WORKSPACES_PREFIX: &str = "workspaces.";
    const SETTINGS_PREFIX: &str = "settings.";
    const AUDIO_PREFIX: &str = "audio.";
    const FS_PREFIX: &str = "fs.";
    const DAEMON_PREFIX: &str = "daemon.";

    /// 方法名不重复；前缀归类互不包含（session. 是 sessions. 的前缀？
    /// 不是——但 session. 会匹配 session.send，sessions. 只匹配复数组，
    /// 两者不冲突，这里把归类结果钉住）
    #[test]
    fn method_table_is_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for m in ALL {
            assert!(seen.insert(*m), "方法名重复: {m}");
            let known_prefix = [
                SESSIONS_PREFIX,
                SESSION_PREFIX,
                AGENT_PREFIX,
                DOCUMENTS_PREFIX,
                FOLDERS_PREFIX,
                BLOCKS_PREFIX,
                ASSETS_PREFIX,
                WORKSPACES_PREFIX,
                SETTINGS_PREFIX,
                AUDIO_PREFIX,
                FS_PREFIX,
                DAEMON_PREFIX,
            ]
            .iter()
            .any(|p| m.starts_with(p))
                || *m == SERVER_INFO
                || *m == FOLDER_INFO;
            assert!(known_prefix, "没有归属前缀: {m}");
        }
        // 复数前缀不能被单数前缀吃掉：sessions.create 必须先进 sessions 组
        for m in ALL.iter().filter(|m| m.starts_with(SESSIONS_PREFIX)) {
            assert!(
                !m[SESSIONS_PREFIX.len()..].contains('.'),
                "sessions.* 组内不应再分组: {m}"
            );
        }
    }

    /// 方法名常量表 `ALL` 必须收全：路由完备性测试和前端 rpcMethods 都只遍历 `ALL`，
    /// 漏记一个常量没有别的地方会发现。扫源码里的 `pub mod methods` 段逐条核对，
    /// 并反向确认 `ALL` 里每个名字都有对应常量，不手抄一份清单。
    #[test]
    fn every_method_constant_is_listed_in_all() {
        let source = include_str!("rpc.rs");
        let mut in_methods = false;
        let mut constants: Vec<&str> = Vec::new();
        for line in source.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("pub mod ") {
                in_methods = rest.starts_with("methods {");
                continue;
            }
            if !in_methods {
                continue;
            }
            let Some(rest) = trimmed.strip_prefix("pub const ") else {
                continue;
            };
            let Some((name, value)) = rest.split_once(": &str = \"") else {
                continue;
            };
            let Some(value) = value.strip_suffix("\";") else {
                continue;
            };
            assert!(
                ALL.contains(&value),
                "方法名常量 {name} = {value:?} 没有列进 ALL：路由测试和 rpcMethods 都看不到它"
            );
            constants.push(value);
        }
        assert!(
            !constants.is_empty(),
            "没扫到任何方法名常量：rpc.rs 的写法变了，这条测试失去意义"
        );
        for method in ALL {
            assert!(
                constants.contains(method),
                "ALL 里的 {method:?} 没有对应的 pub const 方法名常量"
            );
        }
    }
}
