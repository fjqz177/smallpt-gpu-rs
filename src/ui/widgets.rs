//! 小型可复用控件与文案格式工具。
//!
//! 这些控件不直接访问 [`crate::app::SmallptApp`]，只负责展示或编辑调用方传入的数据；
//! 其中 [`UiExt::vec3_row`] 会原地修改传入的向量。这样各个面板的代码读起来像「排版」，
//! 而不是重复的 `Frame::new().fill(...)...` 样板。

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Galley, Margin, Painter, Pos2, Rect,
    Response, RichText, Stroke, Ui, Vec2,
};

use super::theme::*;

/// 小节标题：左侧一小段琥珀色竖条 + 加粗标题。
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(3.0, 14.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(2), ACCENT);
        ui.label(
            RichText::new(title)
                .size(font::EMPHASIS)
                .strong()
                .color(TEXT),
        );
    });
    ui.add_space(1.0);
}

/// 小号弱化说明文字。
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(font::CAPTION).color(TEXT_MUTED));
}

/// 行内小胶囊标签。
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            30,
        ))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 95),
        ))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(font::CAPTION).color(color))
        })
        .response
}

/// 圆角卡片容器。
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, add_contents)
        .inner
}

/// HUD 小标签的字体。
fn chip_font() -> FontId {
    FontId::new(12.0, FontFamily::Proportional)
}

/// 把 HUD 标签文字排版一次。需要先量宽度再决定位置时（右对齐、居中），
/// 用这个而不是 `paint_chip`，否则同一段文字会排版两遍。
pub fn chip_galley(painter: &Painter, text: impl Into<String>, text_color: Color32) -> Arc<Galley> {
    painter.layout_no_wrap(text.into(), chip_font(), text_color)
}

/// 用已经排好的 galley 画一个半透明底色的文字小标签，返回它占用的矩形。
pub fn paint_chip_galley(
    painter: &Painter,
    pos: Pos2,
    galley: Arc<Galley>,
    text_color: Color32,
    background: Color32,
) -> Rect {
    let size = galley.size() + Vec2::new(16.0, 8.0);
    let rect = Rect::from_min_size(pos, size);
    painter.rect_filled(rect, CornerRadius::same(8), background);
    painter.galley(pos + Vec2::new(8.0, 4.0), galley, text_color);
    rect
}

/// 在原始 painter 上画一个半透明底色的文字小标签（用于画面上的 HUD 覆盖层）。
///
/// 返回标签占用的矩形，方便调用方继续排下一个。
/// `text` 收 `impl Into<String>`：调用方手里已经有 `String` 时直接移交，不再克隆一次。
pub fn paint_chip(
    painter: &Painter,
    pos: Pos2,
    text: impl Into<String>,
    text_color: Color32,
    background: Color32,
) -> Rect {
    let galley = chip_galley(painter, text, text_color);
    paint_chip_galley(painter, pos, galley, text_color, background)
}

/// 主行动按钮：暖琥珀填充 + 深色粗体字。
pub fn primary_button(ui: &mut Ui, label: &str, width: f32) -> Response {
    ui.add_sized(
        [width, 36.0],
        egui::Button::new(
            RichText::new(label)
                .size(font::EMPHASIS)
                .strong()
                .color(BG_DEEP),
        )
        .fill(ACCENT)
        .stroke(Stroke::new(0.0, Color32::TRANSPARENT)),
    )
}

/// 快捷键键帽小标签。
pub fn keycap(ui: &mut Ui, label: &str) -> Response {
    Frame::new()
        .fill(BG_CARD_HOVER)
        .stroke(Stroke::new(1.0, BORDER_STRONG))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(label)
                    .font(FontId::new(11.5, FontFamily::Monospace))
                    .color(TEXT),
            )
        })
        .response
}

