//! 每请求图片总量闸：张数与总字节两条线，只改组装出来的请求副本。
//!
//! Anthropic 每请求最多 100 张图、总请求 32 MB；留余量给正文与工具结果后
//! 取每请求 20 张、20 MB。超出时从最旧的图开始换成文字占位，最新的一段保留。
//! 存储的历史不动：改的只是这一趟请求。

use crate::agent::message::AgentMessage;
use crate::agent::runtime::{Prompt, PromptText};
use crate::model::vocabulary::ContentBlock;

/// 每请求图片张数上限（依据见模块注释）
const MAX_IMAGES_PER_REQUEST: usize = 20;
/// 每请求图片总字节上限（依据见模块注释）
const MAX_IMAGE_BYTES_PER_REQUEST: u64 = 20 * 1024 * 1024;

/// 把超预算的旧图换成文字占位。`image_bytes` 由业务注入（内核不做 IO）：
/// 给一个快照路径，还它的字节数；读不到按 0（provider 物化时自会降级）。
pub fn limit_request_images(
    messages: &mut [AgentMessage],
    image_bytes: &dyn Fn(&str) -> u64,
    prompt: &dyn Prompt,
) {
    let omitted = prompt.text(PromptText::ImageOmittedTooMany);
    let mut kept_images = 0usize;
    let mut kept_bytes = 0u64;
    let mut older_omitted = false;
    let replacement = || ContentBlock::Text {
        text: omitted.clone(),
    };

    for message in messages.iter_mut().rev() {
        for block in message.content_mut().iter_mut().rev() {
            match block {
                ContentBlock::Image { path, .. } => {
                    if !keep_image(
                        path,
                        image_bytes,
                        &mut kept_images,
                        &mut kept_bytes,
                        &mut older_omitted,
                    ) {
                        *block = replacement();
                    }
                }
                ContentBlock::ToolResult { content, .. } => {
                    for sub in content.iter_mut().rev() {
                        let ContentBlock::Image { path, .. } = sub else {
                            continue;
                        };
                        if !keep_image(
                            path,
                            image_bytes,
                            &mut kept_images,
                            &mut kept_bytes,
                            &mut older_omitted,
                        ) {
                            *sub = replacement();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn keep_image(
    path: &str,
    image_bytes: &dyn Fn(&str) -> u64,
    kept_images: &mut usize,
    kept_bytes: &mut u64,
    older_omitted: &mut bool,
) -> bool {
    if *older_omitted {
        return false;
    }
    let bytes = image_bytes(path);
    if *kept_images < MAX_IMAGES_PER_REQUEST
        && kept_bytes.saturating_add(bytes) <= MAX_IMAGE_BYTES_PER_REQUEST
    {
        *kept_images += 1;
        *kept_bytes += bytes;
        true
    } else {
        // 第一张装不下的图之后，更旧的都不再保留：留下的是最新的一段
        *older_omitted = true;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::vocabulary::Role;
    use crate::tests::TestPrompt;

    /// 路径末尾写成 img-<字节数>：不需要真落盘就能测两条预算
    fn bytes_from_test_path(path: &str) -> u64 {
        path.rsplit('/')
            .next()
            .and_then(|name| name.strip_prefix("img-"))
            .and_then(|name| name.split('-').next())
            .and_then(|size| size.parse().ok())
            .unwrap_or(0)
    }

    fn image_message(index: usize, bytes: u64) -> AgentMessage {
        AgentMessage::user_blocks(vec![ContentBlock::Image {
            path: format!("img-{bytes}-{index}"),
            width: Some(1568),
            height: Some(1176),
        }])
    }

    fn placeholders(messages: &[AgentMessage]) -> usize {
        messages
            .iter()
            .flat_map(|message| message.content())
            .filter(|block| {
                matches!(
                    block,
                    ContentBlock::Text { text } if text == "<image-omitted-too-many>"
                )
            })
            .count()
    }

    fn remaining_images(messages: &[AgentMessage]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|message| message.content())
            .filter_map(|block| match block {
                ContentBlock::Image { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn more_than_twenty_images_keep_newest_twenty_and_replace_oldest() {
        let mut messages: Vec<AgentMessage> =
            (0..25).map(|index| image_message(index, 1_000)).collect();
        limit_request_images(&mut messages, &bytes_from_test_path, &TestPrompt);

        assert_eq!(placeholders(&messages), 5, "25 张超 20 张的部分换成占位");
        assert_eq!(remaining_images(&messages).len(), 20);
        assert_eq!(
            messages[0].content()[0],
            ContentBlock::Text {
                text: "<image-omitted-too-many>".into()
            },
            "最旧的先丢"
        );
        assert!(
            matches!(&messages[24].content()[0], ContentBlock::Image { .. }),
            "最新的保留"
        );
    }

    #[test]
    fn total_image_bytes_are_capped_at_twenty_megabytes() {
        // 10 张各 3 MB：只装得下最新 6 张（18 MB），第 7 张会到 21 MB
        let three_mb = 3 * 1024 * 1024;
        let mut messages: Vec<AgentMessage> = (0..10)
            .map(|index| image_message(index, three_mb))
            .collect();
        limit_request_images(&mut messages, &bytes_from_test_path, &TestPrompt);

        assert_eq!(remaining_images(&messages).len(), 6);
        assert_eq!(placeholders(&messages), 4);
        assert!(
            matches!(&messages[9].content()[0], ContentBlock::Image { .. }),
            "最新一张保留"
        );
        assert!(
            matches!(&messages[4].content()[0], ContentBlock::Image { .. }),
            "第 5 张（0-based 4）是能装下的最旧一张"
        );
        assert!(
            matches!(&messages[3].content()[0], ContentBlock::Text { .. }),
            "第 4 张会超 20 MB，换成占位"
        );
    }

    /// 工具结果里的图片子块同样计数、同样替换成文字子块
    #[test]
    fn tool_result_image_subblocks_count_toward_the_budget() {
        let message = AgentMessage::tool_results(
            (0..3)
                .map(|index| ContentBlock::ToolResult {
                    tool_use_id: format!("t{index}"),
                    content: vec![
                        ContentBlock::Text {
                            text: format!("result {index}"),
                        },
                        ContentBlock::Image {
                            path: format!("img-1000-{index}"),
                            width: Some(800),
                            height: Some(600),
                        },
                    ],
                    is_error: false,
                    artifact: None,
                    task_id: None,
                    tags: Vec::new(),
                })
                .collect(),
        );
        let original = message.clone();
        let mut messages = vec![message];
        limit_request_images(&mut messages, &bytes_from_test_path, &TestPrompt);
        let ContentBlock::ToolResult { content, .. } = &messages[0].content_mut()[0] else {
            panic!("应仍是 ToolResult");
        };
        assert!(
            matches!(&content[1], ContentBlock::Image { .. }),
            "三条结果未超上限时图片保留"
        );
        assert_eq!(original.role(), Role::User);
    }
}
