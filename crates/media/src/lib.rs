//! PanDesk 纯 Rust 原生图片极速解码与 SIMD 缩放热路径（Windows x86_64 AVX2/SSE4.1 与 Android ARM64 NEON 通用）。
//!
//! 独立为单独的零 UI 依赖 crate，以便在调试模式下仅对本 crate 开启 `opt-level = 3`，
//! 而桌面端主 crate 保持 `opt-level = 0`，兼顾 18ms 缩放性能与静音低负载编译。
//!
//! 设计要点：
//! - JPEG 优先走 `zune-jpeg` 直出 `BGRA`（省掉整轮 `RGBA -> BGRA` 交换），大图自动启用原生 n/8 缩减 IDCT；
//! - 缩放统一交由 `fast_image_resize`（`CatmullRom` 卷积 + 运行期 SIMD），将纹理长边封顶为 `MAX_PREVIEW_TEXTURE_EDGE`；
//! - PNG / 静态 WebP 先用 `image` 解码并缩放，再仅对缩小后的小图做原地 `RGBA -> BGRA` 转换。

use std::cell::RefCell;
use std::io::Cursor;
use std::time::Instant;

use fast_image_resize::FilterType;
use fast_image_resize::PixelType;
use fast_image_resize::ResizeAlg;
use fast_image_resize::ResizeOptions;
use fast_image_resize::Resizer;
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::images::ImageRef as FirImageRef;
use image::DynamicImage;
use image::ImageDecoder;
use image::ImageFormat as RustImageFormat;
use image::ImageReader;
use image::RgbaImage;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use pandesk_core::PreviewImageFormat;
use zune_jpeg::JpegDecoder;
use zune_jpeg::JpegScale;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// 预览纹理长边上限（兼顾详情面板与 2K/1080p 全屏灯箱清晰度，显著降低显存占用与上传开销）。
pub const MAX_PREVIEW_TEXTURE_EDGE: u32 = 2560;

/// 静态解码并缩放完成的 BGRA 图像及分段耗时统计。
///
/// 说明：`image` 字段类型为 `image::RgbaImage`，但其内部字节通道顺序已转换为 **BGRA**，
/// 可直接传递给 GPUI `Frame::new` 构建 `RenderImage`。
pub struct DecodedStaticImage {
    /// 内部通道顺序为 BGRA 的像素缓冲。
    pub image: RgbaImage,
    /// 最终输出图像尺寸 `(width, height)`。
    pub decoded_size: (u32, u32),
    /// 解码阶段耗时（毫秒）。
    pub decode_ms: u128,
    /// SIMD 缩放阶段耗时（毫秒）。
    pub resize_ms: u128,
    /// 全流程耗时（毫秒）。
    pub total_ms: u128,
}

/// 等比计算缩放后的目标尺寸（长边不超过 `max_edge`，不放大，各边至少为 1）。
#[must_use]
pub fn compute_target_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let safe_w = width.max(1);
    let safe_h = height.max(1);
    let max_dim = safe_w.max(safe_h);
    if max_edge == 0 || max_dim <= max_edge {
        return (safe_w, safe_h);
    }
    let scale = f64::from(max_edge) / f64::from(max_dim);
    let target_w = ((f64::from(safe_w) * scale).round() as u32)
        .max(1)
        .min(max_edge);
    let target_h = ((f64::from(safe_h) * scale).round() as u32)
        .max(1)
        .min(max_edge);
    (target_w, target_h)
}

/// 检测 WebP 字节流是否为多帧动图。
#[must_use]
pub fn is_animated_webp(bytes: &[u8]) -> bool {
    WebPDecoder::new(Cursor::new(bytes))
        .map(|decoder| decoder.has_animation())
        .unwrap_or(false)
}