/// 帮助窗口里的一行：左边一组键帽，右边中文说明。
pub fn shortcut_row(ui: &mut Ui, keys: &[&str], description: &str) {
    ui.horizontal_wrapped(|ui| {
        for (index, key) in keys.iter().enumerate() {
            keycap(ui, key);
            if index + 1 < keys.len() {
                ui.label(RichText::new("+").size(font::CAPTION).color(TEXT_DIM));
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new(description).size(font::BODY).color(TEXT));
    });
    ui.add_space(1.0);
}

/// 给大数字加千位分隔符：`1234567` → `1,234,567`。
pub fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 把耗时格式化成「12.4 秒」或「02:03.5」。
///
/// 先把总时长四舍五入到 0.1 秒，再拆分成分钟与秒，因此 59.96 秒会进位成
/// 「01:00.0」而不是「60.0 秒」或「01:60.0」；分钟超过 59 时继续累加（如「60:00.0」）。
pub fn format_duration(duration: std::time::Duration) -> String {
    // 用整数「十分之一秒」做舍入与拆分，避开 f64 在 59.95 秒附近的表示误差：
    // 亚秒纳秒部分四舍五入到 0.1 秒（0..=10），进位直接并入总秒数。
    let rounded_subsecond_tenths = (duration.subsec_nanos() + 50_000_000) / 100_000_000;
    let total_tenths = duration
        .as_secs()
        .saturating_mul(10)
        .saturating_add(u64::from(rounded_subsecond_tenths));
    let tenths = total_tenths % 10;
    let total_seconds = total_tenths / 10;
    if total_seconds < 60 {
        format!("{total_seconds}.{tenths} 秒")
    } else {
        format!(
            "{:02}:{:02}.{tenths}",
            total_seconds / 60,
            total_seconds % 60
        )
    }
}

/// 采样吞吐：每秒完成了多少个「像素 × 样本」。
pub fn format_throughput(
    samples_per_pixel: u32,
    pixels: u64,
    duration: std::time::Duration,
) -> String {
    let seconds = duration.as_secs_f64();
    if seconds <= 0.0 || samples_per_pixel == 0 {
        return "—".to_owned();
    }
    let million_per_second = f64::from(samples_per_pixel) * pixels as f64 / seconds / 1.0e6;
    if million_per_second >= 1.0 {
        format!("{million_per_second:.1} M 样本/秒")
    } else {
        format!("{:.1} K 样本/秒", million_per_second * 1000.0)
    }
}

/// 三列表格一样的向量输入行（X / Y / Z）。
pub trait UiExt {
    /// 给三个分量各放一个 `DragValue`，返回是否有任意分量被改动。
    fn vec3_row(
        &mut self,
        value: &mut crate::math::Vec3,
        speed: f32,
        range: std::ops::RangeInclusive<f32>,
        decimals: usize,
    ) -> bool;
}

impl UiExt for Ui {
    fn vec3_row(
        &mut self,
        value: &mut crate::math::Vec3,
        speed: f32,
        range: std::ops::RangeInclusive<f32>,
        decimals: usize,
    ) -> bool {
        let mut changed = false;
        let gap = 4.0;
        let total = self.available_width();
        let width = ((total - gap * 2.0) / 3.0).max(48.0);
        self.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            // 前缀用常量：早先每帧对每个分量 format! 一次，三个分量就是三次分配。
            for (prefix, component) in [
                ("X ", &mut value.x),
                ("Y ", &mut value.y),
                ("Z ", &mut value.z),
            ] {
                let drag = egui::DragValue::new(component)
                    .speed(speed)
                    .range(range.clone())
                    .max_decimals(decimals)
                    .prefix(prefix);
                changed |= ui.add_sized([width, 22.0], drag).changed();
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::format_duration;
    use std::time::Duration;

    #[test]
    fn format_duration_rounds_to_tenths_before_splitting_minutes_and_seconds() {
        // 先把总时长四舍五入到 0.1 秒，再决定输出「秒」还是「MM:SS.s」，
        // 避免 59.95–59.999 秒附近出现「60.0 秒」或「01:60.0」。
        let cases = [
            (12.36, "12.4 秒"),
            (59.94, "59.9 秒"),
            (59.96, "01:00.0"),
            (119.96, "02:00.0"),
            (3599.96, "60:00.0"),
            (123.4, "02:03.4"),
        ];
        for (seconds, expected) in cases {
            let actual = format_duration(Duration::from_secs_f64(seconds));
            assert_eq!(actual, expected, "{seconds} 秒的格式化结果不符");
        }
    }
}
