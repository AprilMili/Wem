//! 图片物化 — 三家报文投影共用：读快照、应用 EXIF 方向、缩放重编码、base64、缓存。

use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};

use crate::image_probe::{self, ImageFormat as ProbedFormat};

/// Image 块物化结果：(MIME 类型, base64 数据)。条协议投影各取所需：
/// - Chat：data URL 内嵌 → {"type":"image_url","image_url":{"url":"data:{mime};base64,{data}"}}
/// - Responses：input_image → {"type":"input_image","image_url":"data:{mime};base64,{data}"}
/// - Anthropic：base64 source → {"type":"image","source":{"type":"base64","media_type":{mime},"data":{data}}}
///
/// 内部模型只存路径（见 content 模块头注释「多模态规矩」），物化发生在投影时。
/// mime 是 String 而非 'static：透明图输出 PNG，其余输出 JPEG
#[derive(Debug)]
pub(super) struct ImageData {
    pub mime: String,
    pub base64: Arc<String>,
}

impl ImageData {
    /// data URL 形态（Chat 与 Responses 共用；Anthropic 用 source 条字段，不走这里）
    pub(super) fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.base64)
    }
}

/// Anthropic Messages 单图上限：base64 编码后的 source.data 不得超过 5 MB
pub(super) const ANTHROPIC_IMAGE_BASE64_LIMIT: usize = 5 * 1024 * 1024;
/// OpenAI Chat Completions / Responses 单张图片上限 20 MB（图像输入文档的载荷上限）
pub(super) const OPENAI_IMAGE_BASE64_LIMIT: usize = 20 * 1024 * 1024;

/// 缩放触发阈值：原始文件超过 3.75 MB 才缩到 1568。3.75 MB 原始 ×4/3 膨胀
/// 刚好逼近 Anthropic 5 MB base64 上限
const SCALE_TRIGGER_BYTES: usize = 3_932_160;
/// 长边上限（Anthropic 推荐 1568px：再大视觉收益递减，载荷继续膨胀）
const MAX_IMAGE_DIM: u32 = 1568;
/// JPEG 起始与降档质量
const JPEG_QUALITIES: [u8; 3] = [85, 70, 55];
/// 仍超上限时依次缩到的长边
const DOWNSCALE_EDGES: [u32; 3] = [1024, 768, 512];
/// 物化缓存条数上限：每请求总量闸最多 20 张图，64 条装得下几次请求的热图；
/// 满了整批清空（不维护 LRU 链表：命中窗口本来就短，清空代价只是重编热图）
const CACHE_ENTRIES: usize = 64;

/// 图片物化缓存：(快照路径, 单图 base64 上限) → (mime, base64)。
/// 历史里的图每轮请求全量重发，不缓存则每轮重复磁盘 IO + MB 级编码
/// （daemon 多客户端共享 runtime，是停顿源）。快照按内容寻址、路径不可变，
/// 所以键里没有 mtime；上限进键是因为同一张图在严格上限下会被压得更小
type ImageCacheKey = (String, usize);
type ImageCache = Mutex<std::collections::HashMap<ImageCacheKey, (String, Arc<String>)>>;
static IMAGE_CACHE: OnceLock<ImageCache> = OnceLock::new();

/// 读图片快照并转成可发送的 base64。`base64_limit` 是服务商单图上限（字节）；
/// 超限的图降质量/缩尺寸重试，仍超返回错误文案，调用方降级成文字占位。
pub(super) fn read_image_data(path: &str, base64_limit: usize) -> Result<ImageData, String> {
    let key = (path.to_string(), base64_limit);
    let cache = IMAGE_CACHE.get_or_init(Default::default);
    if let Ok(cached) = cache.lock()
        && let Some((mime, base64)) = cached.get(&key)
    {
        return Ok(ImageData {
            mime: mime.clone(),
            base64: base64.clone(),
        });
    }

    let (mime, base64) = encode_for_limit(path, base64_limit)?;
    if let Ok(mut cached) = cache.lock() {
        if cached.len() >= CACHE_ENTRIES {
            cached.clear();
        }
        cached.insert(key, (mime.clone(), base64.clone()));
    }
    Ok(ImageData { mime, base64 })
}

