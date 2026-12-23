//! 独立使用的 JSONL 记录器：一行一条写命令（HistoryWrite 原样序列化），消息与
//! 边界进同一个文件。内存记录器在内核（runtime::recorder::InMemoryRecorder），
//! 落库的那一种是 recorder.rs
//!
//! 守内核的约束——先落盘、后返回：每行写完刷到磁盘才返回。
//!
//! 记录器自己保管一份重放状态（消息行 + 历史操作）：打开时先把文件里
//! 已有的行放回去，之后写一行、放一行。这样压缩边界在写入时就能对着完整的
//! 过去换算，越界当场拒写——与数据库那一路同一个时点、同一个判据。读回
//!（load_initial_context）走同一个放回函数，再交给与数据库同一个折叠
//!（history::fold_entries）

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;

use wem_agent_core::agent::inbox::{PendingMessage, QueuedInput};
use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::recorder::{ModelOutputFact, RunRecorder, ToolResultFact};
use wem_agent_core::agent::runtime::{RecorderBoundary, RecorderError, RunEnded};

use crate::agent::storage::history::{
    HistoryAction, HistoryActionEntry, HistoryWrite, fold_entries, replaced_through_seq,
};

// ─── 记录形状 ────────────────────────────────────────────────────

/// 文件里的行放回记录之后的形状：消息行按写入顺序从 0 起编号（与库里的
/// MAX(seq)+1 同义），操作各带落点。折叠只认这个形状
#[derive(Default)]
struct Log {
    rows: Vec<(i64, AgentMessage)>,
    actions: Vec<HistoryActionEntry>,
}

impl Log {
    fn push_message(&mut self, message: AgentMessage) {
        let seq = self.rows.last().map_or(0, |(seq, _)| seq + 1);
        self.rows.push((seq, message));
    }

    /// 放一条写命令进记录。落点与数据库写入时同一规则（repo::session_repo::append）：
    /// 压缩挂在自己的摘要上，清空、回退、运行结束挂在当时最后一条消息上（没有
    /// 消息是 -1）；回退的通知跟在操作之后进记录
    fn place(&mut self, write: HistoryWrite) -> Result<(), String> {
        let next_seq = self.rows.last().map_or(0, |(seq, _)| seq + 1);
        let action = match write {
            HistoryWrite::Message(message) => {
                self.push_message(message);
                return Ok(());
            }
            HistoryWrite::Compact {
                summary,
                replaced_messages,
            } => {
                self.push_message(summary);
                let view = self.view();
                let replaced_through_seq = replaced_through_seq(&view, replaced_messages)
                    .ok_or_else(|| {
                        format!(
                            "压缩边界落在视图之外：视图只有 {} 条，要取代 {replaced_messages} 条",
                            view.len()
                        )
                    })?;
                HistoryAction::Compact {
                    summary_seq: next_seq,
                    replaced_through_seq,
                }
            }
            HistoryWrite::Rewind {
                target_seq,
                snapshot_point,
                reason,
                notice,
            } => {
                self.push_message(notice);
                HistoryAction::Rewind {
                    target_seq,
                    snapshot_point,
                    reason,
                }
            }
            HistoryWrite::Clear => HistoryAction::Clear,
            HistoryWrite::RunEnded { run } => HistoryAction::RunEnded { run },
        };
        let at_seq = match &action {
            HistoryAction::Compact { summary_seq, .. } => *summary_seq,
            _ => next_seq - 1,
        };
        self.actions.push(HistoryActionEntry {
            seq: self.actions.len() as i64,
            at_seq,
            action,
        });
        Ok(())
    }

    /// 当前有效视图（与数据库同一个折叠）
    fn view(&self) -> Vec<(i64, AgentMessage)> {
        fold_entries(&self.borrowed_rows(), &self.actions)
    }

    fn borrowed_rows(&self) -> Vec<(i64, &AgentMessage)> {
        self.rows
            .iter()
            .map(|(seq, message)| (*seq, message))
            .collect()
    }
}

// ─── JSONL 记录器 ──────────────────────────────────────────────

