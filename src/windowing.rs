//! 窗口默认几何：按显示器逻辑尺寸的固定比例打开，并居中到该显示器。
//!
//! `eframe` 的 `centered: true` 只会把启动时写死的 1480×920 居中；不同分辨率/缩放的
//! 屏幕上它可能显得过大或过小。这里在窗口刚创建、还没显示第一帧时（`eframe` 会先
//! 隐藏窗口直到第一帧画完）读取当前显示器，按 [`DEFAULT_WINDOW_SCREEN_FRACTION`]
//! 计算客户区大小，再通过 viewport command 一次性设好大小和外框位置，避免闪一下。
//!
//! 坐标约定：winit 的显示器尺寸是物理像素，而 egui 的 viewport command 用逻辑点。
//! 所以下面统一用「逻辑点 = 物理像素 / (窗口缩放系数 × egui 缩放系数)」来换算——
//! 这正是 eframe 自己居中窗口时使用的口径。

use eframe::egui;

/// 默认窗口客户区占显示器宽、高的比例。85% 在 1080p / 2K / 150% 缩放屏上都留有舒适边距。
pub const DEFAULT_WINDOW_SCREEN_FRACTION: f64 = 0.85;
/// 界面可用的最小客户区宽度（与顶部菜单、左右侧栏的固定宽度配套）。
///
/// 1024×640 让 1280×960 逻辑屏（1920×1440 @150%）上 85% 的 1088×816 也不必被托底。
pub const MIN_WINDOW_WIDTH: f32 = 1024.0;
/// 界面可用的最小客户区高度。
pub const MIN_WINDOW_HEIGHT: f32 = 640.0;

/// 纯计算：给定显示器逻辑尺寸，返回默认客户区逻辑尺寸。
///
/// 宽高先按显示器的 [`DEFAULT_WINDOW_SCREEN_FRACTION`] 计算并四舍五入到整数点；
/// 结果不足最小可用尺寸时会被托底（否则左右侧栏会挤坏）。未知/非法尺寸退回最小尺寸。
pub fn initial_inner_size(screen_width: f64, screen_height: f64) -> (f64, f64) {
    let usable = |value: f64| value.is_finite() && value > 0.0;
    if !usable(screen_width) || !usable(screen_height) {
        return (f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT));
    }
    let width = (screen_width * DEFAULT_WINDOW_SCREEN_FRACTION)
        .round()
        .max(f64::from(MIN_WINDOW_WIDTH));
    let height = (screen_height * DEFAULT_WINDOW_SCREEN_FRACTION)
        .round()
        .max(f64::from(MIN_WINDOW_HEIGHT));
    (width, height)
}

/// 纯计算：给定显示器矩形和整个窗口（含标题栏）的尺寸，返回外框左上角位置。
///
/// 居中看的是**外框**的中心，这样标题栏高度不会把视觉中心往下带。
pub fn centered_outer_position(
    screen_left: f64,
    screen_top: f64,
    screen_width: f64,
    screen_height: f64,
    outer_width: f64,
    outer_height: f64,
) -> (f64, f64) {
    (
        screen_left + ((screen_width - outer_width) * 0.5).round(),
        screen_top + ((screen_height - outer_height) * 0.5).round(),
    )
}

