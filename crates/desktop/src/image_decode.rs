//! 桌面端预览图片解码适配器（薄包装层）。
//!
//! 静态图片解码与 SIMD 缩放热路径位于独立的 `pandesk-media` crate（调试模式下保持 `opt-level = 3`）；
//! 本模块仅负责将静态 `BGRA` 像素缓冲包装为 GPUI `RenderImage`，以及保留 GIF/动图 WebP 的多帧解码路径。

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::Image as GpuiImage;
use gpui_kit::ImageFormat as GpuiImageFormat;
use gpui_kit::RenderImage;
use gpui_kit::SvgRenderer;
use image::Frame;
use pandesk_core::PreviewImageFormat;
pub use pandesk_media::MAX_PREVIEW_TEXTURE_EDGE;

/// 解码并缩放完成的预览图片及分段耗时统计。
pub struct DecodedPreviewImage {
    /// 可直接提交给 GPUI 渲染的 BGRA 图像对象。
    pub image: Arc<RenderImage>,
    /// 最终上传纹理尺寸 `(width, height)`。
    pub decoded_size: (u32, u32),
    /// 解码阶段耗时（毫秒）。
    pub decode_ms: u128,
    /// SIMD 缩放阶段耗时（毫秒）。
    pub resize_ms: u128,
    /// 全流程耗时（毫秒）。
    pub total_ms: u128,
}

fn decode_animated_via_gpui(
    bytes: Vec<u8>,
    format: GpuiImageFormat,
    total_start: Instant,
) -> Result<DecodedPreviewImage, String> {
    let decode_start = Instant::now();
    let decoded = GpuiImage::from_bytes(format, bytes)
        .to_image_data(SvgRenderer::new(Arc::new(())))
        .map_err(|_| "解码动图预览失败".to_owned())?;
    let size = decoded.size(0);
    let decoded_size = (size.width.0.max(0) as u32, size.height.0.max(0) as u32);
    let decode_ms = decode_start.elapsed().as_millis();
    Ok(DecodedPreviewImage {
        image: decoded,
        decoded_size,
        decode_ms,
        resize_ms: 0,
        total_ms: total_start.elapsed().as_millis(),
    })
}

fn wrap_static_image(static_img: pandesk_media::DecodedStaticImage) -> DecodedPreviewImage {
    let render_image = Arc::new(RenderImage::new([Frame::new(static_img.image)]));
    DecodedPreviewImage {
        image: render_image,
        decoded_size: static_img.decoded_size,
        decode_ms: static_img.decode_ms,
        resize_ms: static_img.resize_ms,
        total_ms: static_img.total_ms,
    }
}

/// 解码并按 `max_edge` 缩放预览图片为可直接渲染的 `Arc<RenderImage>`。
///
/// # Errors
/// 图片数据损坏或不受支持时返回脱敏中文错误说明。
pub fn decode_preview_image(
    bytes: Vec<u8>,
    format: PreviewImageFormat,
    max_edge: u32,
) -> Result<DecodedPreviewImage, String> {
    let total_start = Instant::now();

    match format {
        PreviewImageFormat::Gif => {
            decode_animated_via_gpui(bytes, GpuiImageFormat::Gif, total_start)
        }
        PreviewImageFormat::Webp => {
            if pandesk_media::is_animated_webp(&bytes) {
                decode_animated_via_gpui(bytes, GpuiImageFormat::Webp, total_start)
            } else {
                let static_img =
                    pandesk_media::decode_static_bgra(&bytes, PreviewImageFormat::Webp, max_edge)?;
                Ok(wrap_static_image(static_img))
            }
        }
        PreviewImageFormat::Jpeg | PreviewImageFormat::Png => {
            let static_img = pandesk_media::decode_static_bgra(&bytes, format, max_edge)?;
            Ok(wrap_static_image(static_img))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;
    use image::ImageFormat as RustImageFormat;
    use image::Rgba;
    use image::RgbaImage;
    use std::io::Cursor;

    #[test]
    fn decode_preview_image_wraps_static_png_as_render_image() {
        let mut src = RgbaImage::new(400, 200);
        for pixel in src.pixels_mut() {
            *pixel = Rgba([255, 0, 0, 255]);
        }

        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(src)
            .write_to(&mut Cursor::new(&mut png_bytes), RustImageFormat::Png)
            .expect("encode test png");

        let decoded =
            decode_preview_image(png_bytes, PreviewImageFormat::Png, 200).expect("decode test png");
        assert_eq!(decoded.decoded_size, (200, 100));
        let raw = decoded.image.as_bytes(0).expect("png frame bytes");
        assert!(raw[0] < 10 && raw[1] < 10 && raw[2] > 245 && raw[3] == 255);
    }
}