/// JSONL 记录器：一行一条，追加写；每行写完刷到磁盘才返回。
/// 每行一次 fsync 是「返回 Ok 即已持久」这个承诺的代价
pub struct JsonlRecorder {
    /// 文件与重放状态在同一把锁下推进：边界换算永远对着已落盘的全部行
    state: Mutex<(File, Log)>,
}

impl JsonlRecorder {
    /// 打开（不存在就创建）一个追加写的记录文件。已有内容先放回记录：之后的
    /// 压缩边界要对完整的过去换算；文件里有坏行就打不开——静默跳过会让之后的
    /// 边界落错位置
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| format!("打开记录文件失败 {}: {error}", path.display()))?;
        let mut log = Log::default();
        for line in read_lines(path)? {
            let write = parse_line(&line, path).map_err(|error| {
                format!("{error}（打开记录器时要放回已有的行，放不回去就不能继续追加）")
            })?;
            log.place(write)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Ok(Self {
            state: Mutex::new((file, log)),
        })
    }

    fn write(&self, write: HistoryWrite) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&write).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (file, log) = &mut *state;
        // 先放回记录再写文件：放不回去（压缩越界）的行不落盘，文件与记录不分叉
        log.place(write)?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_data().map_err(|error| error.to_string())
    }
}

#[async_trait]
impl RunRecorder for JsonlRecorder {
    /// 入队账不落文件：文件只记对话事实，排队中的输入在被取走时才成为消息
    fn enqueued(&self, _id: &str, _input: &QueuedInput) -> Result<(), RecorderError> {
        Ok(())
    }

    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError> {
        let message = output.to_message();
        self.write(HistoryWrite::Message(message.clone()))
            .map_err(RecorderError::History)?;
        Ok(message)
    }

    async fn interrupted_output(
        &self,
        text: String,
        thinking: String,
    ) -> Result<AgentMessage, RecorderError> {
        let message = ModelOutputFact::interrupted(text, thinking).to_message();
        self.write(HistoryWrite::Message(message.clone()))
            .map_err(RecorderError::History)?;
        Ok(message)
    }

    async fn tool_results(
        &self,
        results: &[ToolResultFact],
    ) -> Result<AgentMessage, RecorderError> {
        let message = ToolResultFact::to_message(results);
        self.write(HistoryWrite::Message(message.clone()))
            .map_err(RecorderError::History)?;
        Ok(message)
    }

    async fn claimed_inputs(
        &self,
        inputs: &[PendingMessage],
    ) -> Result<Vec<AgentMessage>, RecorderError> {
        for input in inputs {
            self.write(HistoryWrite::Message(input.input.message.clone()))
                .map_err(RecorderError::History)?;
        }
        Ok(inputs
            .iter()
            .map(|input| input.input.message.clone())
            .collect())
    }

    async fn notice(&self, message: AgentMessage) -> Result<(), RecorderError> {
        self.write(HistoryWrite::Message(message))
            .map_err(RecorderError::History)
    }

    async fn run_ended(&self, run: RunEnded) -> Result<(), RecorderError> {
        self.write(HistoryWrite::RunEnded { run })
            .map_err(RecorderError::History)
    }

    /// 上下文管理器的边界与循环事实写进同一个文件：load_initial_context 读回时
    /// 才认得出压缩从哪条起算
    async fn boundary(&self, boundary: RecorderBoundary) -> Result<(), RecorderError> {
        self.write(boundary.into()).map_err(RecorderError::History)
    }
}

// ─── 读回 ────────────────────────────────────────────────────────

/// 读回有效消息：按写入顺序把每行放回记录，再走与数据库同一个折叠
pub fn load_initial_context(path: &Path) -> Result<Vec<AgentMessage>, String> {
    let mut log = Log::default();
    for line in read_lines(path)? {
        let write = parse_line(&line, path)?;
        log.place(write)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(log.view().into_iter().map(|(_, message)| message).collect())
}

/// 文件的全部非空行。坏行（读不出来）报错并指出行号
fn read_lines(path: &Path) -> Result<Vec<(usize, String)>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读记录文件失败 {}: {error}", path.display()))?;
    Ok(text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| (index + 1, line.to_string()))
        .collect())
}

