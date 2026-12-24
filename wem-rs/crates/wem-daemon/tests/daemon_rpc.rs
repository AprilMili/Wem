//! 从对外入口进的完整链路：真实 WS 握手 → JSON-RPC → 落库/落盘，再经同一条连接读回。
//!
//! 走的是 `daemon_main::serve`（与常驻进程同一份装配：配置、数据库、内核、知识库），
//! 不是空壳替身：读回的内容来自刚写下的文件与索引，通知由知识库广播任务送到连接上。

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use wem_protocol::wire::rpc::methods as m;
use wem_protocol::wire::rpc::notifications;

/// 一条 JSON-RPC 客户端：按请求 id 配对回答，收到通知先收着
struct Client {
    socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    next_id: u64,
    notifications: Vec<Value>,
}

impl Client {
    async fn connect(url: &str) -> Self {
        let (socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .expect("WS 握手应成功");
        Self {
            socket,
            next_id: 1,
            notifications: Vec::new(),
        }
    }

    /// 发一条请求并等到它的回答（没有 id 的通知先收进 notifications）
    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params
        });
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .expect("发请求");
        loop {
            let frame = self.next_frame().await;
            if frame.get("id") == Some(&json!(id)) {
                return frame;
            }
            assert!(
                frame.get("method").is_some(),
                "既不是这一号应答也不是通知: {frame}"
            );
            self.notifications.push(frame);
        }
    }

    /// 等一条通知：期间别的通知收着，来了应答就是用例排错了顺序
    async fn notification(&mut self, method: &str) -> Value {
        if let Some(index) = self
            .notifications
            .iter()
            .position(|frame| frame["method"] == method)
        {
            return self.notifications.remove(index);
        }
        loop {
            let frame = self.next_frame().await;
            if frame["method"] == method {
                return frame;
            }
            assert!(
                frame.get("method").is_some(),
                "等 {method} 通知时来了应答: {frame}"
            );
            self.notifications.push(frame);
        }
    }

    async fn next_frame(&mut self) -> Value {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(10), self.socket.next())
                .await
                .expect("等一帧不该超过十秒")
                .expect("连接还在")
                .expect("读帧不失败");
            match message {
                Message::Text(text) => {
                    return serde_json::from_str::<Value>(text.as_str()).expect("一帧应是 JSON");
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
                other => panic!("不该收到这种帧: {other:?}"),
            }
        }
    }

    async fn close(mut self) {
        // 收尾握手不等：对端先放手也不影响这条用例，连接对象 drop 就断开
        let _ = tokio::time::timeout(Duration::from_secs(2), self.socket.close(None)).await;
    }
}

