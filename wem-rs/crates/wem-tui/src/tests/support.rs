//! 测试支撑（仅测试编译）
//!
//! 渲染层与状态层的测试都需要一个可用的 App：这里用 MemoryDaemon（内存
//! 实现）构造，测试不连网。放在共用模块里，免得每个测试文件各抄一份。

use std::collections::HashMap;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use wem_agent::agent::catalog::snapshot::CatalogSnapshot;
use wem_agent::agent::catalog::{Catalog, EndpointInfo, ModelInfo};
use wem_agent::agent::sessions::SessionRegistry;
use wem_agent::agent::sessions::settings::SessionSettings;
use wem_agent::agent::tools::ToolRegistry;
use wem_agent::repo::init_memory_db;
use wem_protocol::settings::ThinkingLevelConfig;
use wem_protocol::wire::agent::config::ThinkingSourceView;
use wem_protocol::wire::agent::event::{QuestionOptionView, UserQuestionView};
use wem_protocol::wire::agent::model::ModelEntryView;
use wem_protocol::wire::agent::run::{DeliveryMode, InboundSourceView};
use wem_protocol::wire::agent::session::{
    ReadinessFindingView, ReadinessLevelView, RosterEntryView, RosterStatus, SessionRosterView,
};
use wem_provider::ModelApiKind;

use crate::app::App;
use crate::app::root::agent_comm::{PendingQuestion, QueuedInput};
use crate::daemon_api::DaemonApi;
use crate::tests::MemoryDaemon;

/// 本进程的 WEM_DATA_ROOT 与家目录（USERPROFILE / HOME）指到同一个独占临时目录：
/// 界面测试不再读写真实的开发数据根（exe 往上找 .git 得到的那份 .wem_develop——
/// 开发者的 tui-state.json、命令文件、会话目录都在里面，测试按键走到保存路径会
/// 把它覆盖掉），也不在真实家目录里建 ~/.wem。
///
/// 家目录必须一起搬：WEM_DATA_ROOT 管不到它，全局助手的工作区（~/.wem/workspace）
/// 与全局权限配置直接读家目录。
///
/// 触碰数据根之前必须调用：App::new 一进去就读 tui-state.json，环境变量是
/// 进程级的，晚一步就已经读到了。目录不删——静态量在进程退出时不跑析构，能
/// 覆盖整个测试进程生命周期的只有不删；名字带前缀，垃圾一眼认得出。
pub(crate) fn init_test_data_root() {
    static DATA_ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DATA_ROOT.get_or_init(|| {
        let dir = tempfile::Builder::new()
            .prefix("wem-test-")
            .tempdir()
            .expect("系统临时目录不可用，测试无法隔离数据根");
        // SAFETY: 只在第一次进入时写一次，此后不再修改；进程内并发读安全
        unsafe {
            std::env::set_var("WEM_DATA_ROOT", dir.path());
            // ~ 只认这两个变量（Windows 优先 USERPROFILE），家目录跟着搬
            std::env::set_var("USERPROFILE", dir.path());
            std::env::set_var("HOME", dir.path());
        }
        dir
    });
}

/// 内存 App（MemoryDaemon + 内存库）：所有 UI 测试的起点
pub(crate) async fn test_app() -> App {
    test_app_mode(false).await.0
}

/// 带 daemon 句柄的内存 App：测试要改 daemon 的返回（如模拟热重载后清单变了）时用
pub(crate) async fn test_app_with_daemon() -> (App, Arc<MemoryDaemon>) {
    test_app_mode(false).await
}

/// 名册行夹具：agent_id 指向自身，name/summary 留空（要断言的测试自己填）
pub(crate) fn roster_entry(id: &str, status: RosterStatus) -> RosterEntryView {
    RosterEntryView {
        id: id.into(),
        agent_id: Some(id.into()),
        name: String::new(),
        summary: String::new(),
        status,
        model: "test".into(),
        thinking: ThinkingLevelConfig::Medium,
        thinking_source: ThinkingSourceView::Global,
        thinking_levels: vec![
            ThinkingLevelConfig::Off,
            ThinkingLevelConfig::Medium,
            ThinkingLevelConfig::High,
        ],
        running_tasks: 0,
        started_at: None,
        finished_at: None,
        exit_code: None,
        readiness: Vec::new(),
    }
}

