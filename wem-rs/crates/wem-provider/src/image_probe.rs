//! 图片文件头探测：只读头部拿格式、显示尺寸与是否动图，不解像素。
//!
//! `read_file` 用它决定给模型什么摘要与尺寸，`wem-provider` 预处理前用它判断
//! 动图。JPEG 只扫段头（SOF 尺寸、APP1 方向），PNG 只扫块头（IHDR、acTL），
//! GIF 跳过块数据数图像描述符，WebP 只看 RIFF 块头。四家之外（SVG/BMP 等）
//! 直接拒绝：三家协议不都接受。

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use image::metadata::Orientation;

/// 协议通吃的四种图片格式（与 `ContentBlock::image_media_type` 的扩展名表一致）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    WebP,
}

impl ImageFormat {
    /// 摘要与错误文案里的格式名
    pub fn name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
            Self::WebP => "webp",
        }
    }

    /// 快照文件名用的扩展名（jpeg → jpg）
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::WebP => "webp",
        }
    }
}

/// 读头部得到的事实：宽高已经按 EXIF 方向摆正
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub format: ImageFormat,
    pub animated: bool,
}

/// 探测一张图片。文件读不到、格式不在四种之内或头部不完整都返回错误文案。
pub fn probe_image(path: &Path) -> Result<ImageInfo, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(file);
    let mut head = [0u8; 16];
    let read = read_up_to(&mut reader, &mut head)?;
    let format = detect_format(&head[..read])
        .ok_or_else(|| "unrecognized image format (only png/jpeg/gif/webp)".to_string())?;
    match format {
        ImageFormat::Png => probe_png(&mut reader, format),
        ImageFormat::Jpeg => probe_jpeg(&mut reader, format),
        ImageFormat::Gif => probe_gif(&mut reader, format),
        ImageFormat::WebP => probe_webp(&mut reader, format),
    }
}

fn read_up_to(reader: &mut impl Read, buf: &mut [u8]) -> Result<usize, String> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = reader
            .read(&mut buf[filled..])
            .map_err(|error| error.to_string())?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

fn detect_format(head: &[u8]) -> Option<ImageFormat> {
    if head.len() >= 8 && head[..8] == *b"\x89PNG\r\n\x1a\n" {
        return Some(ImageFormat::Png);
    }
    if head.len() >= 2 && head[..2] == [0xFF, 0xD8] {
        return Some(ImageFormat::Jpeg);
    }
    if head.len() >= 6 && (&head[..6] == b"GIF87a" || &head[..6] == b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Some(ImageFormat::WebP);
    }
    None
}

fn seek_to(reader: &mut impl Seek, position: u64) -> Result<(), String> {
    reader
        .seek(SeekFrom::Start(position))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn skip(reader: &mut (impl Read + Seek), bytes: u64) -> Result<(), String> {
    reader
        .seek(SeekFrom::Current(bytes as i64))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn read_exact(reader: &mut impl Read, buf: &mut [u8]) -> Result<(), String> {
    reader.read_exact(buf).map_err(|error| error.to_string())
}

// ─── PNG ───────────────────────────────────────────────────────

fn probe_png(reader: &mut (impl Read + Seek), format: ImageFormat) -> Result<ImageInfo, String> {
    seek_to(reader, 8)?;
    let mut header = [0u8; 8];
    read_exact(reader, &mut header)?;
    let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    if &header[4..8] != b"IHDR" || len != 13 {
        return Err("PNG does not start with IHDR".to_string());
    }
    let mut ihdr = [0u8; 13];
    read_exact(reader, &mut ihdr)?;
    let width = u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]);
    let height = u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]);
    if width == 0 || height == 0 {
        return Err("PNG has zero dimension".to_string());
    }
    skip(reader, 4)?; // IHDR 的 CRC

    let mut animated = false;
    loop {
        let mut chunk = [0u8; 8];
        if reader.read_exact(&mut chunk).is_err() {
            break;
        }
        let len = u64::from(u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        let kind = &chunk[4..8];
        if kind == b"acTL" {
            if len < 4 {
                return Err("PNG acTL chunk is too short".to_string());
            }
            let mut frames = [0u8; 4];
            read_exact(reader, &mut frames)?;
            if u32::from_be_bytes(frames) > 1 {
                animated = true;
            }
            skip(reader, len - 4 + 4)?; // 剩余数据 + CRC
        } else if kind == b"IDAT" || kind == b"IEND" {
            break;
        } else {
            skip(reader, len + 4)?; // 数据 + CRC
        }
    }
    Ok(ImageInfo {
        width,
        height,
        format,
        animated,
    })
}

// ─── JPEG ──────────────────────────────────────────────────────

