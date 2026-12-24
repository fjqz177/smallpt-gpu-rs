//! `smallpt-gpu-rs` 桌面程序入口。
//!
//! 真正的逻辑都在库 crate 里（便于测试），这里只做三件事：
//! 1. 安装应用内日志器（不向命令行窗口输出）；
//! 2. 配置窗口（标题、图标、按屏幕比例居中的初始几何、最小尺寸、强制 wgpu 后端）；
//! 3. 启动 eframe 事件循环并创建 [`smallpt_gpu_rs::app::SmallptApp`]。

// 发布版是一个独立的桌面 exe：以 Windows GUI 子系统启动，不再附带控制台窗口。
// 日志仍会被采集，并展示在界面「帮助 → 运行日志…」里。
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Context as _;
use eframe::egui;
use smallpt_gpu_rs::windowing::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};

/// 窗口标题，同时也是应用的名字。
const WINDOW_TITLE: &str = "Smallpt GPU · Rust 路径追踪实验室";

fn main() -> anyhow::Result<()> {
    smallpt_gpu_rs::logging::install();
    log::info!("Smallpt GPU {} 启动", env!("CARGO_PKG_VERSION"));

    let window_icon = smallpt_gpu_rs::branding::window_icon().context("解码内嵌应用图标失败")?;
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_app_id("smallpt-gpu-rs")
            .with_icon(window_icon)
            // 占位尺寸：窗口创建后、显示第一帧前，`apply_default_geometry` 会按当前显示器
            // 重新计算；保留它只是为了拿不到显示器信息时 `centered: true` 有个合理回退。
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT]),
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
            smallpt_gpu_rs::windowing::apply_default_geometry(cc);
            let app =
                smallpt_gpu_rs::app::SmallptApp::new(cc).context("初始化 Smallpt GPU 应用失败")?;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| {
        let message = format!("启动桌面窗口失败：{error}");
        log::error!("{message}");
        anyhow::anyhow!(message)
    })?;

    log::info!("Smallpt GPU 已退出");
    Ok(())
}