/// 模型清单条目夹具：选择串 + 跟随下层时的生效档 + 能选的档（含 off）
pub(crate) fn model_entry(
    model: &str,
    thinking: ThinkingLevelConfig,
    thinking_levels: &[ThinkingLevelConfig],
) -> ModelEntryView {
    ModelEntryView {
        model: model.into(),
        thinking,
        thinking_levels: thinking_levels.to_vec(),
    }
}

/// 装配自检发现夹具：档位 + 原因
pub(crate) fn readiness_finding(level: ReadinessLevelView, message: &str) -> ReadinessFindingView {
    ReadinessFindingView {
        level,
        message: message.to_string(),
    }
}

/// 排队条目夹具：用户自己的输入，Steer 档（下一个 step 边界并入当前轮）
pub(crate) fn queued(id: &str, text: &str) -> QueuedInput {
    QueuedInput {
        id: id.to_string(),
        text: text.to_string(),
        source: InboundSourceView::User,
        delivery: DeliveryMode::Steer,
    }
}

/// 名册夹具：主 agent（idle）+ 运行中的子 agent + 归属主 agent 的任务
pub(crate) fn roster_with(subs: &[&str], tasks: &[&str]) -> SessionRosterView {
    SessionRosterView {
        main_agent: roster_entry("main", RosterStatus::Idle),
        sub_agents: subs
            .iter()
            .map(|id| roster_entry(id, RosterStatus::Running))
            .collect(),
        tasks: tasks
            .iter()
            .map(|id| {
                let mut task = roster_entry(id, RosterStatus::Running);
                task.agent_id = Some("main".into());
                task
            })
            .collect(),
    }
}

/// 启动页测试：不自动恢复或新建，直接打开当前文件夹会话列表
pub(crate) async fn test_app_with_session_picker() -> App {
    test_app_mode(true).await.0
}

async fn test_app_mode(start_in_session_picker: bool) -> (App, Arc<MemoryDaemon>) {
    init_test_data_root();
    let db = init_memory_db();
    let provider = wem_provider::EndpointConfig {
        api_key: "k".into(),
        base_url: "http://localhost".into(),
        model: "test".into(),
        max_tokens: 1000,
        http_headers: HashMap::new(),
        temperature: None,
        default_temperature: None,
        thinking: wem_agent_core::model::ThinkingLevel::Off,
        thinking_budget: None,
        vision_models: Default::default(),
        allow_empty_signature: false,
        no_vision_text: Some("<no-vision>".into()),
        prompt_cache_key: None,
        tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
    };
    let info = EndpointInfo {
        id: "test".into(),
        name: "test".into(),
        base_url: "http://localhost".into(),
        protocol: ModelApiKind::Chat,
        api_key: None,
        env_key: None,
        thinking: None,
        thinking_budget: None,
        max_tokens: None,
        temperature: None,
        http_headers: HashMap::new(),
        env_http_headers: HashMap::new(),
        models: vec![ModelInfo {
            id: "test".into(),
            capabilities: Some(wem_agent_core::model::ModelCapabilities {
                context_window: 200_000,
                max_output: 8_192,
                input: wem_agent_core::model::ModelInput {
                    text: true,
                    image: false,
                },
                thinking_levels: Vec::new(),
                cost: wem_agent_core::model::ModelCost::default(),
                tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
            }),
            thinking: None,
        }],
        allow_empty_signature: false,
    };
    let registry = Catalog::from_endpoints(vec![(provider, info)]).expect("test registry");
    // 数据根与全局助手工作区按本机布局取：init_test_data_root 已把它们指到临时目录
    let runtime = Arc::new(SessionRegistry::with_db(
        db,
        CatalogSnapshot {
            catalog: registry,
            ..Default::default()
        },
        SessionSettings {
            max_sub_agents: 4,
            ..Default::default()
        },
        ToolRegistry::new(),
        &wem_layout::data_root(),
        &wem_layout::assistant_working_dir(),
    ));
    let memory = Arc::new(MemoryDaemon::new(runtime));
    let daemon: Arc<dyn DaemonApi> = memory.clone();
    let client = daemon.clone();
    let mut app = App::new(
        daemon,
        Some("test".into()),
        // 工作目录只是「当前文件夹」的标识（自定义命令的锚点、会话归属、状态栏
        // 显示），测试不往它里面落文件，所以借系统临时目录即可，不必为它管生命周期
        std::env::temp_dir(),
        start_in_session_picker,
    )
    .await;
    // 界面启动不再自动建会话（真实行为：第一句话才建）。启动页的测试要的就是「还没进
    // 会话」这个状态，其余测试都在「已经在会话里」的前提下断言，所以这里替它们建好。
    if !start_in_session_picker && app.agent.session_id.is_empty() {
        let session_id = client
            .create_session(None)
            .await
            .expect("内存内核建会话只会在配置有问题时失败");
        app.agent.client.set_focus(&session_id);
        app.agent.session_id = session_id;
    }
    (app, memory)
}

