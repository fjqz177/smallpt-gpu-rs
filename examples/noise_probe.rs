//! 双种子噪声探针：同一 overlap 场景用两个独立 seed 各渲染一次，比较显示像素差异。
//!
//! 用法：`cargo run --release --example noise_probe -- 128 96 32768 [输出目录]`
//!
//! 第四个参数可选；传入时把两次渲染写成 `noise_0.png` / `noise_1.png`。
//! 渲染按每批 512 个样本提交，与界面自适应批处理一样避免一次超长 GPU dispatch。

use std::sync::Arc;
use std::time::Instant;

use smallpt_gpu_rs::render::gpu::GpuRenderer;
use smallpt_gpu_rs::scene::library::find_builtin;

fn main() {
    let mut args = std::env::args().skip(1);
    let width: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(128);
    let height: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(96);
    let samples: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(4096);
    let save_dir = args.next();

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .expect("没有可用的 wgpu 适配器");
    let info = adapter.get_info();
    eprintln!("[noise] 适配器：{} / {:?}", info.name, info.backend);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("双种子噪声探针"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        experimental_features: Default::default(),
        memory_hints: Default::default(),
        trace: wgpu::Trace::Off,
    }))
    .expect("创建 wgpu 设备失败");
    let device = Arc::new(device);
    let queue = Arc::new(queue);

    let scene = find_builtin("overlap").expect("内置 overlap 应存在").load();
    let mut renderer = GpuRenderer::new(device, queue, width, height);

    let mut images = Vec::new();
    for (i, seed) in [2026_u32, 2027].into_iter().enumerate() {
        renderer.set_seed(seed);
        renderer.set_scene(&scene, width, height);
        let started = Instant::now();
        let mut remaining = samples;
        while remaining > 0 {
            let batch = remaining.min(512);
            renderer.render_samples(batch);
            remaining -= batch;
        }
        eprintln!(
            "[noise] seed={seed} {width}x{height} {samples} spp：{:.2?}",
            started.elapsed()
        );
        let rgba = renderer.read_display_rgba8();
        if let Some(dir) = &save_dir {
            let path = std::path::Path::new(dir).join(format!("noise_{i}.png"));
            smallpt_gpu_rs::export::save_rgba_png(&path, width, height, rgba.clone())
                .expect("写入噪声探针 PNG 失败");
        }
        images.push(rgba);
    }

    let a = &images[0];
    let b = &images[1];
    let pixel_count = (width * height) as usize;
    let mut sum_abs = 0_f64;
    let mut sum_sq = 0_f64;
    let mut max_diffs = vec![0_u8; pixel_count];
    let mut luma_sum = 0_f64;
    for i in 0..pixel_count {
        let mut pixel_max = 0_u8;
        for channel in 0..3 {
            let x = a[i * 4 + channel];
            let y = b[i * 4 + channel];
            let d = x.abs_diff(y);
            pixel_max = pixel_max.max(d);
            sum_abs += f64::from(d);
            sum_sq += f64::from(d) * f64::from(d);
        }
        max_diffs[i] = pixel_max;
        luma_sum += (f64::from(a[i * 4]) + f64::from(a[i * 4 + 1]) + f64::from(a[i * 4 + 2])) / 3.0;
    }
    max_diffs.sort_unstable();
    let channels = (pixel_count * 3) as f64;
    let mean_abs = sum_abs / channels;
    let rmse = (sum_sq / channels).sqrt();
    let p50 = max_diffs[pixel_count / 2];
    let p95 = max_diffs[pixel_count * 95 / 100];
    let p99 = max_diffs[pixel_count * 99 / 100];
    let over_8 = max_diffs.iter().filter(|&&d| d > 8).count() as f64 * 100.0 / pixel_count as f64;
    let over_32 = max_diffs.iter().filter(|&&d| d > 32).count() as f64 * 100.0 / pixel_count as f64;
    eprintln!(
        "[noise] 两个独立 seed：mean_abs={mean_abs:.3}/255 rmse={rmse:.3}/255 平均显示亮度={:.2} 最大通道差 p50={p50} p95={p95} p99={p99} >8: {over_8:.2}% >32: {over_32:.2}%",
        luma_sum / pixel_count as f64
    );
}
