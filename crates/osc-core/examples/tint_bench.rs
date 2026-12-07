//! Tint preview CPU-pipeline benchmark.
//!
//! Question (from GPUI-AUDIT B4-1): WebGL is gone in GPUI, so the tint preview
//! must run on CPU via `preset_applier::apply_tint_stage1`. Can it keep up
//! with a slider drag (60fps → ~16ms per frame) on a large @2x image?
//!
//! Method:
//! - Procedurally generate a 2048x2048 RGBA source (gradient + checker +
//!   pseudo-noise, fully opaque) — no file IO, deterministic.
//! - Time `apply_tint_stage1` in the most expensive mode ("hue-shift": full
//!   RGB→HSL→RGB per pixel) and, for reference, in "multiply" (cheapest
//!   blend). Each timed call runs on a fresh clone of the source; the clone
//!   is NOT part of the timed section.
//! - Repeat on a copy downscaled to long edge 1024 (the preview strategy:
//!   downscale once when the image loads, tint per frame at preview size).
//!   The one-time resize cost is printed separately — it is not per-frame.
//!
//! Run: cargo run --release --example tint_bench

use image::{ImageBuffer, Rgba, RgbaImage};
use osc_core::preset_applier::{apply_tint_stage1, TintOp};
use std::time::{Duration, Instant};

fn make_source(w: u32, h: u32) -> RgbaImage {
    ImageBuffer::from_fn(w, h, |x, y| {
        // Deterministic pseudo-noise so the buffer isn't trivially uniform.
        let n = ((x.wrapping_mul(0x9E3779B1) ^ y.wrapping_mul(0x85EBCA77)) >> 13) as u8;
        let r = ((x * 255) / w.max(1)) as u8 ^ n;
        let g = ((y * 255) / h.max(1)) as u8 ^ n.rotate_left(3);
        let b = if (x / 64 + y / 64) % 2 == 0 { 200 } else { 60 } ^ n;
        Rgba([r, g, b, 255])
    })
}

fn op(mode: &str) -> TintOp {
    TintOp {
        tint_enabled: true,
        color: "rgba(64,128,255,200)".to_string(),
        mode: mode.to_string(),
        crop_enabled: false,
        crop_a: 0.0,
        crop_b: 0.0,
        crop_c: 0.0,
        crop_d: 0.0,
        crop_tile: false,
        crop_tile_dir: String::new(),
        darken_enabled: false,
        darken_d: 0.0,
        darken_opacity: 0.0,
        hue_shift: 40.0,
        sat_shift: 20.0,
        light_shift: -10.0,
    }
}

/// One timed call on a fresh clone of `src`.
fn time_once(src: &RgbaImage, op: &TintOp) -> Duration {
    let mut img = src.clone();
    let t = Instant::now();
    apply_tint_stage1(&mut img, op);
    let d = t.elapsed();
    std::hint::black_box(&img);
    d
}

fn bench(label: &str, src: &RgbaImage, op: &TintOp, runs: usize) -> (Duration, Duration) {
    // Warmup (also lets rayon threads spin up).
    for _ in 0..3 {
        std::hint::black_box(time_once(src, op));
    }
    let single = time_once(src, op);
    let mut total = Duration::ZERO;
    for _ in 0..runs {
        total += time_once(src, op);
    }
    let avg = total / runs as u32;
    println!(
        "{label:<46} single {:>8.2} ms   avg of {runs} {:>8.2} ms",
        single.as_secs_f64() * 1000.0,
        avg.as_secs_f64() * 1000.0
    );
    (single, avg)
}

fn main() {
    let parallel = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    println!("available_parallelism = {parallel}");
    println!("image crate threads are driven by rayon (global pool)");

    let src = make_source(2048, 2048);
    println!(
        "source: {}x{} ({} bytes)",
        src.width(),
        src.height(),
        src.as_raw().len()
    );

    // Downscale once to preview size (long edge 1024).
    let t = Instant::now();
    let small = image::imageops::resize(&src, 1024, 1024, image::imageops::FilterType::Triangle);
    println!(
        "one-time resize 2048->1024 (Triangle): {:.2} ms -> {}x{}",
        t.elapsed().as_secs_f64() * 1000.0,
        small.width(),
        small.height()
    );

    let hs = op("hue-shift");
    let mul = op("multiply");
    println!("\n-- worst case: hue-shift (per-pixel HSL round-trip) --");
    bench("full-res 2048x2048 hue-shift", &src, &hs, 30);
    bench("preview  1024x1024 hue-shift", &small, &hs, 30);
    println!("\n-- cheapest blend: multiply --");
    bench("full-res 2048x2048 multiply", &src, &mul, 30);
    bench("preview  1024x1024 multiply", &small, &mul, 30);
}