/// 裸键事件（无修饰键）：测试里写 key(KeyCode::Esc) 比 KeyEvent::from 短
pub(crate) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::from(code)
}

/// Ctrl 组合键事件（readline 那批快捷键）
pub(crate) fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// 提问浮层样本：两题（题 0 单选 2 选项，题 1 多选 3 选项）——
/// 单选 / 多选 / 「其它」三种形态在一份样本里都能测
pub(crate) fn question_ctx() -> PendingQuestion {
    let mkq = |id: &str, n: usize, multi: bool| UserQuestionView {
        id: id.into(),
        header: id.into(),
        question: format!("{id}?"),
        detail: None,
        options: (0..n)
            .map(|i| QuestionOptionView {
                label: format!("o{i}"),
                description: String::new(),
            })
            .collect(),
        multi_select: multi,
    };
    let questions = vec![mkq("a", 2, false), mkq("b", 3, true)];
    PendingQuestion {
        selected: vec![Vec::new(); questions.len()],
        custom: vec![None; questions.len()],
        questions,
        current: 0,
        cursor: 0,
        typing: false,
        auto_resolution_ms: None,
        auto_resolve_at: None,
        interacted: false,
        submitted: None,
        confirm_armed: false,
    }
}

/// 后端收到的一次操作，按先后记进 CursorRecorder::ops
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BackendOp {
    Cell(u16, u16),
    MoveTo(u16, u16),
    Show,
    Hide,
    /// 后端被要求出帧。生产里 FrameWriter 吞掉这一下，帧只从主循环末尾的 flush
    /// 出去；记下来是为了断言「一帧的画面与光标落位之间不出帧」
    Flush,
    /// 经后端写出的原始字节（同步更新块的两端）
    Bytes(Vec<u8>),
}

/// 记录后端：把 ratatui 对终端的光标指令记下来（TestBackend 不记录光标，
/// 而「帧里有没有光标位置」正是输入框焦点唯一的可见证据）；每格绘制、显隐、
/// flush 与原始字节按先后记进 ops，run.rs 的帧测试据此看一帧里的出帧顺序
pub(crate) struct CursorRecorder {
    size: ratatui::layout::Size,
    /// 本帧最后一次光标指令：Some(Some(pos)) = 位置，Some(None) = 隐藏
    pub(crate) show: Option<ratatui::layout::Position>,
    pub(crate) hide_count: usize,
    pub(crate) show_count: usize,
    shown: bool,
    /// 是否处在同步更新块（BSU/ESU）里：由 write 写出的转义序列跟踪
    in_sync_block: bool,
    /// 模拟「块内光标指令不生效」的终端：块内的显隐与定位当没发过
    ignore_cursor_in_sync: bool,
    /// 上一帧开始以来后端收到的操作（begin_frame 清空）
    pub(crate) ops: Vec<BackendOp>,
}

impl CursorRecorder {
    pub(crate) fn new(width: u16, height: u16) -> Self {
        Self {
            size: ratatui::layout::Size { width, height },
            show: None,
            hide_count: 0,
            show_count: 0,
            shown: false,
            in_sync_block: false,
            ignore_cursor_in_sync: false,
            ops: Vec::new(),
        }
    }

    /// 模拟「同步更新块里的光标指令不生效」的终端：块内显隐与定位既不进 ops、
    /// 也不改已知光标状态——块外那次落位是这类终端上唯一有效的
    pub(crate) fn ignore_cursor_in_sync_block(&mut self) {
        self.ignore_cursor_in_sync = true;
    }

    /// 上一帧结束后光标是否可见
    pub(crate) fn visible(&self) -> bool {
        self.shown
    }

    /// 新的一帧开始：之前的操作记录不再属于本帧
    pub(crate) fn begin_frame(&mut self) {
        self.ops.clear();
    }
}

