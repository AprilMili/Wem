//! token 粗估。上下文计量和工具面裁剪都按这一份算法算：两份实现一旦漂移，
//! 裁剪算得下、组装却超预算

use crate::model::ToolDef;

/// 单个工具的声明估算：工具名、说明和 JSON schema 都会进入请求，按完整声明
/// 编码后估
pub fn estimate_tool(tool: &ToolDef) -> u32 {
    estimate_tool_parts(&tool.name, &tool.description, &tool.input_schema)
}

/// 同 estimate_tool，三个字段按引用给：手里只有 ToolSpec 的地方（每步的工具面
/// 裁剪）不必先克隆出一份 ToolDef 再估——schema 的克隆与那次序列化，每步每个
/// 工具都要来一遍。编码出来的字节与整份 ToolDef 那份相同，两处估的才是同一个数
pub fn estimate_tool_parts(name: &str, description: &str, input_schema: &serde_json::Value) -> u32 {
    /// 与 ToolDef 同形（同字段名、同顺序）的借用视图：只在序列化那一刻活
    #[derive(serde::Serialize)]
    struct Declaration<'a> {
        name: &'a str,
        description: &'a str,
        input_schema: &'a serde_json::Value,
    }
    // 序列化失败会让这个工具的占用估成 0（低估 → 裁剪算得下、组装却超预算），
    // 而声明全是字符串/对象/数组，不可能失败：真失败也要当场炸出来
    let encoded = serde_json::to_string(&Declaration {
        name,
        description,
        input_schema,
    })
    .expect("工具声明必然可序列化");
    estimate_text_tokens(&encoded)
}

pub fn estimate_tools(tools: &[ToolDef]) -> u32 {
    tools.iter().map(estimate_tool).sum()
}

const ASCII_CHARS_PER_TOKEN: f32 = 4.0;

/// 粗估文本 token：ASCII 约 4 字节/token，非 ASCII（CJK 等）约 1 字/token。
///
/// 单遍同时统计两类字符——这函数每个 step 对整份上下文的所有文本调用一次。
///
/// 非 ASCII 取「1 字 1 token」是偏保守的一侧：中文分词器实测约 0.7–1
/// token/字，而两侧出错的代价不对等——低估会让上下文悄悄超出预算被服务端
/// 拒（400），高估只是提前压缩。不按字节数除以 1.5 估：一个汉字 3 字节会
/// 估成 2 token，中文为主的会话里把上下文夸大 2 倍以上
pub fn estimate_text_tokens(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii_bytes = 0u32;
    let mut wide_chars = 0u32;
    for c in text.chars() {
        if c.is_ascii() {
            ascii_bytes += 1;
        } else {
            wide_chars += 1;
        }
    }
    (ascii_bytes as f32 / ASCII_CHARS_PER_TOKEN + wide_chars as f32) as u32
}

/// estimate_text_tokens 的反向换算：这么多 token 按 ASCII 正文折成多少字符。
/// 按窗口比例定的字符阈值都走这一侧——工具结果以代码、日志为主；同一阈值遇到
/// 纯中文正文时 token 占用到 4 倍（窗口的 5% 在中文里是 20%），仍在单轮之内
pub(crate) fn tokens_to_chars(tokens: u32) -> usize {
    (tokens as f32 * ASCII_CHARS_PER_TOKEN) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 按引用的三字段估算与整份 ToolDef 估出来是同一个数：工具面裁剪（只有
    /// ToolSpec）与上下文计量（手里就是 ToolDef）共用一把尺子，两处各算各的
    /// 就会出现一处算得下、一处超预算
    #[test]
    fn parts_estimate_matches_the_full_declaration() {
        let tool = ToolDef {
            name: "read_file".into(),
            description: "读一个文件".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
            }),
        };
        assert_eq!(
            estimate_tool(&tool),
            estimate_tool_parts(&tool.name, &tool.description, &tool.input_schema)
        );
        assert!(estimate_tool(&tool) > 0, "非空声明不能估成 0");
    }
}
