//! 工具名纠错 — 模型写错工具名时给最近邻建议（业务侧的事，内核不猜）。
//!
//! read/read_file 这类近似名是模型的常见失误；让模型下一步就能自纠，
//! 而不是接着猜。纠正只影响「拒绝时回给模型的那句话」，不放宽名单。

/// 本步可用的工具名：纠错建议与可用清单都从这里取
pub fn available_tools(names: &[String]) -> Vec<&str> {
    names.iter().map(String::as_str).collect()
}

/// 名字写错时回给模型的一段话：最近邻建议，或可用清单
pub fn tool_hint(name: &str, available: &[&str]) -> Option<String> {
    if let Some(suggestion) = suggest_tool(name, available) {
        return Some(format!(
            "不认识工具 '{name}'。你是不是想用 '{suggestion}'？"
        ));
    }
    None
}

/// 名字可能带参数说明（`read_file(path=...)`）：取第一段作为纠错输入
pub fn tool_name_token(name: &str) -> &str {
    name.split(['(', ' ', ':']).next().unwrap_or(name)
}

/// 最近邻：先按名称距离找，再按词序重排找，最后按家族名找
pub fn suggest_tool(name: &str, available: &[&str]) -> Option<String> {
    let token = tool_name_token(name);
    let mut best: Option<(usize, &str)> = None;
    for candidate in available {
        let distance = name_distance(token, candidate);
        if distance <= 2 && best.map(|(d, _)| distance < d).unwrap_or(true) {
            best = Some((distance, candidate));
        }
    }
    if let Some((_, candidate)) = best {
        return Some(candidate.to_string());
    }
    if let Some(candidate) = available
        .iter()
        .find(|candidate| same_words_in_any_order(token, candidate))
    {
        return Some((*candidate).to_string());
    }
    let family = tool_family(token);
    available
        .iter()
        .find(|candidate| tool_family(candidate) == family && !family.is_empty())
        .map(|candidate| (*candidate).to_string())
}

/// 名称距离 = 编辑距离，但同家族名（read_file / read_files）打折
pub fn name_distance(name: &str, candidate: &str) -> usize {
    let distance = edit_distance(name, candidate);
    if tool_family(name) == tool_family(candidate) {
        distance.saturating_sub(1)
    } else {
        distance
    }
}

/// 同一组词换个顺序（file_read ↔ read_file）
pub fn same_words_in_any_order(a: &str, b: &str) -> bool {
    let mut first: Vec<&str> = a.split('_').filter(|part| !part.is_empty()).collect();
    let mut second: Vec<&str> = b.split('_').filter(|part| !part.is_empty()).collect();
    if first.len() < 2 || first.len() != second.len() {
        return false;
    }
    first.sort_unstable();
    second.sort_unstable();
    first == second
}

/// 家族名：下划线分段的第一段（read_file / read_files → read）
pub fn tool_family(name: &str) -> &str {
    name.split('_').next().unwrap_or(name)
}

/// 编辑距离（按字符，不走字节）
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let deletion = prev[j + 1] + 1;
            let insert = cur[j] + 1;
            let substitution = prev[j] + usize::from(ca != cb);
            cur[j + 1] = substitution.min(deletion).min(insert);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 短名 → 最近的完整名；差太远的名字不瞎猜
    #[test]
    fn suggest_tool_picks_nearest_name() {
        let available = ["read_file", "write_file", "shell_exec", "grep"];
        assert_eq!(
            suggest_tool("read", &available).as_deref(),
            Some("read_file")
        );
        assert_eq!(
            suggest_tool("write", &available).as_deref(),
            Some("write_file")
        );
        assert_eq!(suggest_tool("zzzzzz", &available), None);
    }

    #[test]
    fn edit_distance_counts_chars() {
        assert_eq!(edit_distance("read", "read"), 0);
        assert_eq!(edit_distance("read", "red"), 1);
        assert_eq!(edit_distance("read", "write"), 4);
    }

    /// 完全对不上的名字给出「不认识」+ 建议（有就带）
    #[test]
    fn unknown_tool_names_get_a_suggestion_or_nothing() {
        let available = ["read_file", "grep"];
        let hint = tool_hint("read", &available).expect("有建议");
        assert!(hint.contains("read_file"), "{hint}");
        assert!(tool_hint("zzzzzz", &available).is_none());
    }

    #[test]
    fn family_names_are_suggested() {
        let available = ["read_files", "grep"];
        assert_eq!(
            suggest_tool("read", &available).as_deref(),
            Some("read_files")
        );
    }

    /// 词序不同也算近似（file_read ↔ read_file）
    #[test]
    fn reordered_words_are_suggested() {
        let available = ["read_file"];
        assert_eq!(
            suggest_tool("file_read", &available).as_deref(),
            Some("read_file")
        );
    }

    /// 名字带参数说明时按第一段纠正
    #[test]
    fn tool_name_with_arguments_is_advised_by_its_first_token() {
        let available = ["read_file"];
        assert_eq!(
            suggest_tool("read_file(path=/tmp)", &available).as_deref(),
            Some("read_file")
        );
    }
}