impl ratatui::backend::Backend for CursorRecorder {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        self.ops
            .extend(content.map(|(x, y, _)| BackendOp::Cell(x, y)));
        Ok(())
    }

    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        if self.ignore_cursor_in_sync && self.in_sync_block {
            return Ok(());
        }
        self.hide_count += 1;
        self.shown = false;
        self.show = None;
        self.ops.push(BackendOp::Hide);
        Ok(())
    }

    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        if self.ignore_cursor_in_sync && self.in_sync_block {
            return Ok(());
        }
        self.show_count += 1;
        self.shown = true;
        self.ops.push(BackendOp::Show);
        Ok(())
    }

    fn get_cursor_position(&mut self) -> Result<ratatui::layout::Position, Self::Error> {
        Ok(self
            .show
            .unwrap_or(ratatui::layout::Position { x: 0, y: 0 }))
    }

    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        position: P,
    ) -> Result<(), Self::Error> {
        if self.ignore_cursor_in_sync && self.in_sync_block {
            return Ok(());
        }
        let position = position.into();
        self.show = Some(position);
        self.ops.push(BackendOp::MoveTo(position.x, position.y));
        Ok(())
    }

    fn clear(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn clear_region(
        &mut self,
        _clear_type: ratatui::backend::ClearType,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn size(&self) -> Result<ratatui::layout::Size, Self::Error> {
        Ok(self.size)
    }

    fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
        Ok(ratatui::backend::WindowSize {
            columns_rows: self.size,
            pixels: self.size,
        })
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.ops.push(BackendOp::Flush);
        Ok(())
    }
}

impl std::io::Write for CursorRecorder {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.ops.push(BackendOp::Bytes(buf.to_vec()));
        // 同步更新块的两端经后端 Write 写出：按字节顺序跟踪块内外
        let mut i = 0;
        while i + 8 <= buf.len() {
            if &buf[i..i + 8] == b"\x1b[?2026h" {
                self.in_sync_block = true;
                i += 8;
            } else if &buf[i..i + 8] == b"\x1b[?2026l" {
                self.in_sync_block = false;
                i += 8;
            } else {
                i += 1;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 测试后端缓冲的一行拼成字符串，字符串下标等于格子列号：宽字符占两格，第二格
/// 可能是空串也可能是空格，遇到宽字符就连它的续格一起算成两列，下标才不会错位
pub(crate) fn screen_row(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
    use unicode_width::UnicodeWidthStr;
    let mut row = String::new();
    let mut x = 0u16;
    while x < buffer.area.width {
        let symbol = buffer[(x, y)].symbol();
        if symbol.is_empty() {
            row.push(' ');
        } else if symbol.width() == 2 {
            row.push_str(symbol);
            row.push(' ');
            x += 1;
        } else {
            row.push_str(symbol);
        }
        x += 1;
    }
    row
}

/// 在测试后端的缓冲里找一段文本的起始格（返回 (列, 行)），找不到就 panic。
/// 每行按 screen_row 拼接：宽字符之间会夹着占位，needle 要么不含宽字符，要么
/// 写成带占位的样子（如 "已 复 制"）
pub(crate) fn find_text_cell(buffer: &ratatui::buffer::Buffer, needle: &str) -> (u16, u16) {
    for y in 0..buffer.area.height {
        let row = screen_row(buffer, y);
        // find 给的是字节偏移（边框的 │ 就占 3 字节），列号要按字符数算
        if let Some(col) = row.find(needle).map(|at| row[..at].chars().count()) {
            return (col as u16, y);
        }
    }
    panic!("缓冲里找不到 {needle:?}");
}

/// agent.config.read 的样例：一个端点两个模型（一个不思考、一个带思考档与
/// 价格），默认模型取后一个——配置表单的读写与校验测试共用这一份
pub(crate) fn agent_config_json() -> serde_json::Value {
    serde_json::json!({
        "model": "deepseek/mv",
        "endpoints": [
            {
                "id": "deepseek", "name": "DeepSeek", "protocol": "responses",
                "base_url": "https://api.deepseek.com", "api_key": "***3456",
                "env_key": "DEEPSEEK_API_KEY",
                "models": [
                    { "id": "m1", "capabilities": {
                        "context_window": 128000, "max_output": 8192,
                        "input": { "text": true, "image": false },
                        "thinking_levels": [],
                        "cost": { "input_per_million": 0.0, "output_per_million": 0.0 }
                    } },
                    { "id": "mv", "capabilities": {
                        "context_window": 128000, "max_output": 16384,
                        "input": { "text": true, "image": true },
                        "thinking_levels": ["low", "high"],
                        "cost": { "input_per_million": 1.5, "output_per_million": 2.0 }
                    } }
                ]
            }
        ]
    })
}
