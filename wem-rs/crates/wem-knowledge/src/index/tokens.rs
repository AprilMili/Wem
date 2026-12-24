//! 切词：正文进索引前和查询串都先切成词元。
//!
//! 全文索引的分词器（unicode61）把连续的汉字当成一个词，不动它。所以汉字由 jieba 在这里
//! 先切好，词元用空格连起来交给索引；查询也走同一个切法，再按词元拼成短语。
//!
//! 词典载入约 0.75 秒，全进程只载一次，第一次用到时才载。

use std::sync::OnceLock;

use jieba_rs::Jieba;

static JIEBA: OnceLock<Jieba> = OnceLock::new();

fn jieba() -> &'static Jieba {
    JIEBA.get_or_init(Jieba::new)
}

/// 切成词元，丢掉空白和标点：它们在全文索引里不占词位，留着只会让前缀落到标点上。
/// 开 HMM，词典里没有的词也按上下文拼出来。留下的词元只含汉字、字母、数字这类字符，
/// 不会有引号——phrase 把它们放进引号时不必再转义。
pub(super) fn of(text: &str) -> Vec<&str> {
    jieba()
        .cut(text, true)
        .into_iter()
        .filter(|token| token.chars().any(char::is_alphanumeric))
        .collect()
}

/// 存进全文索引的形状：词元用空格隔开，索引的分词器按空白切回一个个词位。
pub(super) fn joined(text: &str) -> String {
    of(text).join(" ")
}

/// 全文索引的 MATCH 串：相邻的词元引成一个短语，最后一个词元可以只匹配开头。
/// 词元整段引在引号里，全文索引的语法字符（AND、OR、*、- 之类）都只是字面量。
pub(super) fn phrase(tokens: &[&str]) -> String {
    format!("\"{}\"*", tokens.join(" "))
}

/// 切完只有一个汉字：它多半嵌在别的词里，按词匹配靠不住，查询固定走子串。
pub(super) fn is_single_han(tokens: &[&str]) -> bool {
    match tokens {
        [token] => {
            let mut chars = token.chars();
            matches!((chars.next(), chars.next()), (Some(c), None) if is_han(c))
        }
        _ => false,
    }
}

fn is_han(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2FA1F}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn han_runs_are_cut_into_words_and_punctuation_is_dropped() {
        assert_eq!(of("工具系统"), vec!["工具", "系统"]);
        assert_eq!(of("索引库，很重要。"), vec!["索引", "库", "很", "重要"]);
        assert_eq!(of("Design notes 2026"), vec!["Design", "notes", "2026"]);
        assert!(of("   ").is_empty(), "空白切不出词");
        assert!(of("***，。").is_empty(), "标点切不出词");
    }

    #[test]
    fn joined_is_the_space_separated_token_string_the_index_stores() {
        assert_eq!(joined("工具系统的 design 笔记"), "工具 系统 的 design 笔记");
        assert_eq!(joined("，"), "", "没有词就是空串");
    }

    #[test]
    fn a_phrase_quotes_the_words_and_leaves_only_the_last_one_open() {
        assert_eq!(phrase(&["索引", "数据"]), "\"索引 数据\"*");
        assert_eq!(phrase(&["工具"]), "\"工具\"*");
        assert_eq!(
            phrase(&["OR", "NOT"]),
            "\"OR NOT\"*",
            "语法词在引号里只是字面量"
        );
    }

    #[test]
    fn a_query_cut_into_one_han_character_is_a_single_han() {
        assert!(is_single_han(&of("引")));
        assert!(is_single_han(&of("引。")), "标点被丢掉，剩下一个汉字");
        assert!(!is_single_han(&of("索引")));
        assert!(!is_single_han(&of("a")));
        assert!(!is_single_han(&of("，")));
        assert!(!is_single_han(&[]));
    }

    #[test]
    fn han_blocks_are_only_the_chinese_characters() {
        assert!(is_han('索'));
        assert!(is_han('\u{3400}'));
        assert!(is_han('\u{20000}'));
        assert!(!is_han('a'));
        assert!(!is_han('あ'));
        assert!(!is_han('。'));
    }
}
