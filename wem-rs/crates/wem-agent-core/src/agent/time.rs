pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        // 系统时钟早于 1970 才会失败：按 0 处理，时间戳仍可用
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