fn probe_jpeg(reader: &mut (impl Read + Seek), format: ImageFormat) -> Result<ImageInfo, String> {
    seek_to(reader, 2)?; // 跳过 SOI
    let mut dimensions: Option<(u32, u32)> = None;
    let mut orientation = Orientation::NoTransforms;
    loop {
        // 段之间是 0xFF + 标记；标记前允许多个填充 0xFF
        let mut byte = [0u8; 1];
        loop {
            read_exact(reader, &mut byte)?;
            if byte[0] == 0xFF {
                break;
            }
        }
        loop {
            read_exact(reader, &mut byte)?;
            if byte[0] != 0xFF {
                break;
            }
        }
        let marker = byte[0];
        match marker {
            0x00 => return Err("invalid JPEG marker".to_string()),
            0x01 | 0xD0..=0xD7 | 0xD8 => continue,
            0xD9 => break,
            // SOS 之后是熵编码扫描数据，元数据都在它之前
            0xDA => break,
            _ => {}
        }
        let mut length_bytes = [0u8; 2];
        read_exact(reader, &mut length_bytes)?;
        let length = usize::from(u16::from_be_bytes(length_bytes));
        if length < 2 {
            return Err("JPEG segment length is too small".to_string());
        }
        let data_len = length - 2;
        if marker == 0xE1 && data_len >= 6 {
            let mut payload = vec![0u8; data_len];
            read_exact(reader, &mut payload)?;
            if payload.starts_with(b"Exif\0\0")
                && let Some(found) = Orientation::from_exif_chunk(&payload[6..])
            {
                orientation = found;
            }
        } else if is_sof(marker) {
            if data_len < 6 {
                return Err("JPEG SOF segment is too short".to_string());
            }
            let mut sof = [0u8; 5];
            read_exact(reader, &mut sof)?;
            let height = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
            let width = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
            if width == 0 || height == 0 {
                return Err("JPEG has zero dimension".to_string());
            }
            dimensions = Some((width, height));
            skip(reader, (data_len - 5) as u64)?;
        } else {
            skip(reader, data_len as u64)?;
        }
    }
    let (width, height) = dimensions.ok_or_else(|| "JPEG has no SOF segment".to_string())?;
    let (width, height) = if swaps_axes(orientation) {
        (height, width)
    } else {
        (width, height)
    };
    Ok(ImageInfo {
        width,
        height,
        format,
        animated: false,
    })
}

fn is_sof(marker: u8) -> bool {
    matches!(
        marker,
        0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
    )
}