fn choose_jpeg_idct_scale(width: u32, height: u32, max_edge: u32) -> Option<JpegScale> {
    if max_edge == 0 {
        return None;
    }
    let max_dim = u64::from(width.max(height));
    let target = u64::from(max_edge);
    if max_dim <= target {
        return None;
    }
    // 选择首个缩放后长边仍 >= max_edge 的最紧凑 n/8 原生 IDCT 档位，兼顾锐度与速度。
    let candidates = [
        (1_u64, JpegScale::Eighth),
        (2_u64, JpegScale::Quarter),
        (3_u64, JpegScale::ThreeEighths),
        (4_u64, JpegScale::Half),
        (5_u64, JpegScale::FiveEighths),
        (6_u64, JpegScale::ThreeQuarters),
        (7_u64, JpegScale::SevenEighths),
    ];
    for (num, scale) in candidates {
        if (max_dim.saturating_mul(num)).div_ceil(8) >= target {
            return Some(scale);
        }
    }
    None
}

thread_local! {
    /// 线程局部复用 `fast_image_resize::Resizer`，避免每张图片重复分配内部工作缓冲。
    static RESIZER: RefCell<Resizer> = RefCell::new(Resizer::new());
}

fn resize_u8x4(
    src_w: u32,
    src_h: u32,
    src_buf: Vec<u8>,
    max_edge: u32,
    use_alpha: bool,
) -> Result<(u32, u32, Vec<u8>), String> {
    let (dst_w, dst_h) = compute_target_dimensions(src_w, src_h, max_edge);
    if dst_w == src_w && dst_h == src_h {
        return Ok((src_w, src_h, src_buf));
    }

    let src_view = FirImageRef::new(src_w, src_h, &src_buf, PixelType::U8x4)
        .map_err(|_| "构造待缩放像素视图失败".to_owned())?;
    let mut dst_image = FirImage::new(dst_w, dst_h, PixelType::U8x4);
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
        .use_alpha(use_alpha);
    RESIZER
        .with(|cell| {
            let mut resizer = cell.borrow_mut();
            resizer.resize(&src_view, &mut dst_image, &options)
        })
        .map_err(|_| "SIMD 缩放预览图片失败".to_owned())?;
    Ok((dst_w, dst_h, dst_image.into_vec()))
}

/// 零分配扫描 JPEG APP1 EXIF 段落以读取 Orientation（避免初始化第二套 JPEG 解码器）。
fn read_jpeg_exif_orientation(bytes: &[u8]) -> Orientation {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Orientation::NoTransforms;
    }
    let mut pos = 2_usize;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            break;
        }
        // 跳过填充字节 0xFF
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        // 遇到 SOS(0xDA) 或 EOI(0xD9) 说明头部结束
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        // 独立无长度字段的 RST0..7 / SOI / TEM
        if matches!(marker, 0xD0..=0xD8 | 0x01) {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        if marker == 0xE1 && payload.len() >= 14 && payload.starts_with(b"Exif\0\0") {
            return parse_tiff_orientation(&payload[6..]);
        }
        pos += seg_len;
    }
    Orientation::NoTransforms
}

