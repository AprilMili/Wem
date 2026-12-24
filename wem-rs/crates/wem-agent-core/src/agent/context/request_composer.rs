//! 纯组装器 — 把本 Step 的候选消息变成冻结的 ModelContext。
//!
//! 这里不做 IO、不调用模型、不改 ContextManager 状态。异步环境采集、文件夹
//! 说明书加载和压缩兜底留在业务的装配管线（wem-agent 的 agent::context::assembly）；
//! 本模块只负责重复结果折叠、出口验证和组装产物构造，便于用同样输入做确定性测试。
//! 两句文案经文案出口取：折掉重复结果后顶上的那一行、配对修复后补的占位——措辞归
//! 业务，内核不留产品文案。

use crate::agent::context::image_budget::limit_request_images;
use crate::agent::context::repeat_results::collapse_repeat_results;
use crate::agent::message::AgentMessage;
use crate::agent::runtime::{ContextEntry, ModelContext, Prompt};
use crate::agent::tools::{AgentToolSet, sanitize_model_messages};

pub struct CompositionInput {
    pub messages: Vec<AgentMessage>,
    pub system: String,
    pub runtime: String,
    /// 现场变化（工作目录、时间这类）：每条一组条目注入尾部，不进前缀
    pub runtime_updates: Vec<String>,
    pub tool_set: AgentToolSet,
    pub context_budget_tokens: u32,
    /// 图片路径 → 文件字节数（每请求图片总量闸用，业务注入）
    pub image_bytes: fn(&str) -> u64,
}

