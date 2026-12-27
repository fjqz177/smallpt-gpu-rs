//! 应用品牌资产。
//!
//! `assets/app-icon.svg` 是可编辑源文件；同一份导出的 `app-icon.png` 同时用于
//! 运行时窗口/任务栏图标（[`window_icon`]）和顶栏标识（[`load_texture`]）。
//! Windows exe 的资源图标则由 `build.rs` 从 `assets/app-icon.ico` 独立嵌入。

use anyhow::Context as _;
use eframe::egui;

/// 512×512 RGBA PNG，由 `assets/app-icon.svg` 导出。
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app-icon.png");

/// 解码内嵌图标，供 `ViewportBuilder::with_icon` 设置运行时窗口与任务栏图标。
pub fn window_icon() -> anyhow::Result<egui::IconData> {
    eframe::icon_data::from_png_bytes(APP_ICON_PNG)
        .context("内嵌应用图标 assets/app-icon.png 解码失败")
}

/// 把同一枚 PNG 上传为 egui 纹理，供顶栏绘制 28 逻辑点的品牌标识。
///
/// egui 的 `include_image!` 需要额外安装图片加载器；项目只画这一枚位图，所以在创建
/// 应用时直接 `load_texture`，不必为此引入 `egui_extras`。返回的 `TextureHandle`
/// 由 `SmallptApp` 持有，避免纹理在首帧前被释放。
pub fn load_texture(ctx: &egui::Context) -> anyhow::Result<egui::TextureHandle> {
    let icon = window_icon()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    Ok(ctx.load_texture(
        "smallpt-gpu-rs.app-icon",
        image,
        egui::TextureOptions::LINEAR,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_is_a_512px_rgba_png_with_transparent_corners() {
        let icon = window_icon().expect("内嵌图标必须是有效的 PNG");
        assert_eq!((icon.width, icon.height), (512, 512));
        assert_eq!(icon.rgba.len(), 512 * 512 * 4);
        let alpha_at = |x: usize, y: usize| icon.rgba[(y * 512 + x) * 4 + 3];
        for (x, y, corner) in [
            (0, 0, "左上角"),
            (511, 0, "右上角"),
            (0, 511, "左下角"),
            (511, 511, "右下角"),
        ] {
            assert_eq!(alpha_at(x, y), 0, "{corner}圆角之外应透明");
        }
        let center_alpha = alpha_at(256, 256);
        assert_eq!(center_alpha, 255, "图标中心应不透明");
    }
}