fn parse_tiff_orientation(tiff: &[u8]) -> Orientation {
    if tiff.len() < 8 {
        return Orientation::NoTransforms;
    }
    let little_endian = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Orientation::NoTransforms,
    };
    let read_u16 = |off: usize| -> Option<u16> {
        let s = tiff.get(off..off + 2)?;
        Some(if little_endian {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let s = tiff.get(off..off + 4)?;
        Some(if little_endian {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    if read_u16(2) != Some(42) {
        return Orientation::NoTransforms;
    }
    let Some(ifd_offset_u32) = read_u32(4) else {
        return Orientation::NoTransforms;
    };
    let ifd_offset = ifd_offset_u32 as usize;
    let Some(entry_count) = read_u16(ifd_offset) else {
        return Orientation::NoTransforms;
    };
    for i in 0..usize::from(entry_count) {
        let entry_off = ifd_offset.saturating_add(2 + i * 12);
        if read_u16(entry_off) == Some(0x0112) {
            if let Some(raw_val) = read_u16(entry_off + 8)
                && let Ok(code) = u8::try_from(raw_val)
                && let Some(orient) = Orientation::from_exif(code)
            {
                return orient;
            }
            break;
        }
    }
    Orientation::NoTransforms
}

fn apply_orientation_if_needed(mut img: RgbaImage, orientation: Orientation) -> RgbaImage {
    if orientation == Orientation::NoTransforms {
        return img;
    }
    let mut dyn_img = DynamicImage::ImageRgba8(std::mem::take(&mut img));
    dyn_img.apply_orientation(orientation);
    dyn_img.into_rgba8()
}

fn try_decode_jpeg_bgra(bytes: &[u8], max_edge: u32) -> Option<(u32, u32, Vec<u8>, Orientation)> {
    let orientation = read_jpeg_exif_orientation(bytes);

    let mut header_decoder = JpegDecoder::new(ZCursor::new(bytes));
    header_decoder.decode_headers().ok()?;
    let (raw_w, raw_h) = header_decoder.dimensions()?;
    let scale = choose_jpeg_idct_scale(raw_w as u32, raw_h as u32, max_edge);

    if let Some(chosen_scale) = scale {
        let options = DecoderOptions::default()
            .jpeg_set_out_colorspace(ColorSpace::BGRA)
            .jpeg_set_scale(chosen_scale);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        if let Ok(pixels) = decoder.decode()
            && let Some((w, h)) = decoder.output_dimensions()
        {
            return Some((w as u32, h as u32, pixels, orientation));
        }
    }

    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().ok()?;
    let (w, h) = decoder.output_dimensions()?;
    Some((w as u32, h as u32, pixels, orientation))
}

fn decode_static_via_image_crate(
    bytes: &[u8],
    format: RustImageFormat,
    max_edge: u32,
    total_start: Instant,
) -> Result<DecodedStaticImage, String> {
    let decode_start = Instant::now();
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .map_err(|_| "初始化图片解码器失败".to_owned())?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let dynamic = DynamicImage::from_decoder(decoder).map_err(|_| "解码预览图片失败".to_owned())?;
    let rgba = dynamic.into_rgba8();
    let (src_w, src_h) = rgba.dimensions();
    let decode_ms = decode_start.elapsed().as_millis();

    let resize_start = Instant::now();
    let (out_w, out_h, mut pixels) = resize_u8x4(src_w, src_h, rgba.into_raw(), max_edge, true)?;
    let resize_ms = resize_start.elapsed().as_millis();

    // 在缩小后的小图上原地执行 RGBA -> BGRA 交换，大幅减少逐像素开销。
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    let bgra_img = RgbaImage::from_raw(out_w, out_h, pixels)
        .ok_or_else(|| "构造缩放后图像缓冲失败".to_owned())?;
    let oriented = apply_orientation_if_needed(bgra_img, orientation);
    let final_size = oriented.dimensions();
    Ok(DecodedStaticImage {
        image: oriented,
        decoded_size: final_size,
        decode_ms,
        resize_ms,
        total_ms: total_start.elapsed().as_millis(),
    })
}

/// 解码静态预览图片并按 `max_edge` 缩放为 BGRA 通道顺序的 `RgbaImage`。
///
/// # Errors
/// 图片数据损坏、不受支持或传入动图格式（GIF）时返回脱敏中文错误说明。
pub fn decode_static_bgra(
    bytes: &[u8],
    format: PreviewImageFormat,
    max_edge: u32,
) -> Result<DecodedStaticImage, String> {
    let total_start = Instant::now();

    match format {
        PreviewImageFormat::Jpeg => {
            let decode_start = Instant::now();
            if let Some((dec_w, dec_h, bgra_pixels, orientation)) =
                try_decode_jpeg_bgra(bytes, max_edge)
            {
                let decode_ms = decode_start.elapsed().as_millis();
                let resize_start = Instant::now();
                // JPEG 恒为不透明，关闭 alpha 预乘/反预乘可省去两遍全图像素遍历。
                let (out_w, out_h, resized) =
                    resize_u8x4(dec_w, dec_h, bgra_pixels, max_edge, false)?;
                let resize_ms = resize_start.elapsed().as_millis();
                let bgra_img = RgbaImage::from_raw(out_w, out_h, resized)
                    .ok_or_else(|| "构造 JPEG BGRA 图像缓冲失败".to_owned())?;
                // apply_orientation 仅重排像素坐标，不改变 BGRA 通道顺序。
                let oriented = apply_orientation_if_needed(bgra_img, orientation);
                let final_size = oriented.dimensions();
                return Ok(DecodedStaticImage {
                    image: oriented,
                    decoded_size: final_size,
                    decode_ms,
                    resize_ms,
                    total_ms: total_start.elapsed().as_millis(),
                });
            }
            decode_static_via_image_crate(bytes, RustImageFormat::Jpeg, max_edge, total_start)
        }
        PreviewImageFormat::Png => {
            decode_static_via_image_crate(bytes, RustImageFormat::Png, max_edge, total_start)
        }
        PreviewImageFormat::Webp => {
            decode_static_via_image_crate(bytes, RustImageFormat::WebP, max_edge, total_start)
        }
        PreviewImageFormat::Gif => Err("动图格式不支持静态解码路径".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn compute_target_dimensions_scales_down_without_upscaling() {
        assert_eq!(compute_target_dimensions(8800, 5000, 2560), (2560, 1455));
        assert_eq!(compute_target_dimensions(4500, 9072, 2560), (1270, 2560));
        assert_eq!(compute_target_dimensions(1920, 1080, 2560), (1920, 1080));
        assert_eq!(compute_target_dimensions(64, 64, 2560), (64, 64));
    }

    #[test]
    fn decode_static_bgra_resizes_and_outputs_bgra_for_png_and_jpeg() {
        let mut src = RgbaImage::new(600, 300);
        for pixel in src.pixels_mut() {
            *pixel = Rgba([255, 0, 0, 255]);
        }

        // PNG 路径验证：缩放到 max_edge=200 且像素顺序为 BGRA (B≈0, G≈0, R≈255, A=255)。
        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(src.clone())
            .write_to(&mut Cursor::new(&mut png_bytes), RustImageFormat::Png)
            .expect("encode test png");
        let png_decoded =
            decode_static_bgra(&png_bytes, PreviewImageFormat::Png, 200).expect("decode test png");
        assert_eq!(png_decoded.decoded_size, (200, 100));
        let png_raw = png_decoded.image.as_raw();
        assert!(png_raw[0] < 10 && png_raw[1] < 10 && png_raw[2] > 245 && png_raw[3] == 255);

        // JPEG 路径验证：使用 zune-jpeg 直出 BGRA + 缩减 IDCT + SIMD 缩放。
        let mut jpg_bytes = Vec::new();
        DynamicImage::ImageRgba8(src)
            .write_to(&mut Cursor::new(&mut jpg_bytes), RustImageFormat::Jpeg)
            .expect("encode test jpeg");
        let jpg_decoded = decode_static_bgra(&jpg_bytes, PreviewImageFormat::Jpeg, 200)
            .expect("decode test jpeg");
        assert_eq!(jpg_decoded.decoded_size, (200, 100));
        let jpg_raw = jpg_decoded.image.as_raw();
        assert!(jpg_raw[0] < 20 && jpg_raw[1] < 20 && jpg_raw[2] > 230 && jpg_raw[3] == 255);
    }

    #[test]
    fn choose_jpeg_idct_scale_picks_tightest_scale_above_max_edge() {
        assert_eq!(
            choose_jpeg_idct_scale(7101, 4191, 2560),
            Some(JpegScale::ThreeEighths)
        );
        assert_eq!(
            choose_jpeg_idct_scale(8000, 4694, 2560),
            Some(JpegScale::ThreeEighths)
        );
        assert_eq!(
            choose_jpeg_idct_scale(3353, 1588, 2560),
            Some(JpegScale::SevenEighths)
        );
        assert_eq!(choose_jpeg_idct_scale(2560, 1440, 2560), None);
    }

    #[test]
    fn resize_u8x4_large_opaque_image_is_fast_under_dev_opt() {
        let width = 3600_u32;
        let height = 2000_u32;
        let buf = vec![128_u8; (width as usize) * (height as usize) * 4];
        let start = Instant::now();
        let (out_w, out_h, out_buf) =
            resize_u8x4(width, height, buf, 2560, false).expect("resize 3600x2000");
        let elapsed_ms = start.elapsed().as_millis();
        assert_eq!((out_w, out_h), (2560, 1422));
        assert_eq!(out_buf.len(), (out_w as usize) * (out_h as usize) * 4);
        assert!(
            elapsed_ms < 200,
            "resize 3600x2000 -> 2560x1422 took {elapsed_ms}ms (expected < 200ms)"
        );
    }
}
