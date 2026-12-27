//! `smallpt-gpu-rs` 桌面程序入口。
//!
//! 真正的逻辑都在库 crate 里（便于测试），这里只做四件事：
//! 1. 安装应用内日志器（不向命令行窗口输出）；
//! 2. 安装 panic 报告器：Windows GUI 子系统下没有控制台，崩溃也要让用户看见；
//! 3. 配置窗口（标题、图标、按屏幕比例居中的初始几何、最小尺寸、强制 wgpu 后端）；
//! 4. 启动 eframe 事件循环并创建 [`smallpt_gpu_rs::app::SmallptApp`]；
//!    导致启动/运行失败的错误会弹出原生对话框并落盘，而不是悄悄退出。
//!
//! # 为什么入口要这么“啰嗦”
//!
//! `windows_subsystem = "windows"` 让 Windows 构建（包括开发构建）都没有控制台，
//! 而应用日志又刻意只在内存里。于是“窗口没起来”这种最需要信息的时刻，恰恰什么都
//! 看不见：用户双击 exe，闪一下就没了。所以入口处的失败必须走 `report_fatal`——
//! 弹窗 + 写临时日志。

// 在 Windows 目标上，所有构建（包括开发构建）都以 GUI 子系统启动，不再附带控制台窗口。
// 日志仍会被采集，并展示在界面「帮助 → 运行日志…」里。
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Context as _;
use eframe::egui;
use smallpt_gpu_rs::logging;
use smallpt_gpu_rs::windowing::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};

/// 窗口标题，同时也是应用的名字。
const WINDOW_TITLE: &str = "Smallpt GPU · Rust 路径追踪实验室";

fn main() -> anyhow::Result<()> {
    logging::install();
    install_panic_reporter();
    log::info!("Smallpt GPU {} 启动", env!("CARGO_PKG_VERSION"));

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(WINDOW_TITLE)
        .with_app_id("smallpt-gpu-rs")
        // 占位尺寸：窗口创建后、显示第一帧前，`apply_default_geometry` 会按当前显示器
        // 重新计算；保留它只是为了拿不到显示器信息时 `centered: true` 有个合理回退。
        .with_inner_size([1480.0, 920.0])
        .with_min_inner_size([MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT]);
    // 图标只是锦上添花：解码失败就退回系统默认图标，不要因此拒绝启动。
    match smallpt_gpu_rs::branding::window_icon() {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(error) => log::warn!("内嵌应用图标解码失败，使用系统默认图标：{error}"),
    }

    let native_options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        centered: true,
        // 中文界面依赖 eframe 的系统字体回退（Windows 上是 DirectWrite）。
        system_font_fallback: true,
        ..Default::default()
    };

    let result = eframe::run_native(
        WINDOW_TITLE,
        native_options,
        Box::new(|cc| {
            smallpt_gpu_rs::windowing::apply_default_geometry(cc);
            let app =
                smallpt_gpu_rs::app::SmallptApp::new(cc).context("初始化 Smallpt GPU 应用失败")?;
            Ok(Box::new(app))
        }),
    );
    if let Err(error) = &result {
        // 到这里窗口要么没创建、要么已经关了，界面日志帮不上忙。
        report_fatal(
            "Smallpt GPU 启动失败",
            &format!("{error:#}\n\n请到临时目录的错误日志里查看详情。"),
        );
    }
    result.map_err(anyhow::Error::from)?;

    log::info!("Smallpt GPU 已退出");
    Ok(())
}

/// 把 panic 也会走到的那条“看得见”的通道准备好。
///
/// 测试进程不走这里（它们有 stderr），只有无控制台的桌面程序需要。
fn install_panic_reporter() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // 先弹窗再交给默认钩子：默认钩子写 stderr，在 GUI 子系统里通常没有终端可见，
        // 保留它是为了调试器、重定向 stderr 或嵌入场景仍能拿到完整回溯。
        report_fatal("Smallpt GPU 发生内部错误", &info.to_string());
        default_hook(info);
    }));
}

/// 记录一条致命错误：写进应用日志、追加到临时目录的错误文件，并弹出原生对话框。
///
/// 对话框会阻塞到用户点掉为止；这是进程退出前做的最后一件事。
fn report_fatal(title: &str, message: &str) {
    log::error!("{title}：{message}");
    let hint = match logging::append_fatal_log(&format!("{title}\n{message}")) {
        Some(path) => format!("\n\n错误日志已写到：{}", path.display()),
        None => String::new(),
    };
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(format!("{message}{hint}"))
        .set_level(rfd::MessageLevel::Error)
        .show();
}