fn encode_for_limit(path: &str, base64_limit: usize) -> Result<(String, Arc<String>), String> {
    let raw = std::fs::read(path).map_err(|error| error.to_string())?;
    let probed = image_probe::probe_image(Path::new(path)).ok();
    let animated = probed.is_some_and(|info| info.animated);
    let mut image = decode_oriented(&raw, probed.map(|info| info.format))?;
    let has_alpha = image.color().has_alpha();
    let original_long = image.width().max(image.height());
    let base_edge = (raw.len() > SCALE_TRIGGER_BYTES).then_some(MAX_IMAGE_DIM);
    let effective_long = base_edge.map_or(original_long, |edge| original_long.min(edge));

    // 尝试顺序：先保原尺寸降质量（JPEG），再依次缩长边。透明图转不了有损，
    // 直接从长边降档；质量档只对有损格式有意义
    let mut attempts: Vec<(Option<u32>, u8)> = Vec::new();
    if has_alpha {
        attempts.push((base_edge, 0));
        for edge in DOWNSCALE_EDGES {
            if effective_long > edge {
                attempts.push((Some(edge), 0));
            }
        }
    } else {
        for quality in JPEG_QUALITIES {
            attempts.push((base_edge, quality));
        }
        for edge in DOWNSCALE_EDGES {
            if effective_long > edge {
                attempts.push((Some(edge), JPEG_QUALITIES[0]));
            }
        }
    }

    let mut last_len = 0usize;
    for (edge, quality) in attempts {
        let candidate = fit_long_edge(&mut image, edge);
        let bytes = if has_alpha {
            encode_png(&candidate)?
        } else {
            encode_jpeg(&candidate, quality)?
        };
        let encoded_len = base64_len(bytes.len());
        if encoded_len <= base64_limit {
            let base64 = Arc::new(encode_base64(&bytes));
            let mime = if has_alpha { "image/png" } else { "image/jpeg" };
            return Ok((mime.to_string(), base64));
        }
        last_len = encoded_len;
    }

    tracing::warn!(
        path,
        limit = base64_limit,
        encoded_len = last_len,
        animated,
        "图片超过服务商单图上限，降级为文字占位"
    );
    let frame_note = if animated {
        "; animated: first frame only"
    } else {
        ""
    };
    Err(format!(
        "image exceeds {base64_limit} byte base64 limit after re-encoding{frame_note}"
    ))
}

fn decode_oriented(raw: &[u8], format: Option<ProbedFormat>) -> Result<DynamicImage, String> {
    let cursor = Cursor::new(raw);
    let image_format = format.map(|format| match format {
        ProbedFormat::Png => ImageFormat::Png,
        ProbedFormat::Jpeg => ImageFormat::Jpeg,
        ProbedFormat::Gif => ImageFormat::Gif,
        ProbedFormat::WebP => ImageFormat::WebP,
    });
    let reader = match image_format {
        Some(format) => ImageReader::with_format(cursor, format),
        None => ImageReader::new(cursor)
            .with_guessed_format()
            .map_err(|error| format!("image format probe failed: {error}"))?,
    };
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("image decode failed: {error}"))?;
    // 三家端点不替调用方应用 EXIF 方向：竖拍照片先按标记摆正再缩放/编码
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("image decode failed: {error}"))?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// 长边缩到 edge 以内；已经不大于 edge 时不放大
fn fit_long_edge(image: &mut DynamicImage, edge: Option<u32>) -> DynamicImage {
    let Some(edge) = edge else {
        return image.clone();
    };
    let (width, height) = (image.width(), image.height());
    let long = width.max(height);
    if long <= edge {
        return image.clone();
    }
    let scale = f64::from(edge) / f64::from(long);
    let new_width = ((f64::from(width) * scale).round() as u32).max(1);
    let new_height = ((f64::from(height) * scale).round() as u32).max(1);
    image.resize(new_width, new_height, image::imageops::FilterType::Lanczos3)
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    image
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|error| format!("PNG encode failed: {error}"))?;
    Ok(out.into_inner())
}

fn encode_jpeg(image: &DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let rgb = DynamicImage::ImageRgb8(image.to_rgb8());
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode_image(&rgb)
        .map_err(|error| format!("JPEG encode failed: {error}"))?;
    Ok(out)
}