fn parse_line((line_no, line): &(usize, String), path: &Path) -> Result<HistoryWrite, String> {
    serde_json::from_str::<HistoryWrite>(line)
        .map_err(|error| format!("{}:{line_no} 不是合法的记录行: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::{AgentMessage, MessageKind};
    use crate::agent::runtime::RunOutcome;
    use wem_agent_core::agent::inbox::{DeliveryTiming, InputOrigin, QueuedInput};
    use wem_agent_core::model::vocabulary::{ContentBlock, Tag};

    fn user(text: &str) -> HistoryWrite {
        HistoryWrite::Message(AgentMessage::user(text))
    }

    fn summary(text: &str, replaced_messages: usize) -> HistoryWrite {
        HistoryWrite::Compact {
            summary: AgentMessage::compact(text),
            replaced_messages,
        }
    }

    fn rewind(target_seq: i64) -> HistoryWrite {
        HistoryWrite::Rewind {
            target_seq,
            snapshot_point: None,
            reason: "test".into(),
            notice: AgentMessage::notice("已回退"),
        }
    }

    fn texts(messages: &[AgentMessage]) -> Vec<String> {
        messages
            .iter()
            .filter_map(|message| message.text_content().map(str::to_string))
            .collect()
    }

    /// 同一段历史分别写进 JSONL 与数据库，读回的有效视图逐条相同：折叠只有
    /// 一份定义，两条存储不许各折各的
    #[test]
    fn replay_folds_the_same_view_as_the_database_for_a_mixed_history() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        let recorder = JsonlRecorder::open(&path).unwrap();
        let db = crate::repo::init_memory_db();

        let history = vec![
            user("m0"),
            HistoryWrite::Message(AgentMessage::assistant("m2")),
            summary("S", 2),
            user("m4"),
            rewind(2),
            user("m6"),
            HistoryWrite::RunEnded {
                run: RunEnded {
                    outcome: RunOutcome::Completed,
                    error: None,
                    at: "t".into(),
                },
            },
            HistoryWrite::Clear,
            user("m8"),
            summary("S2", 0),
        ];
        for write in &history {
            recorder.write(write.clone()).unwrap();
            crate::repo::session_repo::write_history(&db, "a", None, write, "t").unwrap();
        }

        let from_jsonl = load_initial_context(&path).unwrap();
        let from_db = crate::repo::session_repo::effective_messages(&db, "a").unwrap();
        assert_eq!(
            texts(&from_jsonl),
            ["S2", "m8"],
            "清空后只剩 m8，第二条压缩只加摘要"
        );
        assert_eq!(texts(&from_jsonl), texts(&from_db));
        assert_eq!(
            format!("{from_jsonl:?}"),
            format!("{from_db:?}"),
            "两条存储读回的视图分叉"
        );
    }

    /// 重新打开已有的文件：之前的行先放回记录，之后的压缩边界对着完整的过去换算；
    /// 读回与写入时的视图一致
    #[test]
    fn reopening_replays_the_file_so_later_boundaries_see_the_whole_past() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        {
            let recorder = JsonlRecorder::open(&path).unwrap();
            recorder.write(user("m0")).unwrap();
            recorder.write(user("m1")).unwrap();
        }
        let recorder = JsonlRecorder::open(&path).unwrap();
        recorder.write(summary("S", 2)).unwrap();

        assert_eq!(texts(&load_initial_context(&path).unwrap()), ["S"]);
    }

    /// 压缩要取代的比视图里有的还多：写入时拒写，文件里不多出一行——与数据库
    /// 同一个时点报错
    #[test]
    fn a_compact_boundary_past_the_view_is_refused_at_write_time() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        let recorder = JsonlRecorder::open(&path).unwrap();
        recorder.write(user("m0")).unwrap();

        let error = recorder.write(summary("S", 2)).unwrap_err();

        assert!(error.contains("视图只有 1 条"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap().lines().count(),
            1,
            "被拒的行不落盘"
        );
        assert_eq!(texts(&load_initial_context(&path).unwrap()), ["m0"]);
    }

    /// 文件里有坏行：打开与读回都报错并指出行号，不静默跳过
    #[test]
    fn a_corrupt_line_is_reported_with_its_line_number() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        JsonlRecorder::open(&path)
            .unwrap()
            .write(user("m0"))
            .unwrap();
        // 写到一半断电留下的半行
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"type\":\"mes")
            .unwrap();

        let error = load_initial_context(&path).unwrap_err();
        assert!(error.contains(":2 不是合法的记录行"), "{error}");
        assert!(JsonlRecorder::open(&path).is_err(), "坏文件不能继续追加");
    }

    /// 入队账不落文件；一条写命令一行，行就是 HistoryWrite 的 serde 形状
    #[test]
    fn one_write_is_one_line_and_the_queue_is_not_recorded() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        let recorder = JsonlRecorder::open(&path).unwrap();
        recorder
            .enqueued(
                "q1",
                &QueuedInput {
                    message: AgentMessage::user("queued"),
                    priority: 0,
                    timing: DeliveryTiming::NextTurn,
                    origin: InputOrigin {
                        kind: "user".into(),
                        id: None,
                        display_name: None,
                    },
                },
            )
            .unwrap();
        recorder.write(HistoryWrite::Clear).unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"type\":\"clear\"}\n",
            "入队不落文件；一行的标签与 HistoryWrite 的变体名一致"
        );
    }

    /// 回退后的视图：目标处当时的视图整个回来，通知接在后面
    #[test]
    fn rewind_after_compaction_restores_the_view_as_of_the_target() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        let recorder = JsonlRecorder::open(&path).unwrap();
        recorder.write(user("m0")).unwrap();
        recorder.write(user("m1")).unwrap();
        recorder.write(summary("S", 2)).unwrap();
        recorder.write(user("m3")).unwrap();
        recorder.write(rewind(0)).unwrap();

        assert_eq!(
            texts(&load_initial_context(&path).unwrap()),
            ["m0", "已回退"],
            "压缩对回退到的位置不再生效，m3 不再进视图"
        );
        assert_eq!(
            load_initial_context(&path).unwrap()[0].kind(),
            &MessageKind::Conversation
        );
    }

    /// 标签随结果块落盘、随消息读回：一条读文件的结果带着 file.seen 写进文件，
    /// 重放读回的那条消息上标签还在；没有标签的行读回是空
    #[test]
    fn tags_ride_with_the_message_through_the_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        let recorder = JsonlRecorder::open(&path).unwrap();
        let tag = Tag::new(
            "file.seen",
            "l:/work/a.rs",
            serde_json::json!({ "version": "v1", "ranges": null, "exists": true }),
        );
        let message = AgentMessage::tool_results(vec![ContentBlock::ToolResult {
            tool_use_id: "t1".into(),
            content: vec![ContentBlock::Text { text: "ok".into() }],
            is_error: false,
            artifact: None,
            task_id: None,
            tags: vec![tag.clone()],
        }]);
        recorder
            .write(HistoryWrite::Message(message.clone()))
            .unwrap();
        // 一行没有任何标签的记录，手工追加
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(
                b"{\"type\":\"message\",\"role\":\"user\",\"kind\":\"conversation\",\"content\":[{\"type\":\"text\",\"text\":\"plain\"}]}\n",
            )
            .unwrap();

        let loaded = load_initial_context(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        let tags_of = |message: &AgentMessage| -> Vec<Tag> {
            message
                .content()
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::ToolResult { tags, .. } => Some(tags.clone()),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        assert_eq!(tags_of(&loaded[0]), vec![tag], "标签随块落盘读回");
        assert!(tags_of(&loaded[1]).is_empty(), "没有标签的行读回是空");
    }

    #[test]
    fn tool_change_block_rides_with_the_notice_through_the_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("history.jsonl");
        let recorder = JsonlRecorder::open(&path).unwrap();
        let added = wem_agent_core::model::ToolDef {
            name: "grep".into(),
            description: "搜索".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let removed = wem_agent_core::model::ToolDef {
            name: "read_file".into(),
            description: "读文件".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let message =
            AgentMessage::tool_change(vec![added.clone()], vec![removed.clone()], "工具变化");
        recorder
            .write(HistoryWrite::Message(message.clone()))
            .unwrap();

        let loaded = load_initial_context(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].kind(), &MessageKind::Notice);
        assert_eq!(loaded[0].text_content(), Some("工具变化"));
        assert_eq!(
            loaded[0].content(),
            message.content(),
            "ToolChange 块原样读回"
        );
    }
}
