//! 知识库里发生的事：改完一篇、删掉一篇。

use tokio::sync::broadcast;

use super::workspaces::Knowledge;

/// 知识库里发生的事。接口处理完一次改动会发一条，监听扫出变化也会发。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KnowledgeEvent {
    /// 一个工作空间里的一篇文档变了：新建、改标题、换了文件夹、改了内容。正开着它的界面
    /// 该重新拉它。
    Changed { workspace: String, doc_id: String },
    /// 一个工作空间里的一篇文档被删了。
    Deleted { workspace: String, doc_id: String },
}

impl Knowledge {
    /// 订阅变更。收的人慢了会丢掉几条，丢掉的那几条已经过时，重新拉一次就对。
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<KnowledgeEvent> {
        self.events.subscribe()
    }

    /// 告诉所有连接：一篇文档变了，或者被删了。
    pub(super) fn announce(&self, event: KnowledgeEvent) {
        // 没有人订阅时发送会报错，那不是需要处理的事
        let _ = self.events.send(event);
    }
}
