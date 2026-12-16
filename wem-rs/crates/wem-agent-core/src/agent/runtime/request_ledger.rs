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
    /// None = 这条不带幂等 id
    pub fn begin(&mut self, request_id: Option<String>) {
        self.active = request_id;
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn has_display_entry(&self, request_id: &str) -> bool {
        self.recent.iter().any(|id| id == request_id)
    }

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
