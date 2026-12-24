//! Provider 测试共用设施（仅测试编译）：一张落盘的图片与一个假模型服务。

// ─── 投影用的图片 ──────────────────────────────────────────────

/// 一张 1×1 的 png。投影函数吃真实文件路径，所以测试必须把它落盘。
const ONE_PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

/// 在独占的临时目录里写一张 1×1 png，返回目录与图片路径。
///
/// 调用方必须把目录绑到变量上并活到测试结尾，否则图片会在投影读取之前被删掉。
/// 用独占目录而不是固定文件名：并行跑测试时固定名字会互相覆盖，还留下永不清理的垃圾。
pub(crate) fn write_test_png(name: &str) -> (tempfile::TempDir, String) {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(ONE_PIXEL_PNG)
        // 常量是编译期固定的合法 base64，解码只可能成功
        .expect("ONE_PIXEL_PNG 不是合法 base64");
    let dir = tempfile::tempdir().expect("系统临时目录不可用，投影测试无法落盘");
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("临时目录不可写，投影测试无法落盘");
    let shown = path.to_string_lossy().into_owned();
    (dir, shown)
}

/// 把一份图片字节写进独占临时目录：预处理测试要真实文件路径。
/// 目录必须绑到变量上活到测试结尾。
pub(crate) fn write_test_bytes(name: &str, bytes: &[u8]) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("系统临时目录不可用");
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("临时目录不可写");
    (dir, path.to_string_lossy().into_owned())
}

// ─── 预处理测试用的图片生成 ──────────────────────────────────

use image::codecs::gif::{GifEncoder, Repeat};
use image::{DynamicImage, Frame, ImageFormat, RgbImage, RgbaImage};

pub(crate) fn encode_png(image: &DynamicImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, ImageFormat::Png)
        .expect("测试 PNG 编码应成功");
    out.into_inner()
}

pub(crate) fn encode_jpeg_quality(image: &DynamicImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(image.to_rgb8()))
        .expect("测试 JPEG 编码应成功");
    out
}

pub(crate) fn encode_gif_frames(frames: &[RgbaImage]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut encoder = GifEncoder::new(&mut cursor);
        encoder
            .set_repeat(Repeat::Infinite)
            .expect("GIF 循环设置应成功");
        encoder
            .encode_frames(frames.iter().map(|frame| Frame::new(frame.clone())))
            .expect("测试 GIF 编码应成功");
    }
    cursor.into_inner()
}

/// 给 JPEG 塞一段 APP1 Exif（orientation 是 EXIF 1..=8 的取值）
pub(crate) fn attach_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&orientation.to_le_bytes());
    tiff.extend_from_slice(&0u16.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    let length = (payload.len() + 2) as u16;
    let mut out = Vec::with_capacity(jpeg.len() + payload.len() + 4);
    out.extend_from_slice(&jpeg[..2]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&payload);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn next_noise_byte(state: &mut u64) -> u8 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*state >> 56) as u8
}

/// 确定性随机像素：JPEG/PNG 压不小，用来造超过阈值的真实图片
pub(crate) fn noise_rgb(width: u32, height: u32, seed: u64) -> RgbImage {
    let mut state = seed;
    RgbImage::from_fn(width, height, |_, _| {
        image::Rgb([
            next_noise_byte(&mut state),
            next_noise_byte(&mut state),
            next_noise_byte(&mut state),
        ])
    })
}

pub(crate) fn noise_rgba(width: u32, height: u32, seed: u64) -> RgbaImage {
    let mut state = seed;
    RgbaImage::from_fn(width, height, |_, _| {
        image::Rgba([
            next_noise_byte(&mut state),
            next_noise_byte(&mut state),
            next_noise_byte(&mut state),
            next_noise_byte(&mut state),
        ])
    })
}

// ─── 假模型服务 ────────────────────────────────────────────────

/// 起一个只应答一次的假模型服务：收下一条 HTTP 请求，按事件流回给定的正文，
/// 把请求原文交回来。三个协议适配器靠它断言「真发出去的请求体」。
/// 交回 base_url 与收请求的任务（任务结束时给出请求原文）
pub(crate) async fn capture_request(
    body: &'static str,
) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("测试用的本机端口可绑定");
    let addr = listener.local_addr().expect("已绑定的端口有地址");
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.expect("模型客户端会连上来");
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        while !request_is_complete(&request) {
            let n = sock.read(&mut buf).await.expect("读取请求");
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
        }
        // 事件流解析器按 content-type 认流：按 text/event-stream 回，正文照给
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        sock.write_all(response.as_bytes()).await.expect("写回响应");
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{addr}"), server)
}

/// 请求读全了：头部收尾的空行在，且正文长度达到 Content-Length 声明值
fn request_is_complete(raw: &[u8]) -> bool {
    let Some(split) = raw.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let declared = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if !name.eq_ignore_ascii_case("content-length") {
            return None;
        }
        value.trim().parse::<usize>().ok()
    });
    raw.len() - split - 4 >= declared.unwrap_or(0)
}

/// 请求原文里的 JSON 正文（头部收尾的空行之后那一段）
pub(crate) fn request_body(request: &str) -> serde_json::Value {
    let (_, body) = request
        .split_once("\r\n\r\n")
        .expect("假服务端收到的请求带头部收尾的空行");
    serde_json::from_str(body).expect("请求体是 JSON")
}
