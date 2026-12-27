//! 界面主题：一块「暗房」氛围的深色画布，配上钨丝灯般的暖琥珀色强调色。
//!
//! 选择深色并不是跟风：路径追踪的最终画面往往很暗或对比很强，
//! 深色面板能让渲染结果成为视线的焦点；琥珀色又恰好呼应康奈尔盒里那盏暖灯。
//!
//! # 中文字体
//!
//! egui 自带的字体只覆盖拉丁字母等基本字符。eframe 的 `system_fonts` 特性会通过
//! 系统字体接口（Windows 的 DirectWrite、macOS 的 CoreText、Linux 的 fontconfig）
//! 在需要时为缺失字形加载回退字体，所以中文界面不需要往仓库里塞十几 MB 的字体文件。
//! 我们在 `main.rs` 里显式保留了 `system_font_fallback: true`。

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Vec2,
};

use crate::scene::Material;

// ---------- 字号尺度 ----------
// 正文/界面常驻文字使用下面六档主字号，方便维持层次，面板里尽量引用常量而不是
// 随手写裸数字。等宽文本、日志行与快捷键键帽另有专用尺寸例外：Monospace TextStyle
// 为 SMALL + 0.5（12.5），HUD chip 为 12.0，键帽与日志行使用 11.5。
// `install()` 里登记的 TextStyle 映射为：Heading → DISPLAY、Body/Button → EMPHASIS、
// Small → CAPTION、Monospace → SMALL + 0.5；默认标签与显式标注的字号并不完全相同。

/// 字号尺度的命名常量（逻辑点）。
pub mod font {
    /// 状态栏、底栏提示、表单辅助说明、胶囊标签与键帽旁的连接符。
    pub const CAPTION: f32 = 11.0;
    /// 列表行、表单标签、筛选项、普通说明与关于窗口正文。
    pub const SMALL: f32 = 12.0;
    /// 显式标注的正文、按钮/对话框内的小标题；默认 `TextStyle::Body` 用 `EMPHASIS`。
    pub const BODY: f32 = 13.0;
    /// 主按钮、默认正文/按钮（`TextStyle::Body` / `Button`）、面板小节标题、空状态提示。
    pub const EMPHASIS: f32 = 14.0;
    /// 顶栏品牌、场景标题、帮助/日志/CPU 预览标题；关于窗口的主标题用 `DISPLAY`。
    pub const TITLE: f32 = 18.0;
    /// 关于窗口主标题，以及 `TextStyle::Heading`。
    pub const DISPLAY: f32 = 22.0;
}

// ---------- 色板 ----------
// 说明：十六进制值按显示器上的 sRGB 观感挑选；egui 的 Color32 本身就是 sRGB 存储。

/// 中央视口与最深层的背景色。
pub const BG_DEEP: Color32 = Color32::from_rgb(9, 11, 16);
/// 顶栏、侧栏、底栏的面板底色。
pub const BG_PANEL: Color32 = Color32::from_rgb(15, 18, 25);
/// 卡片、输入框外框等「比面板亮一层」的底色。
pub const BG_CARD: Color32 = Color32::from_rgb(21, 26, 36);
/// 悬停 / 次级高亮底色。
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(29, 36, 49);
/// 细分隔线、控件边框。
pub const BORDER: Color32 = Color32::from_rgb(38, 47, 62);
/// 更亮的边框（悬停、浮层外边）。
pub const BORDER_STRONG: Color32 = Color32::from_rgb(61, 76, 98);
/// 正文文字。
pub const TEXT: Color32 = Color32::from_rgb(235, 239, 246);
/// 次级文字（说明、单位）。
pub const TEXT_MUTED: Color32 = Color32::from_rgb(150, 163, 183);
/// 最弱一级的提示文字。
pub const TEXT_DIM: Color32 = Color32::from_rgb(103, 117, 138);
/// 主强调色：钨丝灯暖琥珀。
pub const ACCENT: Color32 = Color32::from_rgb(245, 178, 86);
/// 强调色提亮版（选中文字、悬停时）。
pub const ACCENT_BRIGHT: Color32 = Color32::from_rgb(255, 206, 128);
/// 第二强调色：青绿，用于 GPU/技术信息。
pub const TEAL: Color32 = Color32::from_rgb(102, 212, 201);
/// 信息蓝。
pub const BLUE: Color32 = Color32::from_rgb(130, 176, 255);
/// 成功绿。
pub const GREEN: Color32 = Color32::from_rgb(130, 212, 144);
/// 警告 / 错误红。
pub const RED: Color32 = Color32::from_rgb(240, 126, 120);

