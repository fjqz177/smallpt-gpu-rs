//! `smallpt-gpu-rs` 桌面程序入口。
//!
//! 真正的逻辑都在库 crate 里（便于测试），这里只做三件事：
//! 1. 初始化日志；
//! 2. 配置窗口（标题、初始尺寸、最小尺寸、强制 wgpu 后端）；
//! 3. 启动 eframe 事件循环并创建 [`smallpt_gpu_rs::app::SmallptApp`]。

use anyhow::Context as _;
use eframe::egui;

/// 窗口标题，同时也是应用的名字。
const WINDOW_TITLE: &str = "Smallpt GPU · Rust 路径追踪实验室";

fn main() -> anyhow::Result<()> {
    // 默认只打印 info 及以上级别；想调试可设置环境变量 RUST_LOG=debug。
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_millis()
        .init();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_app_id("smallpt-gpu-rs")
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([1120.0, 720.0]),
        renderer: eframe::Renderer::Wgpu,
        centered: true,
        // 中文界面依赖 eframe 的系统字体回退（Windows 上是 DirectWrite）。
        system_font_fallback: true,
        ..Default::default()
    };

    eframe::run_native(
        WINDOW_TITLE,
        native_options,
        Box::new(|cc| {
            let app =
                smallpt_gpu_rs::app::SmallptApp::new(cc).context("初始化 Smallpt GPU 应用失败")?;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("启动桌面窗口失败：{error}"))?;

    Ok(())
}