fn swaps_axes(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

// ─── GIF ───────────────────────────────────────────────────────

fn probe_gif(reader: &mut (impl Read + Seek), format: ImageFormat) -> Result<ImageInfo, String> {
    seek_to(reader, 0)?;
    let mut screen = [0u8; 13];
    read_exact(reader, &mut screen)?;
    let width = u32::from(u16::from_le_bytes([screen[6], screen[7]]));
    let height = u32::from(u16::from_le_bytes([screen[8], screen[9]]));
    if width == 0 || height == 0 {
        return Err("GIF has zero dimension".to_string());
    }
    let packed = screen[10];
    if packed & 0x80 != 0 {
        let table = 3u64 * (1u64 << ((packed & 0x07) + 1));
        skip(reader, table)?;
    }
    let mut frames = 0u32;
    loop {
        let mut tag = [0u8; 1];
        read_exact(reader, &mut tag)?;
        match tag[0] {
            // 扩展块：标签字节 + 子块串
            0x21 => {
                let mut label = [0u8; 1];
                read_exact(reader, &mut label)?;
                skip_sub_blocks(reader)?;
            }
            // 图像描述符：数到第二个就是动图
            0x2C => {
                frames += 1;
                if frames > 1 {
                    return Ok(ImageInfo {
                        width,
                        height,
                        format,
                        animated: true,
                    });
                }
                let mut descriptor = [0u8; 9];
                read_exact(reader, &mut descriptor)?;
                let local = descriptor[8];
                if local & 0x80 != 0 {
                    let table = 3u64 * (1u64 << ((local & 0x07) + 1));
                    skip(reader, table)?;
                }
                let mut lzw_code_size = [0u8; 1];
                read_exact(reader, &mut lzw_code_size)?;
                skip_sub_blocks(reader)?;
            }
            0x3B => break,
            0 => continue,
            other => return Err(format!("invalid GIF block 0x{other:02x}")),
        }
    }
    Ok(ImageInfo {
        width,
        height,
        format,
        animated: false,
    })
}

fn skip_sub_blocks(reader: &mut (impl Read + Seek)) -> Result<(), String> {
    loop {
        let mut length = [0u8; 1];
        read_exact(reader, &mut length)?;
        if length[0] == 0 {
            return Ok(());
        }
        skip(reader, u64::from(length[0]))?;
    }
}

// ─── WebP ──────────────────────────────────────────────────────

fn probe_webp(reader: &mut (impl Read + Seek), format: ImageFormat) -> Result<ImageInfo, String> {
    seek_to(reader, 12)?; // RIFF 头之后是 chunk 串
    let mut animated = false;
    loop {
        let mut header = [0u8; 8];
        if reader.read_exact(&mut header).is_err() {
            return Err("WebP has no image chunk".to_string());
        }
        let size = u64::from(u32::from_le_bytes([
            header[4], header[5], header[6], header[7],
        ]));
        let padded = size + (size & 1);
        match &header[..4] {
            b"VP8X" => {
                if size < 10 {
                    return Err("WebP VP8X chunk is too short".to_string());
                }
                let mut data = [0u8; 10];
                read_exact(reader, &mut data)?;
                let width = 1 + u32::from_le_bytes([data[4], data[5], data[6], 0]);
                let height = 1 + u32::from_le_bytes([data[7], data[8], data[9], 0]);
                return Ok(ImageInfo {
                    width,
                    height,
                    format,
                    animated: data[0] & 0x02 != 0,
                });
            }
            b"VP8 " => {
                if size < 10 {
                    return Err("WebP VP8 chunk is too short".to_string());
                }
                let mut data = [0u8; 10];
                read_exact(reader, &mut data)?;
                if data[3..6] != [0x9D, 0x01, 0x2A] {
                    return Err("WebP VP8 start code is missing".to_string());
                }
                let width = u32::from(u16::from_le_bytes([data[6], data[7]]) & 0x3FFF);
                let height = u32::from(u16::from_le_bytes([data[8], data[9]]) & 0x3FFF);
                if width == 0 || height == 0 {
                    return Err("WebP has zero dimension".to_string());
                }
                return Ok(ImageInfo {
                    width,
                    height,
                    format,
                    animated,
                });
            }
            b"VP8L" => {
                if size < 5 {
                    return Err("WebP VP8L chunk is too short".to_string());
                }
                let mut data = [0u8; 5];
                read_exact(reader, &mut data)?;
                if data[0] != 0x2F {
                    return Err("WebP VP8L signature is missing".to_string());
                }
                let bits = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
                let width = (bits & 0x3FFF) + 1;
                let height = ((bits >> 14) & 0x3FFF) + 1;
                return Ok(ImageInfo {
                    width,
                    height,
                    format,
                    animated,
                });
            }
            b"ANIM" => {
                animated = true;
                skip(reader, padded)?;
            }
            _ => skip(reader, padded)?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{
        attach_exif_orientation, encode_gif_frames, encode_jpeg_quality, encode_png,
    };
    use image::{DynamicImage, Rgba, RgbaImage};

    fn write_and_probe(bytes: &[u8], name: &str) -> ImageInfo {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).expect("临时目录不可写");
        probe_image(&path).expect("探测应成功")
    }

    #[test]
    fn png_header_gives_dimensions_and_format() {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(40, 20, Rgba([1, 2, 3, 255])));
        let info = write_and_probe(&encode_png(&image), "plain.png");
        assert_eq!(
            info,
            ImageInfo {
                width: 40,
                height: 20,
                format: ImageFormat::Png,
                animated: false,
            }
        );
    }

    #[test]
    fn jpeg_exif_orientation_swaps_display_dimensions() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            40,
            20,
            image::Rgb([10, 20, 30]),
        ));
        let jpeg = attach_exif_orientation(&encode_jpeg_quality(&image, 90), 6);
        let info = write_and_probe(&jpeg, "portrait.jpg");
        assert_eq!(
            info,
            ImageInfo {
                width: 20,
                height: 40,
                format: ImageFormat::Jpeg,
                animated: false,
            }
        );
    }

    #[test]
    fn gif_header_tells_static_from_animated() {
        let red = RgbaImage::from_pixel(8, 6, Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(8, 6, Rgba([0, 0, 255, 255]));
        let still = write_and_probe(&encode_gif_frames(&[red.clone()]), "still.gif");
        assert_eq!(
            still,
            ImageInfo {
                width: 8,
                height: 6,
                format: ImageFormat::Gif,
                animated: false,
            }
        );
        let animated = write_and_probe(&encode_gif_frames(&[red, blue]), "anim.gif");
        assert_eq!(
            animated,
            ImageInfo {
                width: 8,
                height: 6,
                format: ImageFormat::Gif,
                animated: true,
            }
        );
    }

    #[test]
    fn webp_header_gives_dimensions() {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(12, 9, Rgba([4, 5, 6, 255])));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::WebP,
            )
            .expect("WebP 编码成功");
        let info = write_and_probe(&bytes, "probe.webp");
        assert_eq!(
            info,
            ImageInfo {
                width: 12,
                height: 9,
                format: ImageFormat::WebP,
                animated: false,
            }
        );
    }

    #[test]
    fn unsupported_content_is_rejected() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("not-image.png");
        std::fs::write(&path, b"plain text").unwrap();
        let error = probe_image(&path).expect_err("非图片内容要拒绝");
        assert!(error.contains("unrecognized"), "{error}");
    }
}