/// 在 `SmallptApp::new` 之前调用：把启动窗口改成「按屏幕比例 + 居中」的几何。
///
/// 必须在原生窗口已创建、但第一帧还没显示时调用（`eframe` 的 creator 回调里）；
/// 这样 viewport command 会和第一帧一起生效，窗口不会先以占位尺寸闪一下。
pub fn apply_default_geometry(cc: &eframe::CreationContext<'_>) {
    let Some(window) = cc.winit_window() else {
        log::warn!("没有可用的原生窗口，跳过默认窗口几何设置");
        return;
    };
    let Some(monitor) = window
        .current_monitor()
        .or_else(|| window.primary_monitor())
    else {
        log::warn!("读取不到显示器信息，沿用 eframe 的默认居中窗口");
        return;
    };

    let zoom_factor = f64::from(cc.egui_ctx.zoom_factor());
    let pixels_per_point = window.scale_factor() * zoom_factor;
    if !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
        log::warn!("显示器缩放系数无效（{pixels_per_point}），跳过默认窗口几何设置");
        return;
    }

    let monitor_size = monitor.size();
    let monitor_pos = monitor.position();
    let screen_width = f64::from(monitor_size.width) / pixels_per_point;
    let screen_height = f64::from(monitor_size.height) / pixels_per_point;
    let (inner_width, inner_height) = initial_inner_size(screen_width, screen_height);

    // 窗口刚创建时已经设过占位尺寸，用它的「外框 − 客户区」估算标题栏和边框。
    let inner = window.inner_size();
    let outer = window.outer_size();
    let decoration_width = f64::from(outer.width.saturating_sub(inner.width)) / pixels_per_point;
    let decoration_height = f64::from(outer.height.saturating_sub(inner.height)) / pixels_per_point;
    let (left, top) = centered_outer_position(
        f64::from(monitor_pos.x) / pixels_per_point,
        f64::from(monitor_pos.y) / pixels_per_point,
        screen_width,
        screen_height,
        inner_width + decoration_width,
        inner_height + decoration_height,
    );

    cc.egui_ctx
        .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            inner_width as f32,
            inner_height as f32,
        )));
    cc.egui_ctx
        .send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            left as f32,
            top as f32,
        )));

    log::info!(
        "窗口已居中打开：{:.0}×{:.0} 点（屏幕 {:.0}×{:.0} 点；目标比例为 {:.0}%，小屏会托底到最小尺寸）",
        inner_width,
        inner_height,
        screen_width,
        screen_height,
        DEFAULT_WINDOW_SCREEN_FRACTION * 100.0
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_displays_get_85_percent_in_both_dimensions() {
        assert_eq!(initial_inner_size(1920.0, 1080.0), (1632.0, 918.0));
        assert_eq!(initial_inner_size(2560.0, 1440.0), (2176.0, 1224.0));
        // 2560×1600 物理屏、150% 缩放时，winit 报告的逻辑屏约 1706.67×1066.67。
        assert_eq!(
            initial_inner_size(1706.666666, 1066.666666),
            (1451.0, 907.0)
        );
        // 1920×1440 物理屏、150% 缩放时逻辑屏是 1280×960，两个方向都仍是精确 85%。
        assert_eq!(initial_inner_size(1280.0, 960.0), (1088.0, 816.0));
    }

    #[test]
    fn tiny_or_invalid_screens_fall_back_to_the_minimum_usable_size() {
        assert_eq!(
            initial_inner_size(800.0, 600.0),
            (f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT))
        );
        // 1366×768 的 85% 是 1161×653，两个方向都在最小尺寸之上。
        assert_eq!(initial_inner_size(1366.0, 768.0), (1161.0, 653.0));
        assert_eq!(
            initial_inner_size(f64::NAN, 1080.0),
            (f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT))
        );
        assert_eq!(
            initial_inner_size(0.0, -1.0),
            (f64::from(MIN_WINDOW_WIDTH), f64::from(MIN_WINDOW_HEIGHT))
        );
    }

    #[test]
    fn centering_uses_the_outer_window_so_the_title_bar_does_not_shift_it() {
        let (inner_w, inner_h) = initial_inner_size(1920.0, 1080.0);
        let outer_w = inner_w;
        let outer_h = inner_h + 32.0; // 约 32 点的标题栏 + 边框
        let (left, top) = centered_outer_position(0.0, 0.0, 1920.0, 1080.0, outer_w, outer_h);
        assert_eq!(left, 144.0);
        assert_eq!(top, 65.0);
        // 外框中心正好落在屏幕中心。
        assert!((left + outer_w / 2.0 - 1920.0 / 2.0).abs() < 0.01);
        assert!((top + outer_h / 2.0 - 1080.0 / 2.0).abs() < 0.01);
    }

    #[test]
    fn centering_respects_a_secondary_monitor_offset() {
        let (left, top) = centered_outer_position(1920.0, 80.0, 1280.0, 1024.0, 1000.0, 800.0);
        assert_eq!(left, 1920.0 + 140.0);
        assert_eq!(top, 80.0 + 112.0);
    }
}