fn base64_len(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

fn encode_base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// 图片物化失败的降级文案（各协议自行包进自己的 text 块形状）
pub(super) fn image_unavailable_text(path: &str, err: &str) -> String {
    format!("[image unavailable: {path} ({err})]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{
        attach_exif_orientation, encode_gif_frames, encode_jpeg_quality, encode_png, noise_rgb,
        noise_rgba, write_test_bytes,
    };
    use base64::Engine as _;
    use image::{DynamicImage, Rgb, RgbImage, Rgba, RgbaImage};

    fn decode_base64(data: &Arc<String>) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(data.as_bytes())
            .expect("物化结果是合法 base64")
    }

    #[test]
    fn read_image_data_missing_file_is_error() {
        // 缺文件返回 Err（调用方降级 text 块），不 panic
        assert!(read_image_data("definitely/missing/img.png", OPENAI_IMAGE_BASE64_LIMIT).is_err());
    }

    #[test]
    fn image_data_url_format() {
        let img = ImageData {
            mime: "image/png".to_string(),
            base64: Arc::new("QUJD".to_string()),
        };
        assert_eq!(img.data_url(), "data:image/png;base64,QUJD");
    }

    /// 竖拍照片：EXIF orientation=6 表示顺时针转 90°；先摆正再缩长边，
    /// 输出应是竖图且左上角的红色块转到右上角
    #[test]
    fn portrait_jpeg_applies_exif_orientation_before_downscale() {
        let mut rgb = noise_rgb(1600, 1200, 7);
        for y in 0..200 {
            for x in 0..200 {
                rgb.put_pixel(x, y, Rgb([255, 0, 0]));
            }
        }
        let jpeg =
            attach_exif_orientation(&encode_jpeg_quality(&DynamicImage::ImageRgb8(rgb), 100), 6);
        assert!(
            jpeg.len() > SCALE_TRIGGER_BYTES,
            "测试图要超过 3.75 MB 才会触发缩放：{}",
            jpeg.len()
        );
        let (_dir, path) = write_test_bytes("portrait.jpg", &jpeg);

        let out = read_image_data(&path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("物化成功");
        assert_eq!(out.mime, "image/jpeg");
        assert!(
            out.base64.len() <= ANTHROPIC_IMAGE_BASE64_LIMIT,
            "输出不超过 Anthropic 5 MB: {}",
            out.base64.len()
        );
        let bytes = decode_base64(&out.base64);
        let decoded = image::load_from_memory(&bytes).expect("输出是合法 JPEG");
        assert_eq!((decoded.width(), decoded.height()), (1176, 1568));

        let top_right = decoded.to_rgb8().get_pixel(decoded.width() - 30, 30).0;
        assert!(
            top_right[0] > 180 && top_right[1] < 90 && top_right[2] < 90,
            "原来的左上红块应转到右上: {top_right:?}"
        );
        let top_left = decoded.to_rgb8().get_pixel(30, 30).0;
        assert!(
            !(top_left[0] > 180 && top_left[1] < 90 && top_left[2] < 90),
            "左上不应是红块: {top_left:?}"
        );
    }

    /// 不透明 JPEG 超 3.75 MB 触发缩放，输出仍是 JPEG 且 base64 ≤ 5 MB
    #[test]
    fn opaque_jpeg_over_trigger_stays_jpeg_within_anthropic_limit() {
        let jpeg = encode_jpeg_quality(&DynamicImage::ImageRgb8(noise_rgb(1600, 1200, 11)), 100);
        assert!(jpeg.len() > SCALE_TRIGGER_BYTES, "{}", jpeg.len());
        let (_dir, path) = write_test_bytes("opaque.jpg", &jpeg);

        let out = read_image_data(&path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("物化成功");
        assert_eq!(out.mime, "image/jpeg");
        assert!(out.base64.len() <= ANTHROPIC_IMAGE_BASE64_LIMIT);
        let decoded = image::load_from_memory(&decode_base64(&out.base64)).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1568, 1176));
    }

    /// 带 alpha 的 PNG 保持 PNG 与透明像素；不透明 PNG 转 JPEG
    #[test]
    fn alpha_png_stays_png_and_opaque_png_becomes_jpeg() {
        let mut rgba = RgbaImage::from_pixel(32, 32, Rgba([10, 20, 30, 255]));
        rgba.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
        let (_dir, alpha_path) =
            write_test_bytes("alpha.png", &encode_png(&DynamicImage::ImageRgba8(rgba)));
        let alpha = read_image_data(&alpha_path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("物化成功");
        assert_eq!(alpha.mime, "image/png");
        let decoded = image::load_from_memory(&decode_base64(&alpha.base64)).unwrap();
        let decoded = decoded.to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0[3], 0, "透明像素保留");
        assert_eq!(decoded.get_pixel(1, 1).0[3], 255);

        let opaque = RgbImage::from_pixel(32, 32, Rgb([10, 20, 30]));
        let (_dir, opaque_path) =
            write_test_bytes("opaque.png", &encode_png(&DynamicImage::ImageRgb8(opaque)));
        let out = read_image_data(&opaque_path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("物化成功");
        assert_eq!(out.mime, "image/jpeg");
        let decoded = image::load_from_memory(&decode_base64(&out.base64)).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (32, 32));
    }

    /// GIF 动图只发送第一帧
    #[test]
    fn animated_gif_sends_first_frame_only() {
        let red = RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 255, 255]));
        let gif = encode_gif_frames(&[red, blue]);
        let (_dir, path) = write_test_bytes("anim.gif", &gif);

        let out = read_image_data(&path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("物化成功");
        let decoded = image::load_from_memory(&decode_base64(&out.base64)).unwrap();
        let pixel = decoded.to_rgba8().get_pixel(4, 4).0;
        assert!(
            pixel[0] > 200 && pixel[1] < 50 && pixel[2] < 50,
            "应是第一帧红色: {pixel:?}"
        );
    }

    /// 不透明图超过 5 MB：PNG 逐级缩长边直到装进上限
    #[test]
    fn oversized_alpha_png_downgrades_until_it_fits() {
        let png = encode_png(&DynamicImage::ImageRgba8(noise_rgba(1568, 1176, 19)));
        assert!(png.len() > SCALE_TRIGGER_BYTES, "{}", png.len());
        let (_dir, path) = write_test_bytes("huge.png", &png);

        let out = read_image_data(&path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("降档后应装得下");
        assert_eq!(out.mime, "image/png");
        assert!(
            out.base64.len() <= ANTHROPIC_IMAGE_BASE64_LIMIT,
            "降档后仍要守上限: {}",
            out.base64.len()
        );
        let decoded = image::load_from_memory(&decode_base64(&out.base64)).unwrap();
        assert_eq!(
            (decoded.width(), decoded.height()),
            (1024, 768),
            "原图超限后应降到 1024 档"
        );
    }

    /// 降到最小档仍超上限：返回错误，调用方得到带原因的占位；动图补一句首帧
    #[test]
    fn still_over_limit_falls_back_to_placeholder_with_frame_note() {
        let red = RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 255, 255]));
        let (_dir, path) = write_test_bytes("anim.gif", &encode_gif_frames(&[red, blue]));

        let error = read_image_data(&path, 1).expect_err("1 字节上限装不下任何图");
        assert!(error.contains("base64 limit"), "{error}");
        assert!(error.contains("first frame only"), "{error}");
        let text = image_unavailable_text(&path, &error);
        assert!(text.contains("[image unavailable:"), "{text}");
        assert!(text.contains("first frame only"), "{text}");
    }

    /// 快照路径不可变：缓存键就是路径，同一路径第二次直接复用缓存
    #[test]
    fn cache_reuses_result_for_the_same_path() {
        let png = encode_png(&DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            4,
            4,
            Rgba([1, 2, 3, 255]),
        )));
        let (_dir, path) = write_test_bytes("cache.png", &png);
        let first = read_image_data(&path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("首次物化");
        let second = read_image_data(&path, ANTHROPIC_IMAGE_BASE64_LIMIT).expect("二次物化");
        assert!(Arc::ptr_eq(&first.base64, &second.base64), "命中缓存");
    }
}
