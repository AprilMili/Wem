//! read_file 的图片通道：头部探测 + 50 MB 闸 + 会话快照。
//!
//! 读图不再把原文件路径交给投影，而是按当前步模型能否收图分流：不能收图的
//! 只回文字摘要（不产 Image 块）；能收图的把原字节快照进
//! `sessions/<scope_id>/images/<blake3>.<ext>` 再交带尺寸的 Image 块。快照把
//! 历史钉在内容上：原文件后来被改，历史里的图仍是当时那份。图片不贴
//! file.seen——那是可编辑文本的编辑守卫依据，图片不是文本编辑对象。

use std::path::Path;

use wem_agent_core::model::vocabulary::ContentBlock;

use crate::agent::tools::ToolContext;

use super::lines::FileSection;

/// 图片读取上限：超过直接拒绝，避免手滑读进巨型文件
const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;

/// 读图片文件：大小闸门 + 在当前模型能否收图之间分流。
pub(super) async fn read_image(ctx: &ToolContext, path: &Path) -> Result<FileSection, String> {
    let failed = |error: std::io::Error| format!("Failed to read {}: {}", path.display(), error);
    let meta = tokio::fs::metadata(path).await.map_err(failed)?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "{} is {:.1} MB, too large for an image input (50 MB limit)",
            path.display(),
            meta.len() as f64 / (1024.0 * 1024.0)
        ));
    }

    let info = wem_provider::image_probe::probe_image(path)
        .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?;
    let size = human_size(meta.len());
    let animation = if info.animated {
        ", animated: first frame only"
    } else {
        ""
    };

    if !ctx.env.has_vision {
        return Ok(FileSection {
            text: format!(
                "(image omitted: this model has no vision support; {}×{}, {}, {}{animation})\n",
                info.width,
                info.height,
                info.format.name(),
                size,
            ),
            images: Vec::new(),
            seen: None,
        });
    }

    let bytes = tokio::fs::read(path).await.map_err(failed)?;
    let snapshot = ctx
        .artifacts
        .put_image(&bytes, info.format.extension())
        .await
        .map_err(|error| format!("Failed to snapshot {}: {}", path.display(), error))?;
    Ok(FileSection {
        text: format!(
            "(image {}×{}, {}{animation})\n",
            info.width, info.height, size
        ),
        images: vec![ContentBlock::Image {
            path: snapshot.to_string_lossy().into_owned(),
            width: Some(info.width),
            height: Some(info.height),
        }],
        // 图片不是可编辑文本：不贴 file.seen，守卫不会读它
        seen: None,
    })
}

fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * KB;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{:.1} KB", bytes as f64 / KB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tools::Tool;
    use crate::agent::tools::builtin::read_file::FileRead;
    use crate::tests;
    use std::path::PathBuf;

    fn write_png(path: &Path, width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(pixel));
        image.save(path).expect("测试 PNG 应能落盘");
        std::fs::read(path).expect("测试 PNG 应能读回")
    }

    fn snapshot_files(sessions_root: &Path, scope_id: &str) -> Vec<PathBuf> {
        let dir = sessions_root.join(scope_id).join("images");
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect()
    }

    /// 非 vision 模型：只回文字摘要，不产 Image 块、不写快照、不贴 file.seen
    #[tokio::test]
    async fn non_vision_model_gets_text_summary_without_image_or_seen() {
        let work = tempfile::tempdir().expect("系统临时目录不可用");
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let path = work.path().join("shot.png");
        write_png(&path, 8, 6, [10, 20, 30, 255]);
        let mut ctx = tests::test_ctx(work.path(), sessions_root.path());
        ctx.env.has_vision = false;

        let result = FileRead
            .execute(serde_json::json!({"files": [{"path": "shot.png"}]}), &ctx)
            .await;

        assert!(!result.is_error(), "{}", result.content);
        assert!(result.images.is_empty(), "不收图的模型不产 Image 块");
        assert!(result.tags.is_empty(), "图片不贴 file.seen");
        assert!(
            result
                .content
                .contains("(image omitted: this model has no vision support; 8×6, png,"),
            "{}",
            result.content
        );
        assert!(
            snapshot_files(sessions_root.path(), &ctx.ident.scope_id).is_empty(),
            "不收图时连快照都不写"
        );
    }

    /// vision 模型：快照进会话目录、带尺寸的 Image 块、同图去重、不贴 file.seen
    #[tokio::test]
    async fn vision_model_snapshots_image_with_dimensions_and_dedupes() {
        let work = tempfile::tempdir().expect("系统临时目录不可用");
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let first = work.path().join("a.png");
        let bytes = write_png(&first, 8, 6, [1, 2, 3, 255]);
        let second = work.path().join("b.png");
        std::fs::write(&second, &bytes).unwrap();
        let ctx = tests::test_ctx(work.path(), sessions_root.path());

        let result = FileRead
            .execute(
                serde_json::json!({"files": [{"path": "a.png"}, {"path": "b.png"}]}),
                &ctx,
            )
            .await;

        assert!(!result.is_error(), "{}", result.content);
        assert!(result.tags.is_empty(), "图片不贴 file.seen");
        assert!(result.content.contains("(image 8×6,"), "{}", result.content);
        assert_eq!(result.images.len(), 2);
        let (first_path, second_path) = match (&result.images[0], &result.images[1]) {
            (
                ContentBlock::Image {
                    path: a,
                    width: Some(8),
                    height: Some(6),
                },
                ContentBlock::Image {
                    path: b,
                    width: Some(8),
                    height: Some(6),
                },
            ) => (a.clone(), b.clone()),
            other => panic!("应带摆正后的尺寸: {other:?}"),
        };
        assert_eq!(first_path, second_path, "同内容快照去重");
        let expected_name = format!("{}.png", blake3::hash(&bytes).to_hex());
        assert!(
            Path::new(&first_path).ends_with(expected_name.as_str()),
            "文件名是内容哈希: {first_path}"
        );
        let images_dir = sessions_root
            .path()
            .join(&ctx.ident.scope_id)
            .join("images");
        assert!(Path::new(&first_path).starts_with(&images_dir));
        assert_eq!(
            snapshot_files(sessions_root.path(), &ctx.ident.scope_id).len(),
            1
        );
        assert_eq!(std::fs::read(&first_path).unwrap(), bytes);
    }

    /// 原文件被改后，历史里那条消息的快照字节不变
    #[tokio::test]
    async fn history_snapshot_survives_source_file_changes() {
        let work = tempfile::tempdir().expect("系统临时目录不可用");
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let original = write_png(&work.path().join("shot.png"), 8, 6, [1, 2, 3, 255]);
        let ctx = tests::test_ctx(work.path(), sessions_root.path());

        let result = FileRead
            .execute(serde_json::json!({"files": [{"path": "shot.png"}]}), &ctx)
            .await;
        let ContentBlock::Image { path: snapshot, .. } = &result.images[0] else {
            panic!("首读应产 Image 块");
        };
        let snapshot = snapshot.clone();

        write_png(&work.path().join("shot.png"), 12, 10, [200, 100, 50, 255]);

        assert_eq!(
            std::fs::read(&snapshot).unwrap(),
            original,
            "原文件被换后历史里的快照仍是当时那份"
        );
        let decoded = image::open(&snapshot).expect("快照仍可解码");
        assert_eq!((decoded.width(), decoded.height()), (8, 6));
    }

    /// 50 MB 闸保留：超过直接拒绝，不去读头部
    #[tokio::test]
    async fn image_over_fifty_megabytes_is_rejected() {
        let work = tempfile::tempdir().expect("系统临时目录不可用");
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let path = work.path().join("huge.png");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(50 * 1024 * 1024 + 1).unwrap();
        let ctx = tests::test_ctx(work.path(), sessions_root.path());

        let result = FileRead
            .execute(serde_json::json!({"files": [{"path": "huge.png"}]}), &ctx)
            .await;

        assert!(result.is_error(), "超 50 MB 应失败: {}", result.content);
        assert!(
            result
                .content
                .contains("too large for an image input (50 MB limit)"),
            "{}",
            result.content
        );
        assert!(result.images.is_empty());
    }
}
