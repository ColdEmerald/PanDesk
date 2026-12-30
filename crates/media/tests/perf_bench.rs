#![allow(clippy::print_stdout)]

use std::io::Cursor;
use std::time::Instant;

use image::DynamicImage;
use image::ImageFormat;
use image::Rgba;
use image::RgbaImage;
use pandesk_core::PreviewImageFormat;
use pandesk_media::MAX_PREVIEW_TEXTURE_EDGE;
use pandesk_media::decode_static_bgra;

#[test]
fn bench_jpeg_4k_decode_resize() {
    let mut img = RgbaImage::new(3840, 2160);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]);
    }
    let mut jpeg_bytes = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut jpeg_bytes), ImageFormat::Jpeg)
        .expect("encode 4k jpeg");

    // 预热
    let _ = decode_static_bgra(
        &jpeg_bytes,
        PreviewImageFormat::Jpeg,
        MAX_PREVIEW_TEXTURE_EDGE,
    )
    .expect("warmup");

    let rounds = 10_u32;
    let mut total_decode_ms = 0_u128;
    let mut total_resize_ms = 0_u128;
    let t0 = Instant::now();
    for _ in 0..rounds {
        let out = decode_static_bgra(
            &jpeg_bytes,
            PreviewImageFormat::Jpeg,
            MAX_PREVIEW_TEXTURE_EDGE,
        )
        .expect("decode 4k jpeg");
        assert_eq!(out.decoded_size, (2560, 1440));
        total_decode_ms += out.decode_ms;
        total_resize_ms += out.resize_ms;
    }
    let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "BENCH jpeg_4k_decode_resize: {rounds}x={total_ms:.2}ms avg={:.2}ms (decode_avg={:.2}ms resize_avg={:.2}ms) bytes={}",
        total_ms / f64::from(rounds),
        total_decode_ms as f64 / f64::from(rounds),
        total_resize_ms as f64 / f64::from(rounds),
        jpeg_bytes.len()
    );
}