/// 只产出条目，不算占用：占多少由计量那一处按这份条目重算（ContextUsage），
/// 产物不携带第二个数字
pub fn compose(input: CompositionInput, prompt: &dyn Prompt) -> ModelContext {
    let mut messages = input.messages;
    // 重复只读结果的折叠先于截断：比对的是两份结果的完整内容（截断后的前缀
    // 相同不代表内容相同），且折掉长结果后剩下的那条能拿满本消息的预算
    collapse_repeat_results(&mut messages, prompt, &input.tool_set);

    sanitize_model_messages(&mut messages, input.context_budget_tokens, prompt);
    limit_request_images(&mut messages, &input.image_bytes, prompt);

    let mut entries: Vec<ContextEntry> = Vec::new();
    if !input.runtime.is_empty() {
        entries.push(ContextEntry::Runtime {
            initial: true,
            content: input.runtime,
        });
    }
    entries.extend(messages.into_iter().map(ContextEntry::Message));
    entries.extend(
        input
            .runtime_updates
            .into_iter()
            .map(|content| ContextEntry::Runtime {
                initial: false,
                content,
            }),
    );
    ModelContext {
        system: input.system,
        tool_set: input.tool_set,
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::runtime::ContextProjector;
    use crate::agent::tools::ToolRegistry;
    use crate::model::vocabulary::Role;

    /// 带一个可选来源（mcp:demo）的工具面：可选来源走的是另一条解析分支
    /// （先按预算取舍再并入），顺序不稳最容易在那里出现
    fn tool_set_with_optional_source(registry: &ToolRegistry) -> AgentToolSet {
        crate::tests::install_optional_source(registry, "demo", "mcp__demo__probe");
        AgentToolSet::resolve(registry, Some(&registry.all_names()), &[], "", "", 0)
    }

    /// 用测试文案组装：两句措辞都取内核测试替身的 token
    fn compose_under_test(input: CompositionInput) -> ModelContext {
        compose(input, &crate::tests::TestPrompt)
    }

    // ─── 前缀缓存的三条不变量 ─────────────────────────────────────
    // 服务端的 prompt cache 只认「与上一次请求逐字节相同的前缀」。
    // 三条不变量各守一处：静态头排在最前（且不被运行时内容插队）、工具声明字节稳定、历史只追加。
    // 任一条破了，缓存就从破口之后全部重算。
    // 长会话里那等于每次请求都付整份历史的价格。

    /// ① 静态在前的骨架：System、ToolSet 固定占头部两位，运行时基线紧随其
    /// 后（它是唯一允许进前缀的运行时内容，且挂在 system 字段尾部——变了只
    /// 废掉自己的尾巴），历史按顺序追加，动态更新只在最末
    #[test]
    fn static_headers_come_first_and_dynamic_updates_stay_in_the_tail() {
        let registry = ToolRegistry::new();
        let context = compose_under_test(CompositionInput {
            messages: vec![AgentMessage::user("q"), AgentMessage::assistant("a")],
            system: "STATIC".into(),
            runtime: "<environment>base</environment>".into(),
            runtime_updates: vec!["<environment-update>drift</environment-update>".into()],
            tool_set: tool_set_with_optional_source(&registry),
            context_budget_tokens: 100_000,
            image_bytes: |_| 0,
        });

        let order: Vec<&str> = context
            .entries
            .iter()
            .map(|entry| match entry {
                ContextEntry::Runtime { initial: true, .. } => "baseline",
                ContextEntry::Runtime { initial: false, .. } => "runtime-update",
                ContextEntry::Message(_) => "message",
            })
            .collect();
        assert_eq!(
            order,
            vec!["baseline", "message", "message", "runtime-update"],
            "基线 → 历史 → 动态更新，这个顺序不能变"
        );
        // 静态头（system 与工具声明）是字段：恒在、不参与条目次序
        assert_eq!(context.system, "STATIC");
        assert!(!context.tool_set.defs().is_empty());

        // 基线拼在 system 字段尾部：它变化只废掉 system 的尾巴，不动正文
        let projected = ContextProjector.project(&context);
        assert_eq!(
            projected.system,
            "STATIC\n\n<environment>base</environment>"
        );
        // 动态更新是尾部的一条 user 消息，前缀里不能出现本轮才产生的内容
        let messages = projected.messages;
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[1].role, Role::Assistant);
        assert_eq!(messages[2].role, Role::User);
        assert!(
            matches!(
                messages[2].content.as_slice(),
                [crate::model::vocabulary::ContentBlock::Text { text }]
                    if text == "<environment-update>drift</environment-update>"
            ),
            "动态更新原样投影为尾部一条 user 消息"
        );
        assert!(!projected.system.contains("drift"));
    }

    /// ② 工具声明字节稳定：同一 config 下两次解析（含两个独立注册表实例，
    /// 各自的 map 种子不同）序列化必须逐字节相同。map 迭代序或 JSON 键序
    /// 一旦不稳，每次请求的前缀都不同，缓存永远命不中
    #[test]
    fn tool_declarations_are_byte_stable_across_resolves() {
        let encode =
            |set: &AgentToolSet| serde_json::to_string(set.defs()).expect("工具声明必须可序列化");
        let first_registry = ToolRegistry::new();
        let second_registry = ToolRegistry::new();
        let first = tool_set_with_optional_source(&first_registry);
        let again = tool_set_with_optional_source(&first_registry);
        let other = tool_set_with_optional_source(&second_registry);

        let bytes = encode(&first);
        assert!(!bytes.is_empty(), "工具面不能是空的（测试前提）");
        assert_eq!(bytes, encode(&again), "同一注册表两次解析必须逐字节相同");
        assert_eq!(
            bytes,
            encode(&other),
            "两个注册表实例的解析结果必须逐字节相同"
        );

        // 顺序按名排序（与 BTreeMap 解析出的序一致），指南与声明同序：
        // system 里的工具段和请求里的 tools 数组必须成对地稳定
        let names: Vec<&str> = first.defs().iter().map(|def| def.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(
            names, sorted,
            "工具声明顺序必须按名排序，不受 map 迭代序影响"
        );
        let guides: Vec<&str> = first.prompts().iter().map(|(name, _)| *name).collect();
        assert_eq!(guides, names, "system 里的工具指南与声明面同序");
    }

    /// ③ 历史只追加：下一轮的 messages 必须以上一轮的完整列表为前缀（system
    /// 与工具声明同样逐字节不变）。
    /// 否则缓存断在中间，断点之后全部重算
    #[test]
    fn history_is_append_only_so_the_prefix_never_moves() {
        let registry = ToolRegistry::new();
        let set = tool_set_with_optional_source(&registry);
        let turn = |messages: Vec<AgentMessage>| {
            compose_under_test(CompositionInput {
                messages,
                system: "STATIC".into(),
                runtime: "<environment>base</environment>".into(),
                runtime_updates: Vec::new(),
                tool_set: set.clone(),
                context_budget_tokens: 100_000,
                image_bytes: |_| 0,
            })
        };

        let first = turn(vec![
            AgentMessage::user("q1"),
            AgentMessage::assistant("a1"),
        ]);
        let second = turn(vec![
            AgentMessage::user("q1"),
            AgentMessage::assistant("a1"),
            AgentMessage::user("q2"),
            AgentMessage::assistant("a2"),
        ]);

        assert_eq!(
            ContextProjector.project(&first).system,
            ContextProjector.project(&second).system,
            "system 字段每轮都必须逐字节相同"
        );
        let defs = |context: &ModelContext| {
            serde_json::to_string(context.tool_set.defs()).expect("工具声明必须可序列化")
        };
        assert_eq!(defs(&first), defs(&second), "工具声明每轮都必须逐字节相同");

        let encoded_first = serde_json::to_string(&ContextProjector.project(&first).messages)
            .expect("投影消息必须可序列化");
        let prefix: Vec<_> = ContextProjector
            .project(&second)
            .messages
            .into_iter()
            .take(2)
            .collect();
        assert_eq!(
            encoded_first,
            serde_json::to_string(&prefix).expect("投影消息必须可序列化"),
            "上一轮的消息必须原样留在下一轮的前缀里"
        );
        assert_eq!(ContextProjector.project(&second).messages.len(), 4);
    }

    #[test]
    fn compose_folders_sources_into_one_context() {
        let registry = ToolRegistry::new();
        let tool_set =
            AgentToolSet::resolve(&registry, Some(&registry.all_names()), &[], "", "", 0);
        let text = "1234567890".to_string();
        let assistant = AgentMessage::assistant(text.clone());
        let context = compose_under_test(CompositionInput {
            messages: vec![AgentMessage::user(text.clone()), assistant],
            system: text.clone(),
            runtime: String::new(),
            runtime_updates: Vec::new(),
            tool_set,
            context_budget_tokens: 100_000,
            image_bytes: |_| 0,
        });

        let messages = ContextProjector.project(&context).messages;
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[1].role, Role::Assistant);
    }

    #[test]
    fn artifact_reference_survives_context_constraint() {
        let registry = ToolRegistry::new();
        let tool_set =
            AgentToolSet::resolve(&registry, Some(&registry.all_names()), &[], "", "", 0);
        let call =
            AgentMessage::assistant_blocks(vec![crate::model::vocabulary::ContentBlock::ToolUse {
                id: "call-1".into(),
                name: "shell_exec".into(),
                input: serde_json::json!({}),
            }]);
        let result =
            AgentMessage::tool_results(vec![crate::model::vocabulary::ContentBlock::ToolResult {
                tool_use_id: "call-1".into(),
                content: vec![crate::model::vocabulary::ContentBlock::Text {
                    text: "x".repeat(20_000),
                }],
                is_error: false,
                artifact: Some(crate::model::vocabulary::ToolArtifactRef {
                    path: "C:/tools/result.txt".into(),
                    original_bytes: 50_000,
                }),
                task_id: None,
                tags: Vec::new(),
            }]);
        let context = compose_under_test(CompositionInput {
            messages: vec![call, result],
            system: String::new(),
            runtime: String::new(),
            runtime_updates: Vec::new(),
            tool_set,
            context_budget_tokens: 100_000,
            image_bytes: |_| 0,
        });

        let projected = ContextProjector.project(&context).messages;
        let block = projected
            .iter()
            .flat_map(|message| &message.content)
            .find(|block| {
                matches!(
                    block,
                    crate::model::vocabulary::ContentBlock::ToolResult { .. }
                )
            })
            .expect("expected tool result");
        let crate::model::vocabulary::ContentBlock::ToolResult { content, .. } = block else {
            panic!("expected tool result");
        };
        let crate::model::vocabulary::ContentBlock::Text { text } = &content[0] else {
            panic!("expected artifact reference");
        };
        assert!(text.contains("C:/tools/result.txt"));
        assert!(text.contains("50000 bytes"));
    }

    /// 每请求 20 张图的闸只在组装副本上换掉最旧的 5 张，传入的历史列表原样不变
    #[test]
    fn compose_replaces_old_images_over_budget_without_touching_history() {
        let registry = ToolRegistry::new();
        let tool_set =
            AgentToolSet::resolve(&registry, Some(&registry.all_names()), &[], "", "", 0);
        let history: Vec<AgentMessage> = (0..25)
            .map(|index| {
                AgentMessage::user_blocks(vec![crate::model::vocabulary::ContentBlock::Image {
                    path: format!("shot-{index}.png"),
                    width: Some(10),
                    height: Some(10),
                }])
            })
            .collect();
        let context = compose_under_test(CompositionInput {
            messages: history.clone(),
            system: String::new(),
            runtime: String::new(),
            runtime_updates: Vec::new(),
            tool_set,
            context_budget_tokens: 100_000,
            image_bytes: |_| 1024,
        });

        assert_eq!(
            history
                .iter()
                .filter(|message| matches!(
                    message.content()[0],
                    crate::model::vocabulary::ContentBlock::Image { .. }
                ))
                .count(),
            25,
            "存储的历史不被总量闸改写"
        );
        let messages: Vec<&AgentMessage> = context
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ContextEntry::Message(message) => Some(message),
                ContextEntry::Runtime { .. } => None,
            })
            .collect();
        assert_eq!(messages.len(), 25);
        assert_eq!(
            messages[0].content()[0],
            crate::model::vocabulary::ContentBlock::Text {
                text: "<image-omitted-too-many>".into()
            }
        );
        assert!(matches!(
            messages[4].content()[0],
            crate::model::vocabulary::ContentBlock::Text { .. }
        ));
        assert!(matches!(
            messages[5].content()[0],
            crate::model::vocabulary::ContentBlock::Image { .. }
        ));
        assert!(matches!(
            messages[24].content()[0],
            crate::model::vocabulary::ContentBlock::Image { .. }
        ));
    }
}