/// 一个 WS 客户端从握手进：服务信息 → 设置落盘 → 会话落库 → 工作空间与文档落盘，
/// 文档变更经同一条连接通知回来
#[tokio::test]
async fn a_client_drives_the_rpc_entry_to_disk_and_is_notified_back() {
    let home = tempfile::Builder::new()
        .prefix("wem-daemon-test-")
        .tempdir()
        .expect("系统临时目录不可用");
    // SAFETY: 本文件只有这一条用例，测试进程里没有别的读者；值在整个用例期间不变。
    // 目录绑在 home 上活到用例结尾，serve 的初始化（配置、库、知识库）全落在它里面
    unsafe {
        std::env::set_var("WEM_DATA_ROOT", home.path());
        std::env::set_var("USERPROFILE", home.path());
        std::env::set_var("HOME", home.path());
    }

    let daemon = wem_daemon::daemon_main::serve("127.0.0.1:0")
        .await
        .expect("起服务");
    let mut client = Client::connect(&format!("ws://{}/ws", daemon.addr())).await;

    // ─── 握手后的第一条：协议版本对得上才算连上 ──────────────
    let info = client.rpc(m::SERVER_INFO, json!({})).await;
    assert_eq!(
        info["result"]["protocol_version"],
        json!(wem_protocol::wire::jsonrpc::PROTOCOL_VERSION),
        "{info}"
    );

    // ─── 设置：写进 settings.json，再从同一条连接读回 ─────────
    let saved = client
        .rpc(
            m::SETTINGS_SET,
            json!({ "settings": { "theme": "dark", "font_size": 15 } }),
        )
        .await;
    assert_eq!(saved["result"], json!({ "ok": true }), "{saved}");
    let on_disk: Value = serde_json::from_str(
        &std::fs::read_to_string(home.path().join("settings.json"))
            .expect("settings.json 应已落盘"),
    )
    .expect("落盘的是 JSON");
    assert_eq!(on_disk, json!({ "theme": "dark", "font_size": 15 }));
    let read = client.rpc(m::SETTINGS_GET, json!({})).await;
    assert_eq!(read["result"], on_disk, "读到的就是刚写下的那份");

    // ─── 会话：配置落库，历史从库里读 ───────────────────────
    let project = home.path().join("笔记本");
    std::fs::create_dir_all(&project).expect("建项目文件夹");
    let created = client
        .rpc(m::SESSIONS_CREATE, json!({ "folder": project }))
        .await;
    let session_id = created["result"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("应发回会话 id: {created}"))
        .to_string();
    assert!(
        home.path().join("wem.db").is_file(),
        "会话配置要落库，库文件就在数据根下"
    );
    let history = client
        .rpc(
            m::AGENT_HISTORY,
            json!({ "session_id": session_id, "agent_id": "main" }),
        )
        .await;
    assert_eq!(
        history["result"]["entries"],
        json!([]),
        "新会话没有历史，读库这条路通: {history}"
    );

    // ─── 工作空间与文档：落盘 + 变更通知回同一条连接 ─────────
    // 还没初始化的文件夹：打开只读，回 -32004，不往里面写东西
    let refused = client
        .rpc(m::WORKSPACES_OPEN, json!({ "path": project }))
        .await;
    assert_eq!(
        refused["error"]["code"],
        json!(wem_protocol::wire::jsonrpc::NOT_INITIALIZED),
        "没初始化过的工作空间回 -32004: {refused}"
    );
    assert!(!project.join(".wem").exists(), "打开不往文件夹里写东西");

    let opened = client
        .rpc(m::WORKSPACES_INIT, json!({ "path": project }))
        .await;
    let workspace = opened["result"]["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("应发回工作空间句柄: {opened}"))
        .to_string();
    assert_eq!(opened["result"]["workspace"]["name"], "笔记本");
    assert!(
        project.join(".wem").join("index.sqlite").is_file(),
        "打开就地把文件夹初始化成工作空间"
    );

    let doc = client
        .rpc(
            m::DOCUMENTS_CREATE,
            json!({ "workspace": workspace, "title": "第一篇" }),
        )
        .await;
    let snapshot = doc["result"].clone();
    let doc_id = snapshot["document"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("应发回文档 id: {doc}"))
        .to_string();
    assert!(
        project.join("第一篇.wemd").is_file(),
        "文档落成工作空间里的 .wemd 包"
    );

    let changed = client.notification(notifications::DOCUMENT_CHANGED).await;
    assert_eq!(
        changed["params"],
        json!({ "workspace": workspace, "doc_id": doc_id }),
        "新建的文档要广播给这条连接"
    );

    let read_back = client
        .rpc(
            m::DOCUMENTS_GET,
            json!({ "workspace": workspace, "doc_id": doc_id }),
        )
        .await;
    assert_eq!(
        read_back["result"], snapshot,
        "经同一条连接读回的就是刚落盘那一版"
    );

    // ─── 文件夹：建空目录、清单看得到、只删空的 ─────────────
    let created_folder = client
        .rpc(
            m::FOLDERS_CREATE,
            json!({ "workspace": workspace, "path": "资料/空的" }),
        )
        .await;
    assert_eq!(
        created_folder["result"],
        json!({}),
        "建文件夹回空对象: {created_folder}"
    );
    assert!(
        project.join("资料").join("空的").is_dir(),
        "真建目录，父级一起建出来"
    );
    let duplicate = client
        .rpc(
            m::FOLDERS_CREATE,
            json!({ "workspace": workspace, "path": "资料/空的" }),
        )
        .await;
    assert_eq!(
        duplicate["error"]["code"],
        json!(wem_protocol::wire::jsonrpc::INVALID_PARAMS),
        "已经存在回 -32602: {duplicate}"
    );
    assert!(
        duplicate["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("已经存在"),
        "{duplicate}"
    );

    let listed = client
        .rpc(m::DOCUMENTS_LIST, json!({ "workspace": workspace }))
        .await;
    assert_eq!(
        listed["result"]["folders"],
        json!([{ "path": "资料" }, { "path": "资料/空的" }]),
        "文档树列出空文件夹: {listed}"
    );

    let missing_folder = client
        .rpc(
            m::FOLDERS_DELETE,
            json!({ "workspace": workspace, "path": "没有这个" }),
        )
        .await;
    assert_eq!(
        missing_folder["error"]["code"],
        json!(wem_protocol::wire::jsonrpc::NOT_FOUND),
        "删不存在的文件夹回 -32001: {missing_folder}"
    );

    let not_empty = client
        .rpc(
            m::FOLDERS_DELETE,
            json!({ "workspace": workspace, "path": "资料" }),
        )
        .await;
    assert_eq!(
        not_empty["error"]["code"],
        json!(wem_protocol::wire::jsonrpc::INVALID_PARAMS),
        "非空文件夹删不掉，回 -32602: {not_empty}"
    );
    assert!(
        not_empty["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("1 个子文件夹"),
        "点名里面有什么: {not_empty}"
    );

    for path in ["资料/空的", "资料"] {
        let removed = client
            .rpc(
                m::FOLDERS_DELETE,
                json!({ "workspace": workspace, "path": path }),
            )
            .await;
        assert_eq!(
            removed["result"],
            json!({}),
            "删空文件夹回空对象: {removed}"
        );
    }
    assert!(!project.join("资料").exists(), "空目录删掉了");

    // 另一篇文档里用一个别的文档已经占着的块 ID：edit 的预检拦下，回 -32602（参数问题，
    // 换个块 ID 就好），报错点名两篇文档和块 ID，不是 SQLite
    // 的原始报错
    let second = client
        .rpc(
            m::DOCUMENTS_CREATE,
            json!({ "workspace": workspace, "title": "第二篇" }),
        )
        .await;
    let second_id = second["result"]["document"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("应发回文档 id: {second}"))
        .to_string();
    let first_block = client
        .rpc(
            m::BLOCKS_INSERT,
            json!({
                "workspace": workspace,
                "doc_id": doc_id,
                "block": { "id": "p-shared", "type": "paragraph", "content": "甲的段落" },
            }),
        )
        .await;
    assert!(
        first_block.get("error").is_none(),
        "第一篇插块应成功: {first_block}"
    );
    let conflict = client
        .rpc(
            m::BLOCKS_INSERT,
            json!({
                "workspace": workspace,
                "doc_id": second_id,
                "block": { "id": "p-shared", "type": "paragraph", "content": "乙的段落" },
            }),
        )
        .await;
    assert_eq!(
        conflict["error"]["code"],
        json!(wem_protocol::wire::jsonrpc::INVALID_PARAMS),
        "跨文档的块 ID 冲突在落盘前被预检拦下，回参数错误: {conflict}"
    );
    let message = conflict["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("第二篇.wemd")
            && message.contains("第一篇.wemd")
            && message.contains("p-shared"),
        "报错应点名两篇文档和块 ID: {message}"
    );
    assert!(
        !message.contains("UNIQUE") && !message.contains("index_blocks"),
        "不能把 SQLite 的原始报错漏给调用方: {message}"
    );

    // 一批块一次插入：同一版落盘，顺序就是数组顺序
    let batch = client
        .rpc(
            m::BLOCKS_INSERT_MANY,
            json!({
                "workspace": workspace,
                "doc_id": doc_id,
                "blocks": [
                    { "id": "p-a", "type": "paragraph", "content": "一" },
                    { "id": "p-b", "type": "paragraph", "content": "二" },
                ],
            }),
        )
        .await;
    let top: Vec<&str> = batch["result"]["document"]["children"]
        .as_array()
        .unwrap_or_else(|| panic!("应发回新的树: {batch}"))
        .iter()
        .map(|block| block["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        top,
        ["p-shared", "p-a", "p-b"],
        "一批排在同一个位置: {batch}"
    );
    assert!(batch["result"]["version"].as_str().is_some());

    // ─── 关闭工作空间：清单同步去掉，再打开是新句柄、重新扫 ───
    let closed = client
        .rpc(m::WORKSPACES_CLOSE, json!({ "workspace": workspace }))
        .await;
    assert_eq!(closed["result"], json!({}), "关工作空间回空对象: {closed}");
    let listed_after = client.rpc(m::WORKSPACES_LIST, json!({})).await;
    assert_eq!(
        listed_after["result"],
        json!({ "workspaces": [] }),
        "关闭后列表里没有它: {listed_after}"
    );
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(home.path().join("workspaces.json")).expect("清单应还在"),
    )
    .expect("清单是 JSON");
    assert_eq!(
        manifest,
        json!({ "workspaces": [] }),
        "清单同步去掉，下次启动不再恢复"
    );
    let closed_again = client
        .rpc(m::WORKSPACES_CLOSE, json!({ "workspace": workspace }))
        .await;
    assert_eq!(
        closed_again["error"]["code"],
        json!(wem_protocol::wire::jsonrpc::NOT_FOUND),
        "已经关了再关回 -32001: {closed_again}"
    );

    let reopened = client
        .rpc(m::WORKSPACES_OPEN, json!({ "path": project }))
        .await;
    let new_workspace = reopened["result"]["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("应发回新句柄: {reopened}"))
        .to_string();
    assert_ne!(new_workspace, workspace, "再打开是新句柄");
    let listed_again = client
        .rpc(m::DOCUMENTS_LIST, json!({ "workspace": new_workspace }))
        .await;
    assert_eq!(
        listed_again["result"]["documents"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "再开重新扫，两篇文档都在: {listed_again}"
    );

    // ─── 文件树写操作：建文件夹 → 建文件 → 改名 → 删除，收到 4 条 fs.changed ─
    // 只带绝对路径（契约形状）：允许范围按各自父目录装配
    let code_dir = home.path().join("代码");
    std::fs::create_dir(&code_dir).expect("建代码文件夹");
    let code_dir = std::fs::canonicalize(&code_dir).expect("规范化代码文件夹");
    let shown = |path: &std::path::Path| {
        wem_layout::strip_verbatim(path)
            .to_string_lossy()
            .into_owned()
    };

    let src = code_dir.join("src");
    let created_folder = client
        .rpc(
            m::FS_CREATE,
            json!({ "path": src.to_string_lossy(), "kind": "folder" }),
        )
        .await;
    assert_eq!(
        created_folder["result"],
        json!({ "path": shown(&src) }),
        "建文件夹回规范化路径: {created_folder}"
    );
    assert!(src.is_dir());
    let changed = client.notification(notifications::FS_CHANGED).await;
    assert_eq!(
        changed["params"],
        json!({ "path": shown(&src), "kind": "created" }),
        "建文件夹广播 created: {changed}"
    );

    let file = src.join("main.rs");
    let created_file = client
        .rpc(
            m::FS_CREATE,
            json!({ "path": file.to_string_lossy(), "kind": "file" }),
        )
        .await;
    assert_eq!(
        created_file["result"],
        json!({ "path": shown(&file) }),
        "建文件回规范化路径: {created_file}"
    );
    assert_eq!(file.metadata().expect("文件在盘上").len(), 0, "空文件");
    let changed = client.notification(notifications::FS_CHANGED).await;
    assert_eq!(
        changed["params"],
        json!({ "path": shown(&file), "kind": "created" }),
        "{changed}"
    );

    let renamed = src.join("lib.rs");
    let rename_result = client
        .rpc(
            m::FS_RENAME,
            json!({
                "path": file.to_string_lossy(),
                "new_path": renamed.to_string_lossy(),
            }),
        )
        .await;
    assert_eq!(
        rename_result["result"],
        json!({ "path": shown(&renamed) }),
        "改名回新路径: {rename_result}"
    );
    assert!(!file.exists() && renamed.is_file(), "改名落盘");
    let changed = client.notification(notifications::FS_CHANGED).await;
    assert_eq!(
        changed["params"],
        json!({
            "path": shown(&renamed),
            "kind": "renamed",
            "old_path": shown(&file),
        }),
        "{changed}"
    );

    let deleted = client
        .rpc(m::FS_DELETE, json!({ "path": renamed.to_string_lossy() }))
        .await;
    assert_eq!(deleted["result"], json!({}), "删除回空对象: {deleted}");
    assert!(!renamed.exists(), "删除后不在原处");
    let changed = client.notification(notifications::FS_CHANGED).await;
    assert_eq!(
        changed["params"],
        json!({ "path": shown(&renamed), "kind": "deleted" }),
        "{changed}"
    );
    assert!(
        !client
            .notifications
            .iter()
            .any(|frame| frame["method"] == notifications::FS_CHANGED),
        "正好 4 条 fs.changed: {:?}",
        client.notifications
    );

    client.close().await;
    tokio::time::timeout(Duration::from_secs(10), daemon.stop())
        .await
        .expect("客户端走了以后停服务不该卡住")
        .expect("停服务不失败");
}
