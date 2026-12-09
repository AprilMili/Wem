//! 请求幂等账 —— 同一个 request_id 还在这台 runtime 的账上就到此为止。
//!
//! 两笔账：正在跑的那一条（active）与最近处理过的若干条（recent）。判定只在这里，
//! 调用方不各自比较字符串

use std::collections::VecDeque;

/// 最近处理过的 request_id 保留条数：客户端重连补发只回看最近这几条
const MAX_RECENT_REQUEST_IDS: usize = 128;

#[derive(Default)]
pub struct RequestLedger {
    active: Option<String>,
    recent: VecDeque<String>,
}

impl RequestLedger {
    /// 新一条开始跑：记成当前活跃的那条（None = 这条不带幂等 id）
    pub fn begin(&mut self, request_id: Option<String>) {
        self.active = request_id;
    }

    /// 当前活跃的 request_id（同一条重发时据此判重）
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// 这条 id 是否已经在最近处理过的账上
    pub fn is_known(&self, request_id: &str) -> bool {
        self.recent.iter().any(|id| id == request_id)
    }

    /// 收尾：活跃的那条挪进 recent（重复的不重复记，超出上限丢最老的）
    pub fn finish(&mut self) {
        let Some(request_id) = self.active.take() else {
            return;
        };
        if self.recent.iter().any(|id| id == &request_id) {
            return;
        }
        self.recent.push_back(request_id);
        while self.recent.len() > MAX_RECENT_REQUEST_IDS {
            self.recent.pop_front();
        }
    }
}