/// 材质的代表色（用于列表圆点、材质标签）。
pub fn material_color(material: Material) -> Color32 {
    match material {
        Material::Diffuse => TEAL,
        Material::Specular => Color32::from_rgb(198, 208, 224),
        Material::Refractive => BLUE,
    }
}

/// 把一套调色板 + 间距安装到 egui 上下文。
pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();

    // ---------- Visuals ----------
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_CARD;
    visuals.window_stroke = Stroke::new(1.0, BORDER_STRONG);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.extreme_bg_color = BG_DEEP;
    visuals.faint_bg_color = BG_CARD;
    visuals.text_edit_bg_color = Some(BG_DEEP);
    visuals.hyperlink_color = TEAL;
    visuals.warn_fg_color = ACCENT;
    visuals.error_fg_color = RED;
    visuals.slider_trailing_fill = true;
    visuals.selection.bg_fill = Color32::from_rgb(65, 50, 28);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);

    let widgets = &mut visuals.widgets;
    for widget in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(7);
        widget.expansion = 0.0;
    }
    widgets.noninteractive.bg_fill = BG_PANEL;
    widgets.noninteractive.weak_bg_fill = BG_PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);

    widgets.inactive.bg_fill = BG_CARD;
    widgets.inactive.weak_bg_fill = BG_CARD;
    widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);

    widgets.hovered.bg_fill = BG_CARD_HOVER;
    widgets.hovered.weak_bg_fill = BG_CARD_HOVER;
    widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    widgets.hovered.fg_stroke = Stroke::new(1.0, ACCENT_BRIGHT);

    widgets.active.bg_fill = Color32::from_rgb(56, 43, 24);
    widgets.active.weak_bg_fill = Color32::from_rgb(56, 43, 24);
    widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    widgets.active.fg_stroke = Stroke::new(1.0, ACCENT_BRIGHT);

    widgets.open.bg_fill = BG_CARD_HOVER;
    widgets.open.weak_bg_fill = BG_CARD_HOVER;
    widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.open.fg_stroke = Stroke::new(1.0, TEXT);

    style.visuals = visuals;

    // ---------- 字体与字号 ----------
    // 拉丁字符使用 egui 自带的干净无衬线字体；中文由 eframe 的系统字体回退补齐。
    // 主字号引用上面的 `font` 常量；默认 TextStyle 的映射为：Heading → DISPLAY、
    // Body/Button → EMPHASIS、Small → CAPTION、Monospace → SMALL + 0.5（专用例外）。
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(font::DISPLAY, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(font::EMPHASIS, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(font::EMPHASIS, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(font::CAPTION, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(font::SMALL + 0.5, FontFamily::Monospace),
    );

    // ---------- 留白 ----------
    let spacing = &mut style.spacing;
    spacing.item_spacing = Vec2::new(8.0, 7.0);
    spacing.button_padding = Vec2::new(10.0, 5.0);
    spacing.interact_size = Vec2::new(36.0, 26.0);
    spacing.window_margin = Margin::same(14);
    spacing.menu_margin = Margin::same(6);
    spacing.indent = 14.0;
    spacing.combo_width = 170.0;
    spacing.slider_width = 150.0;
    spacing.text_edit_width = 120.0;

    // 同时覆盖亮色主题，然后强制使用暗色，避免系统切换主题时界面突然变白。
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
    ctx.set_theme(egui::ThemePreference::Dark);
}
